use crate::audio::{AudioCapturer, AudioPlayer};
use crate::capture::{enumerate_monitors, ScreenCapturer};
use crate::clipboard::{
    ChunkFetchRequest, ClipboardBridge, ClipboardInbound, ClipboardOutbound,
};
use crate::clipboard_fs::{
    default_drop_destination_dir, sanitize_relative_path, LocalOfferStore,
};
use crate::codec::{decode_jpeg_to_rgba, encode_jpeg_rgb};
use crate::input::{inject_input, set_host_input_blocked, trigger_ctrl_alt_del};
use anyhow::{anyhow, bail, Context, Result};
use d_remote_protocol::framing::{
    read_json_frame, read_session_packet, write_json_frame, write_session_packet,
};
use d_remote_protocol::tls;
use d_remote_protocol::{
    compute_auth_hmac, generate_nonce, verify_auth_hmac, AudioFramePacket, FileChunkPacket,
    MonitorInfo, PeerRole, RelayJoin, RelayJoined, RemoteInputEvent, SessionMessage, SessionPacket,
    SignalingMessage, VideoCodecId, VideoFramePacket, VirtualFileEntry,
};
use rustls::pki_types::ServerName;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;
use tracing::{debug, info, warn};
use uuid::Uuid;

type PendingFetchMap =
    Arc<Mutex<HashMap<u64, std::sync::mpsc::SyncSender<Result<(Vec<u8>, bool), String>>>>>;

/// Latest decoded RGBA frame ready for UI texture upload.
pub struct DecodedFrame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub monitor_index: u8,
    pub frame_seq: u64,
}

/// Events emitted by the background network task to the UI or caller.
#[derive(Debug, Clone)]
pub enum NetworkEvent {
    Registered {
        device_id: String,
        public_addr: SocketAddr,
    },
    Reconnecting {
        attempt: u32,
        delay_secs: u64,
        reason: String,
    },
    Disconnected(String),
    IncomingSessionAuthenticated {
        session_id: Uuid,
        viewer_id: String,
    },
    IncomingSessionRejected {
        viewer_id: String,
        reason: String,
    },
    OutgoingSessionReady {
        session_id: Uuid,
        host_id: String,
        host_name: String,
    },
    OutgoingSessionFailed(String),
    MonitorsUpdated(Vec<MonitorInfo>),
    RemoteFilesOffered {
        offer_id: u64,
        entries: Vec<VirtualFileEntry>,
    },
    DropFilesCompleted {
        ok: bool,
        saved_count: u32,
        target_dir: String,
        error: Option<String>,
    },
    PongReceived {
        rtt_ms: u64,
    },
    SessionEnded(String),
}

/// Commands sent from UI / caller to the background network task.
#[derive(Debug)]
pub enum NetworkCommand {
    ConnectToPeer {
        target_device_id: String,
        password: String,
    },
    SendPing,
    SendInput(RemoteInputEvent),
    SelectMonitor(u32),
    SetStreamConfig {
        fps: u8,
        quality: u8,
    },
    /// Programmatically offer local files (also triggered automatically by OS Ctrl+C).
    OfferLocalFiles(Vec<PathBuf>),
    /// Drag & Drop files onto Remote Viewer -> Host saves them directly to Desktop.
    DropFilesToRemote(Vec<PathBuf>),
    /// Programmatically fetch a chunk from a remote offered file (used by tests & COM IStream).
    FetchRemoteFileChunk {
        offer_id: u64,
        file_index: u32,
        offset: u64,
        length: u32,
        reply_tx: std::sync::mpsc::SyncSender<Result<(Vec<u8>, bool), String>>,
    },
    /// Phase 2: Enable/disable Host -> Viewer remote audio streaming.
    SetAudioEnabled(bool),
    /// Phase 2: Lock/unlock physical keyboard & mouse on Host.
    SetHostInputLock(bool),
    /// Phase 2: Send Ctrl+Alt+Del (SAS) to Host.
    SendCtrlAltDel,
    /// Switch signaling server address and reconnect.
    UpdateServer {
        server_host: String,
        signaling_port: u16,
    },
    DisconnectSession,
}

/// Internal commands routed to an active Host or Viewer session.
enum ActiveSessionCmd {
    Control(SessionMessage),
    OfferLocalFiles(Vec<PathBuf>),
    DropLocalFiles(Vec<PathBuf>),
    FetchChunk(ChunkFetchRequest),
}

/// Shared host auth state with brute-force protection and optional Unattended Password.
#[derive(Debug)]
pub struct HostAuthState {
    pub password: String,
    pub unattended_password: Option<String>,
    failed_attempts: u32,
    locked_until: Option<Instant>,
}

impl HostAuthState {
    pub fn new(password: String, unattended_password: Option<String>) -> Self {
        Self {
            password,
            unattended_password,
            failed_attempts: 0,
            locked_until: None,
        }
    }

    pub fn set_password(&mut self, new_password: String) {
        self.password = new_password;
        self.failed_attempts = 0;
        self.locked_until = None;
    }

    pub fn set_unattended_password(&mut self, pw: Option<String>) {
        self.unattended_password = pw.filter(|s| !s.trim().is_empty());
    }

    pub fn verify_hmac(&self, nonce: &[u8; 32], hmac_hex: &str) -> bool {
        if verify_auth_hmac(&self.password, nonce, hmac_hex) {
            return true;
        }
        if let Some(fixed) = &self.unattended_password {
            if !fixed.is_empty() && verify_auth_hmac(fixed, nonce, hmac_hex) {
                return true;
            }
        }
        false
    }

    pub fn check_locked(&self) -> Option<u64> {
        if let Some(until) = self.locked_until {
            let now = Instant::now();
            if now < until {
                return Some((until - now).as_secs().max(1));
            }
        }
        None
    }

