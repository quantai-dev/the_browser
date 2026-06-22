//! The Browser — main entry point.
//!
//! Architecture:
//!   Main thread:   GLib event loop (`adw::Application::run`).
//!                  All GTK / WebKit calls happen here.
//!   Background:    Tokio runtime — capture → learn → DB pipeline.
//!   Tray thread:   Blocking D-Bus loop (ksni). Sends TrayEvents to main via mpsc.
//!   Bridge:        `std::sync::mpsc` channels.
//!
//! Feature flags:
//!   `webview` (default) — enables GTK4 / WebKit system deps and the full UI.
//!   Without this feature the binary exits with an informative error, but
//!   `cargo test --no-default-features` compiles and tests learn + storage.

#[cfg(feature = "webview")]
mod browser;
#[cfg(feature = "webview")]
mod core;
#[cfg(feature = "webview")]
mod tray;
mod learn;
mod storage;
mod ui;
mod webview;

use anyhow::Result;
use tracing_subscriber::EnvFilter;

use storage::db::Db;

fn main() -> Result<()> {
    // Default: debug for our own crate, warn for noisy third-party crates.
    // Override with RUST_LOG, e.g. RUST_LOG=the_browser=trace,webkit6=debug
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("the_browser=debug,warn")),
        )
        .with_target(false)
        .init();

    // ── Database (open synchronously before the event loop starts) ────────
    let data_dir = dirs::data_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("the_browser");
    std::fs::create_dir_all(&data_dir)?;
    let db_path = data_dir.join("browser.db");

    let rt = tokio::runtime::Runtime::new()?;
    let db = rt.block_on(Db::open(db_path.to_str().expect("non-UTF-8 db path")))?;
    drop(rt);

    // ── Full UI (requires webview feature) ────────────────────────────────
    #[cfg(feature = "webview")]
    run_ui(db)?;

    #[cfg(not(feature = "webview"))]
    {
        drop(db);
        return Err(anyhow::anyhow!(
            "compiled without `webview` feature — no UI available"
        ));
    }

    #[allow(unreachable_code)]
    Ok(())
}

