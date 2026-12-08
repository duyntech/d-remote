use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use uuid::Uuid;

/// Signaling messages exchanged between Client and Signaling Server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SignalingMessage {
    /// Client registers itself as available to receive connections.
    Register {
        device_id: Option<String>,
        local_addrs: Vec<SocketAddr>,
    },
    /// Server confirms registration and returns the assigned/confirmed Device ID and observed public address.
    Registered {
        device_id: String,
        public_addr: SocketAddr,
    },
    /// Keep-alive ping/pong.
    Heartbeat,
    HeartbeatAck,

    /// Viewer requests to connect to a Host by Device ID.
    ConnectRequest {
        target_device_id: String,
    },
    /// Sent to both Viewer and Host when a session is paired.
    SessionPaired {
        session_id: Uuid,
        role: PeerRole,
        peer_device_id: String,
        peer_public_addr: SocketAddr,
        peer_local_addrs: Vec<SocketAddr>,
        relay_token: String,
        relay_port: u16,
    },
    /// Error response from signaling server (e.g., target offline).
    Error {
        code: SignalingErrorCode,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeerRole {
    Host,
    Viewer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignalingErrorCode {
    TargetOffline,
    InvalidDeviceId,
    CannotConnectToSelf,
    InternalError,
}

/// Handshake sent by a client when opening a Relay tunnel connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayJoin {
    pub session_id: Uuid,
    pub role: PeerRole,
    pub relay_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayJoined {
    pub ok: bool,
    pub message: Option<String>,
}

/// Messages exchanged directly between Viewer and Host inside the session channel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SessionMessage {
    /// Host sends a random 32-byte nonce to authenticate the Viewer.
    AuthChallenge { nonce_hex: String },
    /// Viewer responds with HMAC-SHA256(password, nonce).
    AuthResponse { hmac_hex: String },
    /// Host accepts or rejects the Viewer.
    AuthResult {
        ok: bool,
        reason: Option<String>,
        host_name: Option<String>,
    },
    /// Keep-alive inside the remote session.
    Ping { timestamp_ms: u64 },
    Pong { timestamp_ms: u64 },
    /// Clean session teardown.
    Disconnect { reason: String },

    /// Host reports available monitors to Viewer.
    MonitorList { monitors: Vec<MonitorInfo> },
    /// Viewer asks Host to switch active captured monitor.
    SelectMonitor { index: u32 },
    /// Viewer adjusts streaming FPS / quality.
    SetStreamConfig { fps: u8, quality: u8 },
    /// Viewer sends mouse/keyboard input to Host.
    Input(RemoteInputEvent),

    /// Clipboard metadata offer for RDP-style virtual file copy (M3).
    ClipboardFilesOffer {
        offer_id: u64,
        entries: Vec<VirtualFileEntry>,
    },
    /// Plain text clipboard sync (M3).
    ClipboardText { text: String },
    /// On-demand chunk read request sent when the remote user presses Ctrl+V (IStream::Read).
    FileReadRequest {
        req_id: u64,
        offer_id: u64,
        file_index: u32,
        offset: u64,
        length: u32,
    },
    /// Error response if a requested file chunk cannot be read.
    FileReadError { req_id: u64, message: String },

    /// Phase 2: Drag & Drop files directly onto Remote Viewer -> Host saves to Desktop.
    DropFilesTransfer {
        offer_id: u64,
        entries: Vec<VirtualFileEntry>,
    },
    /// Host notifies Viewer that a Drag & Drop transfer completed or failed.
    DropFilesResult {
        offer_id: u64,
        ok: bool,
        saved_count: u32,
        target_dir: String,
        error: Option<String>,
    },

    /// Phase 2: Toggle remote audio streaming (Host -> Viewer).
    SetAudioEnabled { enabled: bool },
    /// Phase 2: Lock/unlock physical keyboard & mouse on Host (`BlockInput`).
    SetHostInputLock { locked: bool },
    /// Phase 2: Trigger Ctrl+Alt+Del Secure Attention Sequence on Host.
    SendCtrlAltDel,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MonitorInfo {
    pub index: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum MouseButtonKind {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RemoteInputEvent {
    /// Normalized coordinates (0.0..=1.0) within the currently selected monitor.
    MouseMove { x_norm: f32, y_norm: f32 },
    MouseButton {
        button: MouseButtonKind,
        pressed: bool,
        x_norm: f32,
        y_norm: f32,
    },
    /// Wheel deltas in Windows wheel units (120 per notch).
    MouseWheel { delta_x: i32, delta_y: i32 },
    /// Windows Virtual-Key code (VK_*).
    Key { vk_code: u16, pressed: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum VideoCodecId {
    Jpeg = 1,
}

impl TryFrom<u8> for VideoCodecId {
    type Error = anyhow::Error;
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Jpeg),
            other => anyhow::bail!("unsupported video codec id: {}", other),
        }
    }
}

/// Binary video frame packet (carried outside JSON for zero base64 overhead).
#[derive(Debug, Clone)]
pub struct VideoFramePacket {
    pub width: u16,
    pub height: u16,
    pub monitor_index: u8,
    pub codec: VideoCodecId,
    pub timestamp_ms: u64,
    pub data: Vec<u8>,
}

/// Binary file chunk response for on-demand RDP-style Ctrl+V streaming.
#[derive(Debug, Clone)]
pub struct FileChunkPacket {
    pub req_id: u64,
    pub offset: u64,
    pub eof: bool,
    pub data: Vec<u8>,
}

/// Binary PCM16 audio frame packet (Host -> Viewer).
#[derive(Debug, Clone)]
pub struct AudioFramePacket {
    pub sample_rate: u32,
    pub channels: u16,
    /// Interleaved signed 16-bit little-endian PCM samples.
    pub pcm16_le: Vec<u8>,
}

/// Multiplexed packet on the peer-to-peer / relay session stream.
#[derive(Debug, Clone)]
pub enum SessionPacket {
    Control(SessionMessage),
    Video(VideoFramePacket),
    FileData(FileChunkPacket),
    Audio(AudioFramePacket),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VirtualFileEntry {
    pub index: u32,
    pub relative_path: String,
    pub size: u64,
    pub is_dir: bool,
    pub modified_unix_secs: i64,
}
