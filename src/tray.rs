//! System tray icon via the StatusNotifierItem D-Bus protocol (ksni).
//!
//! Ubuntu/GNOME requires the AppIndicator GNOME Shell extension for the icon
//! to appear. KDE Plasma and most other DEs support it natively.
//!
//! Returns a `std::sync::mpsc::Receiver<TrayEvent>` that the GTK main thread
//! polls via a `glib::timeout_add_local` timer.

use std::sync::mpsc;

use ksni::menu::StandardItem;
use ksni::{MenuItem, Tray, TrayService};

// ── Events ─────────────────────────────────────────────────────────────────

#[derive(Debug)]
pub enum TrayEvent {
    /// Open (or focus) the browser window.
    OpenWindow,
    /// Exit the application completely.
    Quit,
}

// ── Tray ───────────────────────────────────────────────────────────────────

struct AppTray {
    sender: mpsc::Sender<TrayEvent>,
}

impl Tray for AppTray {
    fn id(&self) -> String {
        "com.example.thebrowser".into()
    }

    fn title(&self) -> String {
        "The Browser".into()
    }

    fn icon_name(&self) -> String {
        "web-browser".into()
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            MenuItem::Standard(StandardItem {
                label: "Open Window".into(),
                icon_name: "window-new".into(),
                activate: Box::new(|t: &mut Self| {
                    let _ = t.sender.send(TrayEvent::OpenWindow);
                }),
                ..Default::default()
            }),
            MenuItem::Separator,
            MenuItem::Standard(StandardItem {
                label: "Quit".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|t: &mut Self| {
                    let _ = t.sender.send(TrayEvent::Quit);
                }),
                ..Default::default()
            }),
        ]
    }
}

// ── Spawn ──────────────────────────────────────────────────────────────────

/// Spawn the tray icon on a dedicated background thread.
///
/// Returns the receiver end; poll it on the GTK main thread via
/// `glib::timeout_add_local`.
pub fn spawn_tray() -> mpsc::Receiver<TrayEvent> {
    let (tx, rx) = mpsc::channel();

    std::thread::spawn(move || {
        let service = TrayService::new(AppTray { sender: tx });
        if let Err(e) = service.run() {
            tracing::warn!("tray exited: {}", e);
        }
    });

    rx
}
