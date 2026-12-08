#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::Result;
use clap::Parser;
use d_remote_client::config::ClientConfig;
use d_remote_client::service;
use d_remote_client::ui::{apply_brand_theme, load_app_icon, DRemoteApp};
use eframe::egui;
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(name = "d-remote-client", about = "D-Remote Windows Remote Desktop client")]
struct Args {
    /// Signaling server hostname or IP (overrides saved config)
    #[arg(long)]
    server_host: Option<String>,

    /// Signaling server TLS port (overrides saved config)
    #[arg(long)]
    signaling_port: Option<u16>,

    /// Install D-Remote as a Windows LocalSystem Service (requires Administrator)
    #[arg(long)]
    install_service: bool,

    /// Uninstall the D-Remote Windows Service (requires Administrator)
    #[arg(long)]
    uninstall_service: bool,

    /// Internal flag invoked by Windows Service Control Manager
    #[arg(long, hide = true)]
    run_service: bool,

    /// Optional unattended password to store when running --install-service
    #[arg(long)]
    unattended_password: Option<String>,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();

    if args.run_service {
        return service::run_service_dispatcher();
    }
    if args.install_service {
        return service::install_service(
            args.server_host,
            args.signaling_port,
            args.unattended_password,
        );
    }
    if args.uninstall_service {
        return service::uninstall_service();
    }

    let mut cfg = ClientConfig::load();
    if let Some(h) = args.server_host {
        cfg.server_host = h;
    }
    if let Some(p) = args.signaling_port {
        cfg.signaling_port = p;
    }

    // Create a multi-threaded Tokio runtime for background networking
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let _guard = rt.enter();

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([840.0, 610.0])
        .with_min_inner_size([740.0, 580.0]);

    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "D-Remote",
        native_options,
        Box::new(move |cc| {
            apply_brand_theme(&cc.egui_ctx);
            Ok(Box::new(DRemoteApp::new(&cc.egui_ctx, cfg)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe error: {}", e))?;

    Ok(())
}
