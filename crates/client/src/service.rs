#[cfg(windows)]
mod win_service {
    use crate::config::ClientConfig;
    use crate::network::{spawn_client_network_with_options, NetworkEvent};
    use anyhow::{bail, Context, Result};
    use d_remote_protocol::generate_session_password;
    use std::ffi::OsString;
    use std::process::Command;
    use std::time::Duration;
    use tracing::{error, info};
    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};

    pub const SERVICE_NAME: &str = "DRemoteService";
    pub const SERVICE_DISPLAY_NAME: &str = "D-Remote Background Service";

    /// Install `DRemoteService` as an automatic LocalSystem Windows Service.
    /// Must be run from an elevated (Administrator) PowerShell/CMD.
    pub fn install_service(
        server_host: Option<String>,
        signaling_port: Option<u16>,
        unattended_password: Option<String>,
    ) -> Result<()> {
        let mut cfg = ClientConfig::load_service();
        let user_cfg = ClientConfig::load();
        if cfg.device_id.is_none() {
            cfg.device_id = user_cfg.device_id;
        }
        cfg.server_host = server_host.unwrap_or(user_cfg.server_host);
        cfg.signaling_port = signaling_port.unwrap_or(user_cfg.signaling_port);
        if let Some(pw) = unattended_password.or(user_cfg.unattended_password) {
            if !pw.is_empty() {
                cfg.unattended_password = Some(pw);
            }
        }
        cfg.save_service();

        let exe = std::env::current_exe().context("failed to determine executable path")?;
        let bin_path = format!("\"{}\" --run-service", exe.display());

        let status = Command::new("sc.exe")
            .args([
                "create",
                SERVICE_NAME,
                &format!("binPath= {}", bin_path),
                "start=",
                "auto",
                "DisplayName=",
                SERVICE_DISPLAY_NAME,
            ])
            .status()
            .context("failed to execute sc.exe create")?;

        if !status.success() {
            bail!("sc.exe create failed (run as Administrator)");
        }

        let _ = Command::new("sc.exe")
            .args([
                "description",
                SERVICE_NAME,
                "Enables unattended remote access, UAC, and Lock Screen control for D-Remote.",
            ])
            .status();

        let _ = Command::new("sc.exe")
            .args(["start", SERVICE_NAME])
            .status();

        Ok(())
    }

    /// Stop and remove `DRemoteService` from Windows SCM.
    pub fn uninstall_service() -> Result<()> {
        let _ = Command::new("sc.exe")
            .args(["stop", SERVICE_NAME])
            .status();

        let status = Command::new("sc.exe")
            .args(["delete", SERVICE_NAME])
            .status()
            .context("failed to execute sc.exe delete")?;

        if !status.success() {
            bail!("sc.exe delete failed (run as Administrator)");
        }
        Ok(())
    }

    define_windows_service!(ffi_service_main, service_main);

    /// Entry point called by Windows Service Control Manager (`--run-service`).
    pub fn run_service_dispatcher() -> Result<()> {
        service_dispatcher::start(SERVICE_NAME, ffi_service_main)
            .context("failed to start Windows service dispatcher")
    }

    fn service_main(_arguments: Vec<OsString>) {
        if let Err(e) = run_service_inner() {
            error!("DRemoteService exited with error: {:#}", e);
        }
    }

    fn run_service_inner() -> Result<()> {
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();

        let status_handle = service_control_handler::register(SERVICE_NAME, move |control_event| {
            match control_event {
                ServiceControl::Stop | ServiceControl::Shutdown => {
                    let _ = stop_tx.send(());
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                _ => ServiceControlHandlerResult::NotImplemented,
            }
        })?;

        status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::Running,
            controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        })?;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;

        rt.block_on(async move {
            let mut cfg = ClientConfig::load_service();
            let session_pw = generate_session_password();
            let mut handle = spawn_client_network_with_options(
                cfg.server_host.clone(),
                cfg.signaling_port,
                cfg.device_id.clone(),
                session_pw,
                cfg.unattended_password.clone(),
                true,
            );

            info!("DRemoteService network agent started");

            loop {
                if stop_rx.try_recv().is_ok() {
                    info!("DRemoteService received stop signal");
                    break;
                }
                while let Ok(ev) = handle.event_rx.try_recv() {
                    if let NetworkEvent::Registered { device_id, .. } = ev {
                        if cfg.device_id.as_deref() != Some(device_id.as_str()) {
                            cfg.device_id = Some(device_id);
                            cfg.save_service();
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });

        status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::Stopped,
            controls_accepted: ServiceControlAccept::empty(),
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        })?;

        Ok(())
    }
}

#[cfg(windows)]
pub use win_service::{install_service, run_service_dispatcher, uninstall_service};
