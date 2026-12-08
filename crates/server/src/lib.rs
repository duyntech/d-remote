pub mod relay;
pub mod signaling;
pub mod state;

use anyhow::Result;
use d_remote_protocol::tls;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tracing::info;

use crate::state::ServerState;

pub struct ServerConfig {
    pub signaling_addr: SocketAddr,
    pub relay_addr: SocketAddr,
}

pub struct RunningServer {
    pub signaling_addr: SocketAddr,
    pub relay_addr: SocketAddr,
}

/// Bind and spawn both Signaling and Relay TLS servers.
pub async fn start_server(config: ServerConfig) -> Result<RunningServer> {
    let (cert, key) = tls::generate_self_signed_cert(vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "d-remote.local".to_string(),
    ])?;
    let tls_config = tls::make_server_tls_config(cert, key)?;
    let acceptor = TlsAcceptor::from(tls_config);

    let signaling_listener = TcpListener::bind(config.signaling_addr).await?;
    let relay_listener = TcpListener::bind(config.relay_addr).await?;

    let actual_signaling_addr = signaling_listener.local_addr()?;
    let actual_relay_addr = relay_listener.local_addr()?;

    let state = Arc::new(ServerState::new(actual_relay_addr.port()));

    info!("Signaling server listening on {}", actual_signaling_addr);
    info!("Relay server listening on {}", actual_relay_addr);

    let sig_state = Arc::clone(&state);
    let sig_acceptor = acceptor.clone();
    tokio::spawn(async move {
        if let Err(e) = signaling::run_signaling_loop(signaling_listener, sig_acceptor, sig_state).await {
            tracing::error!("signaling loop error: {:#}", e);
        }
    });

    let rel_state = Arc::clone(&state);
    let rel_acceptor = acceptor;
    tokio::spawn(async move {
        if let Err(e) = relay::run_relay_loop(relay_listener, rel_acceptor, rel_state).await {
            tracing::error!("relay loop error: {:#}", e);
        }
    });

    Ok(RunningServer {
        signaling_addr: actual_signaling_addr,
        relay_addr: actual_relay_addr,
    })
}
