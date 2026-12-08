use d_remote_protocol::{PeerRole, SignalingMessage};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Instant;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, Mutex, RwLock};
use tokio_rustls::server::TlsStream;
use uuid::Uuid;

pub struct RegisteredDevice {
    pub tx: mpsc::UnboundedSender<SignalingMessage>,
    pub public_addr: SocketAddr,
    pub local_addrs: Vec<SocketAddr>,
}

pub struct PendingRelaySession {
    pub relay_token: String,
    pub created_at: Instant,
    pub waiting_peer: Option<(PeerRole, TlsStream<TcpStream>, oneshot::Sender<()>)>,
}

pub struct ServerState {
    pub relay_port: u16,
    pub devices: RwLock<HashMap<String, RegisteredDevice>>,
    pub pending_relays: Mutex<HashMap<Uuid, PendingRelaySession>>,
}

impl ServerState {
    pub fn new(relay_port: u16) -> Self {
        Self {
            relay_port,
            devices: RwLock::new(HashMap::new()),
            pending_relays: Mutex::new(HashMap::new()),
        }
    }

    pub async fn cleanup_expired_relays(&self) {
        let mut map = self.pending_relays.lock().await;
        map.retain(|_, session| session.created_at.elapsed().as_secs() < 60);
    }
}
