use d_remote_client::network::{
    spawn_client_network_with_options, NetworkCommand, NetworkEvent,
};
use d_remote_server::{start_server, ServerConfig};
use std::time::Duration;
use tokio::time::timeout;

async fn recv_event(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<NetworkEvent>,
) -> NetworkEvent {
    timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("timed out waiting for NetworkEvent")
        .expect("event channel closed unexpectedly")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_m1_m2_m3_signaling_relay_auth_streaming_and_rdp_file_copy() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();

    let server = start_server(ServerConfig {
        signaling_addr: "127.0.0.1:0".parse().unwrap(),
        relay_addr: "127.0.0.1:0".parse().unwrap(),
    })
    .await
    .expect("failed to start server");

    let host_password = "XY78ZQ".to_string();
    let unattended_password = "MYFIXED99".to_string();
    let mut host = spawn_client_network_with_options(
        "127.0.0.1".to_string(),
        server.signaling_addr.port(),
        None,
        host_password.clone(),
        Some(unattended_password.clone()),
        false,
    );

    let host_id = match recv_event(&mut host.event_rx).await {
        NetworkEvent::Registered { device_id, .. } => device_id,
        other => panic!("expected Host Registered, got {:?}", other),
    };

    let mut viewer = spawn_client_network_with_options(
        "127.0.0.1".to_string(),
        server.signaling_addr.port(),
        None,
        "UNUSED".to_string(),
        None,
        false,
    );

    let _viewer_id = match recv_event(&mut viewer.event_rx).await {
        NetworkEvent::Registered { device_id, .. } => device_id,
        other => panic!("expected Viewer Registered, got {:?}", other),
    };

    // 1. Wrong password -> rejected
    viewer
        .cmd_tx
        .send(NetworkCommand::ConnectToPeer {
            target_device_id: host_id.clone(),
            password: "WRONG1".to_string(),
        })
        .unwrap();

    match recv_event(&mut host.event_rx).await {
        NetworkEvent::IncomingSessionRejected { reason, .. } => {
            assert!(reason.contains("Invalid password"));
        }
        other => panic!("expected IncomingSessionRejected, got {:?}", other),
    }

    match recv_event(&mut viewer.event_rx).await {
        NetworkEvent::OutgoingSessionFailed(err) => {
            assert!(err.contains("Invalid password"));
        }
        other => panic!("expected OutgoingSessionFailed, got {:?}", other),
    }

    // 2. Valid unattended fixed password -> authenticated + MonitorList + Ping/Pong + real VideoFrame
    viewer
        .cmd_tx
        .send(NetworkCommand::ConnectToPeer {
            target_device_id: host_id.clone(),
            password: unattended_password,
        })
        .unwrap();

    match recv_event(&mut host.event_rx).await {
        NetworkEvent::IncomingSessionAuthenticated { .. } => {}
        other => panic!("expected IncomingSessionAuthenticated, got {:?}", other),
    }

    match recv_event(&mut viewer.event_rx).await {
        NetworkEvent::OutgoingSessionReady {
            host_id: connected_id,
            ..
        } => {
            assert_eq!(connected_id, host_id);
        }
        other => panic!("expected OutgoingSessionReady, got {:?}", other),
    }

    viewer.cmd_tx.send(NetworkCommand::SendPing).unwrap();

    let mut got_monitors = false;
    let mut got_pong = false;
    while !(got_monitors && got_pong) {
        match recv_event(&mut viewer.event_rx).await {
            NetworkEvent::MonitorsUpdated(monitors) => {
                assert!(!monitors.is_empty(), "expected at least 1 monitor");
                got_monitors = true;
            }
            NetworkEvent::PongReceived { rtt_ms } => {
                assert!(rtt_ms < 2000, "unexpectedly high loopback RTT: {}ms", rtt_ms);
                got_pong = true;
            }
            other => panic!("unexpected Viewer event: {:?}", other),
        }
    }

    // Wait up to 3s for at least one real captured & decoded screen frame
    let mut got_frame = false;
    for _ in 0..60 {
        if let Some(frame) = viewer.latest_frame.lock().unwrap().as_ref() {
            assert!(frame.width > 0 && frame.height > 0);
            assert_eq!(frame.rgba.len(), frame.width * frame.height * 4);
            got_frame = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(got_frame, "expected Viewer to receive a decoded screen frame from Host");

    // 3. M3: Bidirectional RDP-style virtual file copy (Host -> Viewer and Viewer -> Host)
    let tmp_dir = std::env::temp_dir().join(format!("d_remote_m3_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // 3a. Host -> Viewer (multi-chunk 150 KB binary file)
    let host_file = tmp_dir.join("from_host.bin");
    let host_payload: Vec<u8> = (0..150_000).map(|i| ((i * 31) % 256) as u8).collect();
    std::fs::write(&host_file, &host_payload).unwrap();

    host.cmd_tx
        .send(NetworkCommand::OfferLocalFiles(vec![host_file.clone()]))
        .unwrap();

    let (offer_id, entries) = match recv_event(&mut viewer.event_rx).await {
        NetworkEvent::RemoteFilesOffered { offer_id, entries } => (offer_id, entries),
        other => panic!("expected Viewer RemoteFilesOffered, got {:?}", other),
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].relative_path, "from_host.bin");
    assert_eq!(entries[0].size, host_payload.len() as u64);

    let mut received = Vec::new();
    let mut offset = 0u64;
    loop {
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
        viewer
            .cmd_tx
            .send(NetworkCommand::FetchRemoteFileChunk {
                offer_id,
                file_index: entries[0].index,
                offset,
                length: 64 * 1024,
                reply_tx,
            })
            .unwrap();
        let (chunk, eof) = reply_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("chunk fetch timed out")
            .expect("chunk fetch failed");
        offset += chunk.len() as u64;
        received.extend_from_slice(&chunk);
        if eof {
            break;
        }
    }
    assert_eq!(received, host_payload);

    // 3b. Viewer -> Host
    let viewer_file = tmp_dir.join("from_viewer.txt");
    let viewer_payload = b"Direct Ctrl+C / Ctrl+V from Viewer to Host!".to_vec();
    std::fs::write(&viewer_file, &viewer_payload).unwrap();

    viewer
        .cmd_tx
        .send(NetworkCommand::OfferLocalFiles(vec![viewer_file.clone()]))
        .unwrap();

    let (v_offer_id, v_entries) = match recv_event(&mut host.event_rx).await {
        NetworkEvent::RemoteFilesOffered { offer_id, entries } => (offer_id, entries),
        other => panic!("expected Host RemoteFilesOffered, got {:?}", other),
    };
    assert_eq!(v_entries.len(), 1);
    assert_eq!(v_entries[0].relative_path, "from_viewer.txt");

    let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
    host.cmd_tx
        .send(NetworkCommand::FetchRemoteFileChunk {
            offer_id: v_offer_id,
            file_index: v_entries[0].index,
            offset: 0,
            length: 4096,
            reply_tx,
        })
        .unwrap();
    let (v_chunk, v_eof) = reply_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("reverse chunk fetch timed out")
        .expect("reverse chunk fetch failed");
    assert!(v_eof);
    assert_eq!(v_chunk, viewer_payload);

    // 3c. Phase 2: Drag & Drop file from Viewer -> saved on Host Desktop/target dir
    let drop_file = tmp_dir.join(format!("d_remote_drop_test_{}.txt", std::process::id()));
    let drop_payload = b"Phase 2 Drag and Drop payload!".to_vec();
    std::fs::write(&drop_file, &drop_payload).unwrap();

    viewer
        .cmd_tx
        .send(NetworkCommand::DropFilesToRemote(vec![drop_file.clone()]))
        .unwrap();

    match recv_event(&mut viewer.event_rx).await {
        NetworkEvent::DropFilesCompleted {
            ok,
            saved_count,
            target_dir,
            error,
        } => {
            assert!(ok, "expected drop success, got error: {:?}", error);
            assert_eq!(saved_count, 1);
            let saved_path = std::path::Path::new(&target_dir)
                .join(drop_file.file_name().unwrap());
            let saved_bytes = std::fs::read(&saved_path).expect("dropped file should exist on host");
            assert_eq!(saved_bytes, drop_payload);
            let _ = std::fs::remove_file(&saved_path);
        }
        other => panic!("expected DropFilesCompleted, got {:?}", other),
    }

    let _ = std::fs::remove_dir_all(&tmp_dir);

    // 4. Clean disconnect
    viewer.cmd_tx.send(NetworkCommand::DisconnectSession).unwrap();
    match recv_event(&mut host.event_rx).await {
        NetworkEvent::SessionEnded(_) => {}
        other => panic!("expected Host SessionEnded, got {:?}", other),
    }
}