    pub fn record_failure(&mut self) {
        self.failed_attempts += 1;
        if self.failed_attempts >= 5 {
            self.locked_until = Some(Instant::now() + Duration::from_secs(60));
            self.failed_attempts = 0;
        }
    }

    pub fn record_success(&mut self) {
        self.failed_attempts = 0;
        self.locked_until = None;
    }
}

pub struct ClientHandle {
    pub cmd_tx: mpsc::UnboundedSender<NetworkCommand>,
    pub event_rx: mpsc::UnboundedReceiver<NetworkEvent>,
    pub auth_state: Arc<Mutex<HostAuthState>>,
    pub latest_frame: Arc<Mutex<Option<DecodedFrame>>>,
}

/// Spawn the signaling + session network agent for a client (OS clipboard sync enabled).
pub fn spawn_client_network(
    server_host: String,
    signaling_port: u16,
    preferred_device_id: Option<String>,
    initial_password: String,
    unattended_password: Option<String>,
) -> ClientHandle {
    spawn_client_network_with_options(
        server_host,
        signaling_port,
        preferred_device_id,
        initial_password,
        unattended_password,
        true,
    )
}

/// Spawn the client network agent with explicit OS clipboard toggle (useful for multi-client tests).
pub fn spawn_client_network_with_options(
    server_host: String,
    signaling_port: u16,
    preferred_device_id: Option<String>,
    initial_password: String,
    unattended_password: Option<String>,
    enable_os_clipboard: bool,
) -> ClientHandle {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let auth_state = Arc::new(Mutex::new(HostAuthState::new(
        initial_password,
        unattended_password,
    )));
    let latest_frame = Arc::new(Mutex::new(None));

    let auth_clone = Arc::clone(&auth_state);
    let frame_slot = Arc::clone(&latest_frame);
    tokio::spawn(async move {
        run_client_supervisor(
            server_host,
            signaling_port,
            preferred_device_id,
            enable_os_clipboard,
            auth_clone,
            frame_slot,
            cmd_rx,
            event_tx,
        )
        .await;
    });

    ClientHandle {
        cmd_tx,
        event_rx,
        auth_state,
        latest_frame,
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_client_supervisor(
    mut server_host: String,
    mut signaling_port: u16,
    mut preferred_device_id: Option<String>,
    enable_os_clipboard: bool,
    auth_state: Arc<Mutex<HostAuthState>>,
    latest_frame: Arc<Mutex<Option<DecodedFrame>>>,
    mut cmd_rx: mpsc::UnboundedReceiver<NetworkCommand>,
    event_tx: mpsc::UnboundedSender<NetworkEvent>,
) {
    let mut attempt: u32 = 0;

    loop {
        let result = run_client_loop(
            &mut server_host,
            &mut signaling_port,
            &mut preferred_device_id,
            enable_os_clipboard,
            Arc::clone(&auth_state),
            Arc::clone(&latest_frame),
            &mut cmd_rx,
            &event_tx,
        )
        .await;

        match result {
            Ok(LoopExit::Shutdown) => break,
            Ok(LoopExit::ServerChanged) => {
                attempt = 0;
                continue;
            }
            Err(e) => {
                attempt = attempt.saturating_add(1);
                let delay_secs = (1u64 << (attempt - 1).min(4)).min(15);
                let reason = format!("{:#}", e);
                let _ = event_tx.send(NetworkEvent::Reconnecting {
                    attempt,
                    delay_secs,
                    reason,
                });

                let sleep = tokio::time::sleep(Duration::from_secs(delay_secs));
                tokio::pin!(sleep);
                loop {
                    tokio::select! {
                        _ = &mut sleep => break,
                        cmd = cmd_rx.recv() => {
                            match cmd {
                                None => return,
                                Some(NetworkCommand::UpdateServer { server_host: h, signaling_port: p }) => {
                                    server_host = h;
                                    signaling_port = p;
                                    attempt = 0;
                                    break;
                                }
                                Some(_) => {}
                            }
                        }
                    }
                }
            }
        }
    }
}

enum LoopExit {
    Shutdown,
    ServerChanged,
}

async fn connect_tls(host: &str, port: u16) -> Result<TlsStream<TcpStream>> {
    let addr = format!("{}:{}", host, port);
    let tcp = TcpStream::connect(&addr)
        .await
        .with_context(|| format!("failed to connect TCP to {}", addr))?;
    let _ = tcp.set_nodelay(true);
    let tls_cfg = tls::make_client_tls_config_skip_verify();
    let connector = TlsConnector::from(tls_cfg);
    let server_name = ServerName::try_from(host.to_string())
        .or_else(|_| ServerName::try_from("localhost".to_string()))?;
    let tls_stream = connector
        .connect(server_name, tcp)
        .await
        .context("TLS handshake failed")?;
    Ok(tls_stream)
}

async fn join_relay(
    server_host: &str,
    relay_port: u16,
    session_id: Uuid,
    role: PeerRole,
    relay_token: String,
) -> Result<TlsStream<TcpStream>> {
    let mut stream = connect_tls(server_host, relay_port).await?;
    write_json_frame(
        &mut stream,
        &RelayJoin {
            session_id,
            role,
            relay_token,
        },
    )
    .await?;

    let reply: RelayJoined = read_json_frame(&mut stream)
        .await?
        .ok_or_else(|| anyhow!("relay server closed before join confirmation"))?;
    if !reply.ok {
        bail!(
            "relay join rejected: {}",
            reply.message.unwrap_or_else(|| "unknown error".into())
        );
    }
    Ok(stream)
}

#[allow(clippy::too_many_arguments)]
async fn run_client_loop(
    server_host: &mut String,
    signaling_port: &mut u16,
    preferred_device_id: &mut Option<String>,
    enable_os_clipboard: bool,
    auth_state: Arc<Mutex<HostAuthState>>,
    latest_frame: Arc<Mutex<Option<DecodedFrame>>>,
    cmd_rx: &mut mpsc::UnboundedReceiver<NetworkCommand>,
    event_tx: &mpsc::UnboundedSender<NetworkEvent>,
) -> Result<LoopExit> {
    let tls_stream = connect_tls(server_host, *signaling_port).await?;
    let (mut reader, mut writer) = tokio::io::split(tls_stream);

    write_json_frame(
        &mut writer,
        &SignalingMessage::Register {
            device_id: preferred_device_id.clone(),
            local_addrs: vec![],
        },
    )
    .await?;

    let mut pending_outgoing_password: Option<String> = None;
    let mut active_viewer_cmd_tx: Option<mpsc::UnboundedSender<ActiveSessionCmd>> = None;
    let mut active_host_cmd_tx: Option<mpsc::UnboundedSender<ActiveSessionCmd>> = None;
    let mut heartbeat = tokio::time::interval(Duration::from_secs(20));

    loop {
        tokio::select! {
            _ = heartbeat.tick() => {
                if let Err(e) = write_json_frame(&mut writer, &SignalingMessage::Heartbeat).await {
                    bail!("heartbeat write failed: {}", e);
                }
            }

            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else {
                    return Ok(LoopExit::Shutdown);
                };
                match cmd {
                    NetworkCommand::ConnectToPeer { target_device_id, password } => {
                        pending_outgoing_password = Some(password);
                        write_json_frame(&mut writer, &SignalingMessage::ConnectRequest { target_device_id }).await?;
                    }
                    NetworkCommand::SendPing => {
                        if let Some(tx) = &active_viewer_cmd_tx {
                            let _ = tx.send(ActiveSessionCmd::Control(SessionMessage::Ping {
                                timestamp_ms: now_unix_ms(),
                            }));
                        }
                    }
                    NetworkCommand::SendInput(ev) => {
                        if let Some(tx) = &active_viewer_cmd_tx {
                            let _ = tx.send(ActiveSessionCmd::Control(SessionMessage::Input(ev)));
                        }
                    }
                    NetworkCommand::SelectMonitor(index) => {
                        if let Some(tx) = &active_viewer_cmd_tx {
                            let _ = tx.send(ActiveSessionCmd::Control(SessionMessage::SelectMonitor { index }));
                        }
                    }
                    NetworkCommand::SetStreamConfig { fps, quality } => {
                        if let Some(tx) = &active_viewer_cmd_tx {
                            let _ = tx.send(ActiveSessionCmd::Control(SessionMessage::SetStreamConfig { fps, quality }));
                        }
                    }
                    NetworkCommand::SetAudioEnabled(enabled) => {
                        if let Some(tx) = &active_viewer_cmd_tx {
                            let _ = tx.send(ActiveSessionCmd::Control(SessionMessage::SetAudioEnabled { enabled }));
                        }
                    }
                    NetworkCommand::SetHostInputLock(locked) => {
                        if let Some(tx) = &active_viewer_cmd_tx {
                            let _ = tx.send(ActiveSessionCmd::Control(SessionMessage::SetHostInputLock { locked }));
                        }
                    }
                    NetworkCommand::SendCtrlAltDel => {
                        if let Some(tx) = &active_viewer_cmd_tx {
                            let _ = tx.send(ActiveSessionCmd::Control(SessionMessage::SendCtrlAltDel));
                        }
                    }
                    NetworkCommand::OfferLocalFiles(paths) => {
                        if let Some(tx) = active_viewer_cmd_tx.as_ref().or(active_host_cmd_tx.as_ref()) {
                            let _ = tx.send(ActiveSessionCmd::OfferLocalFiles(paths));
                        }
                    }
                    NetworkCommand::DropFilesToRemote(paths) => {
                        if let Some(tx) = &active_viewer_cmd_tx {
                            let _ = tx.send(ActiveSessionCmd::DropLocalFiles(paths));
                        }
                    }
                    NetworkCommand::FetchRemoteFileChunk {
                        offer_id,
                        file_index,
                        offset,
                        length,
                        reply_tx,
                    } => {
                        if let Some(tx) = active_viewer_cmd_tx.as_ref().or(active_host_cmd_tx.as_ref()) {
                            let _ = tx.send(ActiveSessionCmd::FetchChunk(ChunkFetchRequest {
                                offer_id,
                                file_index,
                                offset,
                                length,
                                reply_tx,
                            }));
                        } else {
                            let _ = reply_tx.send(Err("No active session".to_string()));
                        }
                    }
                    NetworkCommand::UpdateServer {
                        server_host: new_host,
                        signaling_port: new_port,
                    } => {
                        *server_host = new_host;
                        *signaling_port = new_port;
                        return Ok(LoopExit::ServerChanged);
                    }
                    NetworkCommand::DisconnectSession => {
                        if let Some(tx) = active_viewer_cmd_tx.take() {
                            let _ = tx.send(ActiveSessionCmd::Control(SessionMessage::Disconnect {
                                reason: "User disconnected".to_string(),
                            }));
                        }
                        *latest_frame.lock().unwrap() = None;
                    }
                }
            }

            incoming = read_json_frame::<_, SignalingMessage>(&mut reader) => {
                let Some(msg) = incoming? else {
                    bail!("signaling server closed connection");
                };

                match msg {
                    SignalingMessage::Registered { device_id, public_addr } => {
                        info!("Registered with Device ID {} (public: {})", device_id, public_addr);
                        *preferred_device_id = Some(device_id.clone());
                        let _ = event_tx.send(NetworkEvent::Registered { device_id, public_addr });
                    }
                    SignalingMessage::HeartbeatAck => {
                        debug!("heartbeat ack");
                    }
                    SignalingMessage::Error { message, .. } => {
                        pending_outgoing_password = None;
                        let _ = event_tx.send(NetworkEvent::OutgoingSessionFailed(message));
                    }
                    SignalingMessage::SessionPaired {
                        session_id,
                        role,
                        peer_device_id,
                        relay_token,
                        relay_port,
                        ..
                    } => {
                        match role {
                            PeerRole::Host => {
                                let host = server_host.clone();
                                let auth = Arc::clone(&auth_state);
                                let ev_tx = event_tx.clone();
                                let (sess_tx, sess_rx) = mpsc::unbounded_channel();
                                active_host_cmd_tx = Some(sess_tx);
                                tokio::spawn(async move {
                                    if let Err(e) = handle_host_session(
                                        host,
                                        relay_port,
                                        session_id,
                                        peer_device_id,
                                        relay_token,
                                        enable_os_clipboard,
                                        auth,
                                        sess_rx,
                                        ev_tx,
                                    ).await {
                                        warn!("host session {} error: {:#}", session_id, e);
                                    }
                                });
                            }
                            PeerRole::Viewer => {
                                let password = pending_outgoing_password.take().unwrap_or_default();
                                let host = server_host.clone();
                                let ev_tx = event_tx.clone();
                                let frame_slot = Arc::clone(&latest_frame);
                                let (sess_tx, sess_rx) = mpsc::unbounded_channel();
                                active_viewer_cmd_tx = Some(sess_tx);
                                tokio::spawn(async move {
                                    if let Err(e) = handle_viewer_session(
                                        host,
                                        relay_port,
                                        session_id,
                                        peer_device_id,
                                        relay_token,
                                        password,
                                        enable_os_clipboard,
                                        sess_rx,
                                        frame_slot,
                                        ev_tx.clone(),
                                    ).await {
                                        let _ = ev_tx.send(NetworkEvent::OutgoingSessionFailed(format!("{:#}", e)));
                                    }
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn spawn_file_read_response(
    offer_store: Arc<Mutex<LocalOfferStore>>,
    out_tx: mpsc::UnboundedSender<SessionPacket>,
    req_id: u64,
    offer_id: u64,
    file_index: u32,
    offset: u64,
    length: u32,
) {
    tokio::task::spawn_blocking(move || {
        let res = {
            let store = offer_store.lock().unwrap();
            store.read_chunk(offer_id, file_index, offset, length)
        };
        match res {
            Ok((data, eof)) => {
                let _ = out_tx.send(SessionPacket::FileData(FileChunkPacket {
                    req_id,
                    offset,
                    eof,
                    data,
                }));
            }
            Err(e) => {
                let _ = out_tx.send(SessionPacket::Control(SessionMessage::FileReadError {
                    req_id,
                    message: format!("{:#}", e),
                }));
            }
        }
    });
}

/// Host-side handler for Viewer Drag & Drop: pulls chunks on-demand and writes safely to Desktop.
fn spawn_drop_files_receiver(
    offer_id: u64,
    entries: Vec<VirtualFileEntry>,
    ctrl_tx: mpsc::UnboundedSender<SessionPacket>,
    pending_fetches: PendingFetchMap,
    next_req_id: Arc<AtomicU64>,
) {
    tokio::task::spawn_blocking(move || {
        let dest_root = default_drop_destination_dir();
        let target_dir = dest_root.display().to_string();
        let mut saved_count: u32 = 0;

        let result: Result<()> = (|| {
            for entry in &entries {
                let Some(rel) = sanitize_relative_path(&entry.relative_path) else {
                    continue;
                };
                let full_path = dest_root.join(rel);
                if entry.is_dir {
                    std::fs::create_dir_all(&full_path)?;
                    continue;
                }
                if let Some(parent) = full_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut file = std::fs::File::create(&full_path)?;
                let mut offset = 0u64;
                loop {
                    let req_id = next_req_id.fetch_add(1, Ordering::Relaxed);
                    let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
                    pending_fetches.lock().unwrap().insert(req_id, reply_tx);

                    if ctrl_tx
                        .send(SessionPacket::Control(SessionMessage::FileReadRequest {
                            req_id,
                            offer_id,
                            file_index: entry.index,
                            offset,
                            length: 256 * 1024,
                        }))
                        .is_err()
                    {
                        bail!("session closed during file drop");
                    }

                    let (chunk, eof) = reply_rx
                        .recv_timeout(Duration::from_secs(20))
                        .map_err(|_| anyhow!("file drop chunk timed out"))?
                        .map_err(|e| anyhow!(e))?;

                    if !chunk.is_empty() {
                        use std::io::Write;
                        file.write_all(&chunk)?;
                        offset += chunk.len() as u64;
                    }
                    if eof || chunk.is_empty() {
                        break;
                    }
                }
                saved_count += 1;
            }
            Ok(())
        })();

        let msg = match result {
            Ok(()) => SessionMessage::DropFilesResult {
                offer_id,
                ok: true,
                saved_count,
                target_dir,
                error: None,
            },
            Err(e) => SessionMessage::DropFilesResult {
                offer_id,
                ok: false,
                saved_count,
                target_dir,
                error: Some(format!("{:#}", e)),
            },
        };
        let _ = ctrl_tx.send(SessionPacket::Control(msg));
    });
}

#[allow(clippy::too_many_arguments)]
async fn handle_host_session(
    server_host: String,
    relay_port: u16,
    session_id: Uuid,
    viewer_id: String,
    relay_token: String,
    enable_os_clipboard: bool,
    auth_state: Arc<Mutex<HostAuthState>>,
    mut host_cmd_rx: mpsc::UnboundedReceiver<ActiveSessionCmd>,
    event_tx: mpsc::UnboundedSender<NetworkEvent>,
) -> Result<()> {
    let mut stream =
        join_relay(&server_host, relay_port, session_id, PeerRole::Host, relay_token).await?;

    let locked_secs = auth_state.lock().unwrap().check_locked();
    if let Some(secs) = locked_secs {
        let reason = format!("Too many failed attempts. Try again in {}s.", secs);
        write_session_packet(
            &mut stream,
            &SessionPacket::Control(SessionMessage::AuthResult {
                ok: false,
                reason: Some(reason.clone()),
                host_name: None,
            }),
        )
        .await?;
        let _ = event_tx.send(NetworkEvent::IncomingSessionRejected { viewer_id, reason });
        return Ok(());
    }

    let nonce = generate_nonce();
    write_session_packet(
        &mut stream,
        &SessionPacket::Control(SessionMessage::AuthChallenge {
            nonce_hex: hex::encode(nonce),
        }),
    )
    .await?;

    let Some(SessionPacket::Control(SessionMessage::AuthResponse { hmac_hex })) =
        read_session_packet(&mut stream).await?
    else {
        bail!("expected AuthResponse from viewer");
    };

    let authed = {
        let mut guard = auth_state.lock().unwrap();
        if guard.verify_hmac(&nonce, &hmac_hex) {
            guard.record_success();
            true
        } else {
            guard.record_failure();
            false
        }
    };

    if !authed {
        let reason = "Invalid password".to_string();
        write_session_packet(
            &mut stream,
            &SessionPacket::Control(SessionMessage::AuthResult {
                ok: false,
                reason: Some(reason.clone()),
                host_name: None,
            }),
        )
        .await?;
        let _ = event_tx.send(NetworkEvent::IncomingSessionRejected { viewer_id, reason });
        return Ok(());
    }

    let host_name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Windows-Host".to_string());

    write_session_packet(
        &mut stream,
        &SessionPacket::Control(SessionMessage::AuthResult {
            ok: true,
            reason: None,
            host_name: Some(host_name),
        }),
    )
    .await?;

    let _ = event_tx.send(NetworkEvent::IncomingSessionAuthenticated {
        session_id,
        viewer_id,
    });

    let monitors = enumerate_monitors();
    let (mut reader, mut writer) = tokio::io::split(stream);

    // Priority channels: Control/FileData > Audio > Video
    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<SessionPacket>();
    let (audio_tx, mut audio_rx) = mpsc::channel::<AudioFramePacket>(4);
    let (video_tx, mut video_rx) = mpsc::channel::<SessionPacket>(2);

    let _ = ctrl_tx.send(SessionPacket::Control(SessionMessage::MonitorList {
        monitors: monitors.clone(),
    }));

    let writer_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                ctrl = ctrl_rx.recv() => {
                    match ctrl {
                        Some(pkt) => {
                            if write_session_packet(&mut writer, &pkt).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                aud = audio_rx.recv() => {
                    if let Some(pkt) = aud {
                        if write_session_packet(&mut writer, &SessionPacket::Audio(pkt)).await.is_err() {
                            break;
                        }
                    }
                }
                vid = video_rx.recv() => {
                    match vid {
                        Some(pkt) => {
                            if write_session_packet(&mut writer, &pkt).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
            }
        }
    });

    // Optional WASAPI loopback audio capture (off by default until Viewer enables)
    let audio_enabled = Arc::new(AtomicBool::new(false));
    let _audio_capturer = AudioCapturer::start(Arc::clone(&audio_enabled), audio_tx).ok();

    // Clipboard state (bidirectional)
    let offer_store = Arc::new(Mutex::new(LocalOfferStore::new()));
    let pending_fetches: PendingFetchMap = Arc::new(Mutex::new(HashMap::new()));
    let next_req_id = Arc::new(AtomicU64::new(1));
    let (cb_out_tx, mut cb_out_rx) = mpsc::unbounded_channel::<ClipboardOutbound>();
    let (fetch_tx, mut fetch_rx) = mpsc::unbounded_channel::<ChunkFetchRequest>();
    let clipboard_bridge = if enable_os_clipboard {
        Some(ClipboardBridge::start(
            Arc::clone(&offer_store),
            cb_out_tx,
            fetch_tx,
        ))
    } else {
        None
    };

    // Dedicated OS thread for DXGI/GDI screen capture + JPEG encoding
    let stop_flag = Arc::new(AtomicBool::new(false));
    let active_monitor_idx = Arc::new(AtomicU32::new(0));
    let target_fps = Arc::new(AtomicU8::new(30));
    let jpeg_quality = Arc::new(AtomicU8::new(70));

    let cap_stop = Arc::clone(&stop_flag);
    let cap_mon_idx = Arc::clone(&active_monitor_idx);
    let cap_fps = Arc::clone(&target_fps);
    let cap_quality = Arc::clone(&jpeg_quality);
    let cap_monitors = monitors.clone();

    let capture_thread = std::thread::spawn(move || {
        let mut current_idx = cap_mon_idx.load(Ordering::Relaxed);
        let initial_mon = cap_monitors
            .get(current_idx as usize)
            .cloned()
            .unwrap_or_else(|| cap_monitors[0].clone());
        let mut capturer = ScreenCapturer::new(initial_mon);
        let mut last_hash: u64 = 0;
        let mut last_sent = Instant::now() - Duration::from_secs(5);

        while !cap_stop.load(Ordering::Relaxed) {
            let desired_idx = cap_mon_idx.load(Ordering::Relaxed);
            if desired_idx != current_idx {
                if let Some(m) = cap_monitors.get(desired_idx as usize).cloned() {
                    capturer = ScreenCapturer::new(m);
                    current_idx = desired_idx;
                    last_hash = 0;
                }
            }

            let fps = cap_fps.load(Ordering::Relaxed).clamp(5, 60) as u64;
            let frame_interval = Duration::from_millis(1000 / fps);
            let quality = cap_quality.load(Ordering::Relaxed).clamp(20, 95);
            let loop_start = Instant::now();

            match capturer.capture_next(33) {
                Ok(Some(frame)) => {
                    let changed = frame.hash != last_hash
                        || last_sent.elapsed() >= Duration::from_secs(2);
                    if changed {
                        if let Ok(encoded) = encode_jpeg_rgb(
                            &frame.rgb,
                            frame.width as u16,
                            frame.height as u16,
                            quality,
                        ) {
                            let pkt = SessionPacket::Video(VideoFramePacket {
                                width: frame.width as u16,
                                height: frame.height as u16,
                                monitor_index: current_idx as u8,
                                codec: VideoCodecId::Jpeg,
                                timestamp_ms: now_unix_ms(),
                                data: encoded,
                            });
                            if video_tx.try_send(pkt).is_ok() {
                                last_hash = frame.hash;
                                last_sent = Instant::now();
                            }
                        }
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    debug!("capture error: {:#}", e);
                    std::thread::sleep(Duration::from_millis(100));
                }
            }

            let elapsed = loop_start.elapsed();
            if elapsed < frame_interval {
                std::thread::sleep(frame_interval - elapsed);
            }
        }
    });

    // Host event + clipboard + reader loop
    loop {
        tokio::select! {
            Some(out) = cb_out_rx.recv() => {
                match out {
                    ClipboardOutbound::Text(text) => {
                        let _ = ctrl_tx.send(SessionPacket::Control(SessionMessage::ClipboardText { text }));
                    }
                    ClipboardOutbound::FilesOffer { offer_id, entries } => {
                        let _ = ctrl_tx.send(SessionPacket::Control(SessionMessage::ClipboardFilesOffer {
                            offer_id,
                            entries,
                        }));
                    }
                }
            }

            Some(req) = fetch_rx.recv() => {
                let req_id = next_req_id.fetch_add(1, Ordering::Relaxed);
                pending_fetches.lock().unwrap().insert(req_id, req.reply_tx);
                let _ = ctrl_tx.send(SessionPacket::Control(SessionMessage::FileReadRequest {
                    req_id,
                    offer_id: req.offer_id,
                    file_index: req.file_index,
                    offset: req.offset,
                    length: req.length,
                }));
            }

            Some(cmd) = host_cmd_rx.recv() => {
                match cmd {
                    ActiveSessionCmd::Control(msg) => {
                        let _ = ctrl_tx.send(SessionPacket::Control(msg));
                    }
                    ActiveSessionCmd::OfferLocalFiles(paths) | ActiveSessionCmd::DropLocalFiles(paths) => {
                        let registered = offer_store.lock().unwrap().register_paths(&paths);
                        if let Ok((offer_id, entries)) = registered {
                            let _ = ctrl_tx.send(SessionPacket::Control(
                                SessionMessage::ClipboardFilesOffer { offer_id, entries },
                            ));
                        }
                    }
                    ActiveSessionCmd::FetchChunk(req) => {
                        let req_id = next_req_id.fetch_add(1, Ordering::Relaxed);
                        pending_fetches.lock().unwrap().insert(req_id, req.reply_tx);
                        let _ = ctrl_tx.send(SessionPacket::Control(SessionMessage::FileReadRequest {
                            req_id,
                            offer_id: req.offer_id,
                            file_index: req.file_index,
                            offset: req.offset,
                            length: req.length,
                        }));
                    }
                }
            }

            pkt = read_session_packet(&mut reader) => {
                let Some(pkt) = pkt? else {
                    break;
                };
                match pkt {
                    SessionPacket::FileData(chunk) => {
                        if let Some(reply_tx) = pending_fetches.lock().unwrap().remove(&chunk.req_id) {
                            let _ = reply_tx.send(Ok((chunk.data, chunk.eof)));
                        }
                    }
                    SessionPacket::Control(msg) => match msg {
                        SessionMessage::Ping { timestamp_ms } => {
                            let _ = ctrl_tx.send(SessionPacket::Control(SessionMessage::Pong {
                                timestamp_ms,
                            }));
                        }
                        SessionMessage::SelectMonitor { index } => {
                            if (index as usize) < monitors.len() {
                                active_monitor_idx.store(index, Ordering::Relaxed);
                            }
                        }
                        SessionMessage::SetStreamConfig { fps, quality } => {
                            target_fps.store(fps.clamp(5, 60), Ordering::Relaxed);
                            jpeg_quality.store(quality.clamp(20, 95), Ordering::Relaxed);
                        }
                        SessionMessage::SetAudioEnabled { enabled } => {
                            audio_enabled.store(enabled, Ordering::Relaxed);
                        }
                        SessionMessage::SetHostInputLock { locked } => {
                            let _ = set_host_input_blocked(locked);
                        }
                        SessionMessage::SendCtrlAltDel => {
                            let _ = trigger_ctrl_alt_del();
                        }
                        SessionMessage::Input(ev) => {
                            let idx = active_monitor_idx.load(Ordering::Relaxed) as usize;
                            if let Some(mon) = monitors.get(idx) {
                                inject_input(&ev, mon);
                            }
                        }
                        SessionMessage::ClipboardText { text } => {
                            if let Some(bridge) = &clipboard_bridge {
                                bridge.send_inbound(ClipboardInbound::SetText(text));
                            }
                        }
                        SessionMessage::ClipboardFilesOffer { offer_id, entries } => {
                            if let Some(bridge) = &clipboard_bridge {
                                bridge.send_inbound(ClipboardInbound::SetVirtualFiles {
                                    offer_id,
                                    entries: entries.clone(),
                                });
                            }
                            let _ = event_tx.send(NetworkEvent::RemoteFilesOffered { offer_id, entries });
                        }
                        SessionMessage::DropFilesTransfer { offer_id, entries } => {
                            spawn_drop_files_receiver(
                                offer_id,
                                entries,
                                ctrl_tx.clone(),
                                Arc::clone(&pending_fetches),
                                Arc::clone(&next_req_id),
                            );
                        }
                        SessionMessage::FileReadRequest {
                            req_id,
                            offer_id,
                            file_index,
                            offset,
                            length,
                        } => {
                            spawn_file_read_response(
                                Arc::clone(&offer_store),
                                ctrl_tx.clone(),
                                req_id,
                                offer_id,
                                file_index,
                                offset,
                                length,
                            );
                        }
                        SessionMessage::FileReadError { req_id, message } => {
                            if let Some(reply_tx) = pending_fetches.lock().unwrap().remove(&req_id) {
                                let _ = reply_tx.send(Err(message));
                            }
                        }
                        SessionMessage::Disconnect { reason } => {
                            let _ = event_tx.send(NetworkEvent::SessionEnded(reason));
                            break;
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
    }

    // Always unlock Host input when the remote session ends!
    let _ = set_host_input_blocked(false);
    audio_enabled.store(false, Ordering::Relaxed);
    drop(clipboard_bridge);
    stop_flag.store(true, Ordering::Relaxed);
    drop(ctrl_tx);
    let _ = capture_thread.join();
    let _ = writer_task.await;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handle_viewer_session(
    server_host: String,
    relay_port: u16,
    session_id: Uuid,
    host_id: String,
    relay_token: String,
    password: String,
    enable_os_clipboard: bool,
    mut cmd_rx: mpsc::UnboundedReceiver<ActiveSessionCmd>,
    latest_frame: Arc<Mutex<Option<DecodedFrame>>>,
    event_tx: mpsc::UnboundedSender<NetworkEvent>,
) -> Result<()> {
    let mut stream =
        join_relay(&server_host, relay_port, session_id, PeerRole::Viewer, relay_token).await?;

    let first_pkt = read_session_packet(&mut stream)
        .await?
        .ok_or_else(|| anyhow!("host closed before auth challenge"))?;

    match first_pkt {
        SessionPacket::Control(SessionMessage::AuthResult {
            ok: false, reason, ..
        }) => {
            bail!("{}", reason.unwrap_or_else(|| "Rejected by host".into()));
        }
        SessionPacket::Control(SessionMessage::AuthChallenge { nonce_hex }) => {
            let nonce_vec = hex::decode(&nonce_hex).context("invalid challenge nonce hex")?;
            let nonce: [u8; 32] = nonce_vec
                .try_into()
                .map_err(|_| anyhow!("invalid nonce length"))?;
            let hmac_hex = compute_auth_hmac(&password, &nonce);
            write_session_packet(
                &mut stream,
                &SessionPacket::Control(SessionMessage::AuthResponse { hmac_hex }),
            )
            .await?;
        }
        other => bail!("unexpected packet during auth: {:?}", other),
    }

    let Some(SessionPacket::Control(SessionMessage::AuthResult {
        ok,
        reason,
        host_name,
    })) = read_session_packet(&mut stream).await?
    else {
        bail!("host closed before auth result");
    };

    if !ok {
        bail!(
            "{}",
            reason.unwrap_or_else(|| "Authentication failed".to_string())
        );
    }

    let _ = event_tx.send(NetworkEvent::OutgoingSessionReady {
        session_id,
        host_id,
        host_name: host_name.unwrap_or_else(|| "Remote PC".to_string()),
    });

    let (mut reader, mut writer) = tokio::io::split(stream);
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<SessionPacket>();
    let (stop_tx, mut stop_rx) = oneshot::channel::<()>();

    let writer_task = tokio::spawn(async move {
        while let Some(pkt) = out_rx.recv().await {
            let is_disconnect = matches!(
                pkt,
                SessionPacket::Control(SessionMessage::Disconnect { .. })
            );
            if write_session_packet(&mut writer, &pkt).await.is_err() || is_disconnect {
                break;
            }
        }
    });

    let offer_store = Arc::new(Mutex::new(LocalOfferStore::new()));
    let pending_fetches: PendingFetchMap = Arc::new(Mutex::new(HashMap::new()));
    let next_req_id = Arc::new(AtomicU64::new(1));
    let (cb_out_tx, mut cb_out_rx) = mpsc::unbounded_channel::<ClipboardOutbound>();
    let (fetch_tx, mut fetch_rx) = mpsc::unbounded_channel::<ChunkFetchRequest>();
    let clipboard_bridge = if enable_os_clipboard {
        Some(Arc::new(ClipboardBridge::start(
            Arc::clone(&offer_store),
            cb_out_tx,
            fetch_tx,
        )))
    } else {
        None
    };

    let reader_ev_tx = event_tx.clone();
    let reader_out_tx = out_tx.clone();
    let reader_offer_store = Arc::clone(&offer_store);
    let reader_pending = Arc::clone(&pending_fetches);
    let reader_bridge = clipboard_bridge.clone();

    let reader_task = tokio::spawn(async move {
        let mut frame_seq: u64 = 0;
        let mut audio_player: Option<AudioPlayer> = None;

        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                res = read_session_packet(&mut reader) => {
                    match res {
                        Ok(Some(SessionPacket::Control(SessionMessage::Pong { timestamp_ms }))) => {
                            let rtt_ms = now_unix_ms().saturating_sub(timestamp_ms);
                            let _ = reader_ev_tx.send(NetworkEvent::PongReceived { rtt_ms });
                        }
                        Ok(Some(SessionPacket::Control(SessionMessage::MonitorList { monitors }))) => {
                            let _ = reader_ev_tx.send(NetworkEvent::MonitorsUpdated(monitors));
                        }
                        Ok(Some(SessionPacket::Control(SessionMessage::ClipboardText { text }))) => {
                            if let Some(bridge) = &reader_bridge {
                                bridge.send_inbound(ClipboardInbound::SetText(text));
                            }
                        }
                        Ok(Some(SessionPacket::Control(SessionMessage::ClipboardFilesOffer { offer_id, entries }))) => {
                            if let Some(bridge) = &reader_bridge {
                                bridge.send_inbound(ClipboardInbound::SetVirtualFiles {
                                    offer_id,
                                    entries: entries.clone(),
                                });
                            }
                            let _ = reader_ev_tx.send(NetworkEvent::RemoteFilesOffered { offer_id, entries });
                        }
                        Ok(Some(SessionPacket::Control(SessionMessage::DropFilesResult {
                            ok,
                            saved_count,
                            target_dir,
                            error,
                            ..
                        }))) => {
                            let _ = reader_ev_tx.send(NetworkEvent::DropFilesCompleted {
                                ok,
                                saved_count,
                                target_dir,
                                error,
                            });
                        }
                        Ok(Some(SessionPacket::Control(SessionMessage::FileReadRequest {
                            req_id,
                            offer_id,
                            file_index,
                            offset,
                            length,
                        }))) => {
                            spawn_file_read_response(
                                Arc::clone(&reader_offer_store),
                                reader_out_tx.clone(),
                                req_id,
                                offer_id,
                                file_index,
                                offset,
                                length,
                            );
                        }
                        Ok(Some(SessionPacket::Control(SessionMessage::FileReadError { req_id, message }))) => {
                            if let Some(reply_tx) = reader_pending.lock().unwrap().remove(&req_id) {
                                let _ = reply_tx.send(Err(message));
                            }
                        }
                        Ok(Some(SessionPacket::FileData(chunk))) => {
                            if let Some(reply_tx) = reader_pending.lock().unwrap().remove(&chunk.req_id) {
                                let _ = reply_tx.send(Ok((chunk.data, chunk.eof)));
                            }
                        }
                        Ok(Some(SessionPacket::Audio(aud))) => {
                            if audio_player.is_none() {
                                audio_player = AudioPlayer::start().ok();
                            }
                            if let Some(player) = &audio_player {
                                player.push_packet(&aud);
                            }
                        }
                        Ok(Some(SessionPacket::Control(SessionMessage::Disconnect { reason }))) => {
                            let _ = reader_ev_tx.send(NetworkEvent::SessionEnded(reason));
                            break;
                        }
                        Ok(Some(SessionPacket::Video(vframe))) => {
                            if vframe.codec == VideoCodecId::Jpeg {
                                if let Ok((w, h, rgba)) = decode_jpeg_to_rgba(&vframe.data) {
                                    frame_seq += 1;
                                    let decoded = DecodedFrame {
                                        width: w as usize,
                                        height: h as usize,
                                        rgba,
                                        monitor_index: vframe.monitor_index,
                                        frame_seq,
                                    };
                                    *latest_frame.lock().unwrap() = Some(decoded);
                                }
                            }
                        }
                        Ok(None) => {
                            let _ = reader_ev_tx.send(NetworkEvent::SessionEnded("Connection closed".into()));
                            break;
                        }
                        Err(e) => {
                            let _ = reader_ev_tx.send(NetworkEvent::SessionEnded(format!("Read error: {}", e)));
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }
    });

    loop {
        tokio::select! {
            Some(out) = cb_out_rx.recv() => {
                match out {
                    ClipboardOutbound::Text(text) => {
                        let _ = out_tx.send(SessionPacket::Control(SessionMessage::ClipboardText { text }));
                    }
                    ClipboardOutbound::FilesOffer { offer_id, entries } => {
                        let _ = out_tx.send(SessionPacket::Control(SessionMessage::ClipboardFilesOffer {
                            offer_id,
                            entries,
                        }));
                    }
                }
            }

            Some(req) = fetch_rx.recv() => {
                let req_id = next_req_id.fetch_add(1, Ordering::Relaxed);
                pending_fetches.lock().unwrap().insert(req_id, req.reply_tx);
                let _ = out_tx.send(SessionPacket::Control(SessionMessage::FileReadRequest {
                    req_id,
                    offer_id: req.offer_id,
                    file_index: req.file_index,
                    offset: req.offset,
                    length: req.length,
                }));
            }

            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else {
                    break;
                };
                match cmd {
                    ActiveSessionCmd::Control(msg) => {
                        let is_disconnect = matches!(msg, SessionMessage::Disconnect { .. });
                        let _ = out_tx.send(SessionPacket::Control(msg));
                        if is_disconnect {
                            break;
                        }
                    }
                    ActiveSessionCmd::OfferLocalFiles(paths) => {
                        let registered = offer_store.lock().unwrap().register_paths(&paths);
                        if let Ok((offer_id, entries)) = registered {
                            let _ = out_tx.send(SessionPacket::Control(
                                SessionMessage::ClipboardFilesOffer { offer_id, entries },
                            ));
                        }
                    }
                    ActiveSessionCmd::DropLocalFiles(paths) => {
                        let registered = offer_store.lock().unwrap().register_paths(&paths);
                        if let Ok((offer_id, entries)) = registered {
                            let _ = out_tx.send(SessionPacket::Control(
                                SessionMessage::DropFilesTransfer { offer_id, entries },
                            ));
                        }
                    }
                    ActiveSessionCmd::FetchChunk(req) => {
                        let req_id = next_req_id.fetch_add(1, Ordering::Relaxed);
                        pending_fetches.lock().unwrap().insert(req_id, req.reply_tx);
                        let _ = out_tx.send(SessionPacket::Control(SessionMessage::FileReadRequest {
                            req_id,
                            offer_id: req.offer_id,
                            file_index: req.file_index,
                            offset: req.offset,
                            length: req.length,
                        }));
                    }
                }
            }
        }
    }

    let _ = stop_tx.send(());
    drop(out_tx);
    let _ = reader_task.await;
    let _ = writer_task.await;
    drop(clipboard_bridge);
    Ok(())
}
