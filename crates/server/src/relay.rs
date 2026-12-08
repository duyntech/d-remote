use anyhow::Result;
use d_remote_protocol::framing::{read_json_frame, write_json_frame};
use d_remote_protocol::{RelayJoin, RelayJoined};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_rustls::TlsAcceptor;
use tracing::{debug, info, warn};

use crate::state::ServerState;

pub async fn run_relay_loop(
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
                    if let Err(e) = handle_relay_client(tls_stream, state).await {
                        debug!("relay client {} ended: {:#}", peer_addr, e);
                    }
                }
                Err(e) => {
                    warn!("relay TLS handshake failed from {}: {}", peer_addr, e);
                }
            }
        });
    }
}

async fn handle_relay_client(
    mut stream: tokio_rustls::server::TlsStream<tokio::net::TcpStream>,
    state: Arc<ServerState>,
) -> Result<()> {
    let Some(join) = read_json_frame::<_, RelayJoin>(&mut stream).await? else {
        return Ok(());
    };

    let paired_stream = {
        let mut relays = state.pending_relays.lock().await;
        let Some(entry) = relays.get_mut(&join.session_id) else {
            let _ = write_json_frame(
                &mut stream,
                &RelayJoined {
                    ok: false,
                    message: Some("Unknown or expired session".to_string()),
                },
            )
            .await;
            return Ok(());
        };

        if entry.relay_token != join.relay_token {
            let _ = write_json_frame(
                &mut stream,
                &RelayJoined {
                    ok: false,
                    message: Some("Invalid relay token".to_string()),
                },
            )
            .await;
            return Ok(());
        }

        if let Some((other_role, other_stream, done_tx)) = entry.waiting_peer.take() {
            if other_role == join.role {
                // Put back and reject duplicate role
                entry.waiting_peer = Some((other_role, other_stream, done_tx));
                let _ = write_json_frame(
                    &mut stream,
                    &RelayJoined {
                        ok: false,
                        message: Some("Duplicate peer role".to_string()),
                    },
                )
                .await;
                return Ok(());
            }
            relays.remove(&join.session_id);
            Some((other_stream, done_tx))
        } else {
            let (done_tx, done_rx) = oneshot::channel();
            entry.waiting_peer = Some((join.role, stream, done_tx));
            drop(relays);

            // Wait until the second peer pairs with us or timeout
            let _ = tokio::time::timeout(Duration::from_secs(30), done_rx).await;
            return Ok(());
        }
    };

    if let Some((mut peer_a, done_tx)) = paired_stream {
        let mut peer_b = stream;
        let ok_msg = RelayJoined {
            ok: true,
            message: None,
        };
        write_json_frame(&mut peer_a, &ok_msg).await?;
        write_json_frame(&mut peer_b, &ok_msg).await?;

        info!("Relay bridge active for session {}", join.session_id);
        let result = tokio::io::copy_bidirectional(&mut peer_a, &mut peer_b).await;
        match result {
            Ok((a_to_b, b_to_a)) => {
                info!(
                    "Relay session {} closed cleanly ({} / {} bytes)",
                    join.session_id, a_to_b, b_to_a
                );
            }
            Err(e) => {
                debug!("Relay session {} closed: {}", join.session_id, e);
            }
        }
        let _ = done_tx.send(());
    }

    Ok(())
}
