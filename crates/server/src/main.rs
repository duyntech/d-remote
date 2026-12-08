use anyhow::Result;
use clap::Parser;
use d_remote_server::{start_server, ServerConfig};
use std::net::SocketAddr;
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(name = "d-remote-server", about = "Signaling and Relay server for d-remote")]
struct Args {
    /// Address to bind the TLS Signaling server
    #[arg(long, default_value = "0.0.0.0:7443")]
    signaling_addr: SocketAddr,

    /// Address to bind the TLS Relay server
    #[arg(long, default_value = "0.0.0.0:7444")]
    relay_addr: SocketAddr,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    let _running = start_server(ServerConfig {
        signaling_addr: args.signaling_addr,
        relay_addr: args.relay_addr,
    })
    .await?;

    tokio::signal::ctrl_c().await?;
    tracing::info!("Shutting down d-remote-server");
    Ok(())
}
