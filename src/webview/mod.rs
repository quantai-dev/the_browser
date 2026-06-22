//! WebView abstraction — the swappable content-rendering layer.
//!
//! `WebViewHandle` is the single trait every web engine backend must implement.
//! `WebContext` is the factory that creates handles sharing a cookie jar and cache.
//!
//! # Current backend
//! `webkit` (WebKitGTK 6.0, GTK4, Linux) — see `webkit.rs`.
//!
//! # Porting to macOS / Windows
//! The `gtk_widget()` method is the only GTK4-specific surface in this trait.
//! A macOS port would swap both the chrome (GTK4 → AppKit) and this backend
//! (WebKitGTK → WKWebView), keeping all the navigation / capture / scripting
//! contract the same. The `wry` crate wraps all three platform WebViews and
//! is the recommended starting point for multi-platform work.

use std::sync::mpsc;

use crate::learn::events::CapturedEvent;

// ── Backend modules ────────────────────────────────────────────────────────

#[cfg(feature = "webview")]
pub mod webkit;

#[cfg(feature = "webview")]
pub mod native;

#[cfg(test)]
pub mod mock;

// ── Core traits ────────────────────────────────────────────────────────────

/// A single web-view instance. Every method must be called on the GTK main thread.
pub trait WebViewHandle: 'static {
    // ── Navigation ────────────────────────────────────────────────────────

    fn navigate(&self, url: &str);
    fn go_back(&self);
    fn go_forward(&self);
    fn reload(&self);
    fn stop_loading(&self);

    // ── State queries ─────────────────────────────────────────────────────

    fn url(&self) -> Option<String>;
    #[allow(dead_code)]
    fn title(&self) -> Option<String>;
    fn can_go_back(&self) -> bool;
    fn can_go_forward(&self) -> bool;
    fn is_loading(&self) -> bool;

    // ── Scripting ─────────────────────────────────────────────────────────

    /// Inject a JS user script that runs at document-start in the top frame.
    fn add_user_script(&self, source: &str);
    /// Evaluate JS on the page; result is discarded.
    #[allow(dead_code)]
    fn evaluate_script(&self, script: &str);

    // ── Capture ───────────────────────────────────────────────────────────

    /// Wire up all HTTP and WebSocket capture signal handlers.
    /// Called once immediately after view creation.
    fn connect_capture(&self, tx: mpsc::Sender<CapturedEvent>);

    // ── Change notifications (always called on GTK main thread) ───────────

    /// Called whenever the view's URI changes.
    fn connect_url_changed(&self, f: Box<dyn Fn(Option<String>) + 'static>);
    /// Called whenever the page title changes.
    fn connect_title_changed(&self, f: Box<dyn Fn(Option<String>) + 'static>);
    /// `f(is_loading)` — `true` while a page load is in progress.
    fn connect_load_changed(&self, f: Box<dyn Fn(bool) + 'static>);

    // ── Developer tools ───────────────────────────────────────────────────

    /// Open the built-in developer/inspector tool for this view.
    /// Default is a no-op for backends that don't expose one.
    fn show_inspector(&self) {}

    // ── GTK4 integration ──────────────────────────────────────────────────

    /// The GTK4 widget to insert into the window layout.
    /// Ownership stays with the backend; callers should not destroy it directly.
    ///
    /// Only present when the `webview` feature is enabled.  Future non-GTK
    /// backends omit this method; their chrome replacement provides the
    /// equivalent embedding hook.
    #[cfg(feature = "webview")]
    fn gtk_widget(&self) -> gtk4::Widget;
}

/// Shared browsing context: one cookie jar, one cache, shared permissions.
/// Create exactly one per process; all views share it.
pub trait WebContext: 'static + Sized {
    /// Initialise the context. Returns an error if the display is unavailable.
    fn new() -> anyhow::Result<Self>;
    /// Create a new view that participates in this context.
    fn new_view(&self) -> Box<dyn WebViewHandle>;

    /// Returns a receiver for new tab requests triggered by web content
    /// (middle-click, target="_blank", context menu).
    /// Returns None if the backend doesn't support this feature.
    #[cfg(feature = "webview")]
    fn new_tab_receiver(&self) -> Option<mpsc::Receiver<NewTabRequest>> { None }
}

/// A request from the web engine to open a new tab.
/// Created when the user middle-clicks a link, a link has target="_blank",
/// or the context menu "Open Link in New Tab" is selected.
#[derive(Debug, Clone)]
pub struct NewTabRequest {
    /// The URL to open in the new tab.
    pub url: String,
}
