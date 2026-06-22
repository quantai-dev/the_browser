//! BrowserCore — lightweight initialisation hub.
//!
//! In the GTK4 architecture, the window owns its own state and signal handlers.
//! BrowserCore's job is narrowed to: set up the Tokio pipeline, hand channels
//! to the first window, and hold the pipeline thread alive for the process
//! lifetime.

use std::sync::mpsc;

use anyhow::Result;

use crate::learn::events::{CapturedEvent, UiUpdate};
use crate::learn::pipeline_loop;
use crate::storage::db::Db;

/// Central browser state. One instance per process.
pub struct BrowserCore {
    pub capture_tx: mpsc::Sender<CapturedEvent>,
    pub ui_rx:      Option<mpsc::Receiver<UiUpdate>>,
    /// Kept alive until the process exits.
    _pipeline_thread: std::thread::JoinHandle<()>,
}

impl BrowserCore {
    pub fn new(db: Db) -> Result<Self> {
        let (capture_tx, capture_rx) = mpsc::channel::<CapturedEvent>();
        let (ui_tx,      ui_rx)      = mpsc::channel::<UiUpdate>();

        let pipeline_thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(pipeline_loop(capture_rx, ui_tx, db));
        });

        Ok(Self {
            capture_tx,
            ui_rx: Some(ui_rx),
            _pipeline_thread: pipeline_thread,
        })
    }

    /// Take the `ui_rx` receiver — must be given to the first window on startup.
    /// Panics if called more than once (single-window Phase 1; extend to a
    /// broadcast channel for multi-window support).
    pub fn take_ui_rx(&mut self) -> mpsc::Receiver<UiUpdate> {
        self.ui_rx.take().expect("ui_rx already taken")
    }
}
