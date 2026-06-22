pub mod auth;
pub mod cluster;
pub mod events;
pub mod replay;
pub mod schema;
pub mod session;

use std::sync::mpsc;
use tracing::{error, debug};

use events::{CapturedEvent, UiUpdate};
use session::SessionManager;
use crate::storage::db::Db;

/// Entry point for the Tokio pipeline task.
/// Runs forever, consuming CapturedEvents and writing to the DB.
/// Sends UiUpdates back to the main thread when new endpoints are found.
pub async fn pipeline_loop(
    capture_rx: mpsc::Receiver<CapturedEvent>,
    ui_tx:      mpsc::Sender<UiUpdate>,
    db:         Db,
) {
    let mut session_mgr = SessionManager::new();

    loop {
        // Block until an event arrives (this is a std channel, so we use
        // recv() which is blocking — run this in a tokio::task::spawn_blocking
        // wrapper or use tokio::sync::mpsc instead for true async).
        let event = match capture_rx.recv() {
            Ok(e)  => e,
            Err(_) => {
                debug!("capture channel closed, flushing and exiting pipeline");
                let _ = session_mgr.flush_all(&db).await;
                return;
            }
        };

        match event {
            CapturedEvent::Http(req) => {
                if !req.is_api_candidate() {
                    continue;
                }
                match session_mgr.process_http(&req, &db).await {
                    Ok(Some(domain)) => push_ui_update(&domain, &db, &ui_tx).await,
                    Ok(None) => {}
                    Err(e) => error!("pipeline HTTP error: {}", e),
                }
            }
            CapturedEvent::Ws(frame) => {
                match session_mgr.process_ws(&frame, &db).await {
                    Ok(Some(domain)) => push_ws_ui_update(&domain, &db, &ui_tx).await,
                    Ok(None) => {}
                    Err(e) => error!("pipeline WS error: {}", e),
                }
            }
        }
    }
}

async fn push_ui_update(domain: &str, db: &Db, ui_tx: &mpsc::Sender<UiUpdate>) {
    let t0 = std::time::Instant::now();
    match db.query_endpoints_json(domain).await {
        Ok(json) => {
            let elapsed = t0.elapsed();
            if elapsed.as_millis() > 50 {
                tracing::warn!("slow db query for {domain}: {elapsed:?} ({} bytes)", json.len());
            } else {
                debug!("db query for {domain}: {elapsed:?} ({} bytes)", json.len());
            }
            // window_id=0, tab_id=0: the main thread will route to the active tab
            let _ = ui_tx.send(UiUpdate {
                window_id: 0,
                tab_id:    0,
                json,
            });
        }
        Err(e) => error!("ui update query failed: {}", e),
    }
}

async fn push_ws_ui_update(domain: &str, db: &Db, ui_tx: &mpsc::Sender<UiUpdate>) {
    let t0 = std::time::Instant::now();
    match db.query_ws_endpoints_json(domain).await {
        Ok(json) => {
            let elapsed = t0.elapsed();
            if elapsed.as_millis() > 50 {
                tracing::warn!("slow ws db query for {domain}: {elapsed:?} ({} bytes)", json.len());
            } else {
                debug!("ws db query for {domain}: {elapsed:?} ({} bytes)", json.len());
            }
            // WebSocket endpoints are sent separately - could prefix with "ws:" or use separate field
            // For now, window_id=1 indicates WebSocket data
            let _ = ui_tx.send(UiUpdate {
                window_id: 1, // Indicates WebSocket data
                tab_id:    0,
                json,
            });
        }
        Err(e) => error!("ws ui update query failed: {}", e),
    }
}
