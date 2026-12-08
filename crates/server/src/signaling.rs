use anyhow::Result;
use d_remote_protocol::framing::{read_json_frame, write_json_frame};
use d_remote_protocol::{
    generate_device_id, normalize_device_id, PeerRole, SignalingErrorCode, SignalingMessage,
};
use rand::RngCore;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::state::{PendingRelaySession, RegisteredDevice, ServerState};

pub async fn run_signaling_loop(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    state: Arc<ServerState>,
) -> Result<()> {
    loop {
        let (tcp_stream, peer_addr) = listener.accept().await?;
        let acceptor = acceptor.clone();
        let state = Arc::clone(&state);

        tokio::spawn(async move {
            match acceptor.accept(tcp_stream).await {
                Ok(tls_stream) => {
                    if let Err(e) = handle_signaling_client(tls_stream, peer_addr, state).await {
                        debug!("signaling client {} disconnected: {:#}", peer_addr, e);
                    }
                }
                Err(e) => {
                    warn!("signaling TLS handshake failed from {}: {}", peer_addr, e);
                }
            }
        });
    }
}

async fn handle_signaling_client(
    tls_stream: tokio_rustls::server::TlsStream<tokio::net::TcpStream>,
    peer_addr: SocketAddr,
    state: Arc<ServerState>,
) -> Result<()> {
    let (mut reader, mut writer) = tokio::io::split(tls_stream);
    let (tx, mut rx) = mpsc::unbounded_channel::<SignalingMessage>();

    let writer_task = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if write_json_frame(&mut writer, &msg).await.is_err() {
                break;
            }
        }
    });

    let mut my_device_id: Option<String> = None;

    while let Some(msg) = read_json_frame::<_, SignalingMessage>(&mut reader).await? {
        match msg {
            SignalingMessage::Register {
                device_id,
                local_addrs,
            } => {
                let assigned_id = {
                    let mut devices = state.devices.write().await;
                    let candidate = device_id
                        .map(|id| normalize_device_id(&id))
                        .filter(|id| id.len() == 9);

                    let id = match candidate {
                        Some(id) => id,
                        None => loop {
                            let gen = generate_device_id();
                            if !devices.contains_key(&gen) {
                                break gen;
                            }
                        },
                    };

                    devices.insert(
                        id.clone(),
                        RegisteredDevice {
                            tx: tx.clone(),
                            public_addr: peer_addr,
                            local_addrs,
                        },
                    );
                    id
                };

                info!("Device {} registered from {}", assigned_id, peer_addr);
                my_device_id = Some(assigned_id.clone());
                let _ = tx.send(SignalingMessage::Registered {
                    device_id: assigned_id,
                    public_addr: peer_addr,
                });
            }

            SignalingMessage::Heartbeat => {
                let _ = tx.send(SignalingMessage::HeartbeatAck);
            }

            SignalingMessage::ConnectRequest { target_device_id } => {
                let target_id = normalize_device_id(&target_device_id);
                if target_id.len() != 9 {
                    let _ = tx.send(SignalingMessage::Error {
                        code: SignalingErrorCode::InvalidDeviceId,
                        message: "Device ID must be 9 digits".to_string(),
                    });
                    continue;
                }

                let Some(viewer_id) = my_device_id.clone() else {
                    let _ = tx.send(SignalingMessage::Error {
                        code: SignalingErrorCode::InternalError,
                        message: "Client must register before requesting a session".to_string(),
                    });
                    continue;
                };

                if target_id == viewer_id {
                    let _ = tx.send(SignalingMessage::Error {
                        code: SignalingErrorCode::CannotConnectToSelf,
                        message: "Cannot connect to your own Device ID".to_string(),
                    });
                    continue;
                }

                let devices = state.devices.read().await;
                let Some(host) = devices.get(&target_id) else {
                    let _ = tx.send(SignalingMessage::Error {
                        code: SignalingErrorCode::TargetOffline,
                        message: format!("Device {} is offline", target_id),
                    });
                    continue;
                };
                let Some(viewer) = devices.get(&viewer_id) else {
                    continue;
                };

                let session_id = Uuid::new_v4();
                let mut token_bytes = [0u8; 24];
                rand::thread_rng().fill_bytes(&mut token_bytes);
                let relay_token = hex::encode(token_bytes);

                state.cleanup_expired_relays().await;
                {
                    let mut relays = state.pending_relays.lock().await;
                    relays.insert(
                        session_id,
                        PendingRelaySession {
                            relay_token: relay_token.clone(),
                            created_at: Instant::now(),
                            waiting_peer: None,
                        },
                    );
                }

                info!(
                    "Pairing session {} (viewer {} -> host {})",
                    session_id, viewer_id, target_id
                );

                // Notify Host
                let _ = host.tx.send(SignalingMessage::SessionPaired {
                    session_id,
                    role: PeerRole::Host,
                    peer_device_id: viewer_id.clone(),
                    peer_public_addr: viewer.public_addr,
                    peer_local_addrs: viewer.local_addrs.clone(),
                    relay_token: relay_token.clone(),
                    relay_port: state.relay_port,
                });

                // Notify Viewer
                let _ = viewer.tx.send(SignalingMessage::SessionPaired {
                    session_id,
                    role: PeerRole::Viewer,
                    peer_device_id: target_id.clone(),
                    peer_public_addr: host.public_addr,
                    peer_local_addrs: host.local_addrs.clone(),
                    relay_token,
                    relay_port: state.relay_port,
                });
            }

            _ => {}
        }
    }

    if let Some(id) = my_device_id {
        let mut devices = state.devices.write().await;
        devices.remove(&id);
        info!("Device {} unregistered", id);
    }

    drop(tx);
    let _ = writer_task.await;
    Ok(())
}