#[cfg(feature = "webview")]
fn run_ui(db: Db) -> Result<()> {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::mpsc;
    use std::time::Duration;

    use gio::prelude::*;
    use gtk4::prelude::*;

    use crate::browser::window::BrowserWindow;
    use crate::core::BrowserCore;
    use crate::tray::{TrayEvent, spawn_tray};
    use crate::webview::webkit::WebKitContext;
    use crate::webview::WebContext;

    // ── Session restore ───────────────────────────────────────────────────
    let session_db = db.clone();

    let (initial_urls, initial_geometry) = {
        let rt = tokio::runtime::Runtime::new()?;
        rt.block_on(async {
            let urls = session_db.load_session().await?;
            let geo  = session_db.load_window_geometry().await?;
            Ok::<_, anyhow::Error>((urls, geo))
        })?
    };

    // ── BrowserCore: starts the pipeline thread ───────────────────────────
    let mut core = BrowserCore::new(db)?;
    let capture_tx = core.capture_tx.clone();
    let ui_rx = core.take_ui_rx();
    let _core = core;

    // ── GTK4 / libadwaita application ─────────────────────────────────────
    let app = libadwaita::Application::builder()
        .application_id("com.example.thebrowser")
        .flags(gio::ApplicationFlags::empty())
        .build();

    // ── Startup slots ─────────────────────────────────────────────────────
    let ui_rx_slot: Rc<RefCell<Option<mpsc::Receiver<learn::events::UiUpdate>>>> =
        Rc::new(RefCell::new(Some(ui_rx)));
    let initial_urls_slot: Rc<RefCell<Option<Vec<String>>>> =
        Rc::new(RefCell::new(Some(initial_urls)));

    // Tracks the live window (None when backgrounded).
    let live_window: Rc<RefCell<Option<Rc<BrowserWindow>>>> =
        Rc::new(RefCell::new(None));

    // ── open_window helper ────────────────────────────────────────────────
    // Shared between connect_activate and the tray event handler.
    let open_window: Rc<dyn Fn()> = {
        let live_window       = Rc::clone(&live_window);
        let ui_rx_slot        = Rc::clone(&ui_rx_slot);
        let initial_urls_slot = Rc::clone(&initial_urls_slot);
        let app_weak          = app.downgrade();
        let capture_tx        = capture_tx.clone();

        Rc::new(move || {
            // Focus existing window if already open.
            if let Some(bw) = live_window.borrow().as_ref() {
                bw.window.present();
                return;
            }

            let Some(app) = app_weak.upgrade() else { return };

            let urls   = initial_urls_slot.borrow_mut().take().unwrap_or_default();
            // Reuse the real ui_rx on first open; use a dead channel on
            // subsequent opens (learn panel won't show old data, but will
            // accumulate new captures normally).
            let ui_rx  = ui_rx_slot
                .borrow_mut()
                .take()
                .unwrap_or_else(|| mpsc::channel().1);

            let ctx = match WebKitContext::new() {
                Ok(c)  => c,
                Err(e) => {
                    tracing::error!("failed to create WebKitContext: {}", e);
                    return;
                }
            };

            let bw = BrowserWindow::new(
                &app,
                ctx,
                capture_tx.clone(),
                ui_rx,
                urls,
                initial_geometry,
            );

            // Clear live_window when the window is destroyed so the next
            // tray "Open Window" creates a fresh one.
            {
                let lw = Rc::clone(&live_window);
                bw.window.connect_destroy(move |_| {
                    *lw.borrow_mut() = None;
                });
            }

            *live_window.borrow_mut() = Some(bw);
        })
    };

    // ── connect_activate ──────────────────────────────────────────────────
    app.connect_activate({
        let open_window = Rc::clone(&open_window);
        move |_| { open_window(); }
    });

    // ── Hold: keep alive when the window is closed ────────────────────────
    // ApplicationExtManual::hold() returns a guard; drop it only on Quit.
    // Use the fully-qualified call to avoid collision with PermissionExt::hold.
    let _hold = gio::prelude::ApplicationExtManual::hold(&app);

    // ── System tray ───────────────────────────────────────────────────────
    let tray_rx = spawn_tray();

    // Poll the tray channel every 100 ms on the GTK main thread.
    {
        let open_window = Rc::clone(&open_window);
        let live_window = Rc::clone(&live_window);
        let app_weak    = app.downgrade();

        glib::timeout_add_local(Duration::from_millis(100), move || {
            while let Ok(event) = tray_rx.try_recv() {
                match event {
                    TrayEvent::OpenWindow => open_window(),
                    TrayEvent::Quit => {
                        if let Some(app) = app_weak.upgrade() {
                            // Snapshot session by closing window first.
                            if let Some(bw) = live_window.borrow().as_ref() {
                                bw.window.close();
                            }
                            app.quit();
                        }
                    }
                }
            }
            glib::ControlFlow::Continue
        });
    }

    let _live_window = live_window;
    let exit_code = app.run();

    // ── Session save ──────────────────────────────────────────────────────
    let urls     = _live_window.borrow().as_ref().map(|bw| bw.session_urls()).unwrap_or_default();
    let geometry = _live_window.borrow().as_ref().and_then(|bw| bw.session_geometry());

    {
        let rt = tokio::runtime::Runtime::new()?;
        if let Err(e) = rt.block_on(async {
            if !urls.is_empty() {
                session_db.save_session(&urls).await?;
            }
            if let Some((w, h)) = geometry {
                session_db.save_window_geometry(w, h).await?;
            }
            Ok::<_, anyhow::Error>(())
        }) {
            tracing::warn!("failed to save session: {}", e);
        }
    }

    if exit_code != glib::ExitCode::SUCCESS {
        anyhow::bail!("application exited with non-zero status");
    }
    Ok(())
}
