//! BrowserWindow — a GTK4 ApplicationWindow with a complete browser chrome.
//!
//! Layout (top to bottom):
//!   adw::TabBar    — tab strip (with "+" new-tab button at end)
//!   NavBar         — back / forward / reload / URL entry / learn toggle
//!   adw::TabView   — one WebView widget per tab (fills remaining space)
//!   LearnPanel     — collapsible bottom drawer (Revealer)
//!
//! The window is not generic — it stores a view factory closure
//! `Rc<dyn Fn() -> Box<dyn WebViewHandle>>` so the concrete `WebContext`
//! type does not bleed into the struct definition or any callers.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::time::Duration;

use gio::prelude::*;
use gtk4::prelude::*;

use crate::browser::tab::Tab;
use crate::learn::events::{CapturedEvent, UiUpdate};
use crate::ui::learn_panel::LearnPanel;
use crate::ui::url::normalise;
use crate::webview::native::NativeAppHandle;
use crate::webview::{NewTabRequest, WebContext, WebViewHandle};

// ── Replay request ─────────────────────────────────────────────────────────

/// Request to replay a captured API endpoint.
#[derive(Debug, Clone)]
pub struct ReplayRequest {
    pub endpoint_id: i64,
}

// ── Internal state ─────────────────────────────────────────────────────────

struct WindowState {
    tabs:      Vec<Tab>,
    make_view: Rc<dyn Fn() -> Box<dyn WebViewHandle>>,
    capture_tx: mpsc::Sender<CapturedEvent>,
}

impl WindowState {
    fn tab_for_page(&self, page: &libadwaita::TabPage) -> Option<&Tab> {
        self.tabs.iter().find(|t| &t.page == page)
    }
}

// ── BrowserWindow ──────────────────────────────────────────────────────────

pub struct BrowserWindow {
    pub window:          gtk4::ApplicationWindow,
    tab_view:            libadwaita::TabView,
    url_entry:           gtk4::Entry,
    back_btn:            gtk4::Button,
    fwd_btn:             gtk4::Button,
    reload_btn:          gtk4::Button,
    learn_toggle:        gtk4::ToggleButton,
    learn_panel:         LearnPanel,
    state:               Rc<RefCell<WindowState>>,
    session_snapshot:    Rc<RefCell<Vec<String>>>,
    geometry_snapshot:   Rc<RefCell<Option<(i32, i32)>>>,
}

impl BrowserWindow {
    /// Create a new browser window.
    ///
    /// Takes a concrete `WebContext` generically; stores it as an opaque
    /// view-factory closure so the struct itself stays non-generic.
    pub fn new<C: WebContext>(
        app:              &impl IsA<gtk4::Application>,
        ctx:              C,
        capture_tx:       mpsc::Sender<CapturedEvent>,
        ui_rx:            mpsc::Receiver<UiUpdate>,
        initial_urls:     Vec<String>,
        initial_geometry: Option<(i32, i32)>,
    ) -> Rc<Self> {
        // ── New tab channel ─────────────────────────────────────────────
        // Receive new tab requests from web content (middle-click, target="_blank").
        let new_tab_rx = ctx.new_tab_receiver();

        // ── Replay channel ────────────────────────────────────────────────
        // Channel for replay requests from the learn panel.
        let (replay_tx, replay_rx): (mpsc::Sender<i64>, mpsc::Receiver<i64>) = mpsc::channel();

        // ── View factory ─────────────────────────────────────────────────
        // Wrap context in Rc so the closure can be cloned (for new-tab button etc.)
        let ctx = Rc::new(ctx);
        let make_view: Rc<dyn Fn() -> Box<dyn WebViewHandle>> = {
            let ctx = Rc::clone(&ctx);
            Rc::new(move || ctx.new_view())
        };

        // Force dark mode at the GTK level so WebKitGTK reports
        // `prefers-color-scheme: dark` to all pages via the CSS media feature.
        libadwaita::StyleManager::default()
            .set_color_scheme(libadwaita::ColorScheme::ForceDark);

        // ── GTK4 window ──────────────────────────────────────────────────
        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("The Browser")
            .default_width(1280)
            .default_height(800)
            .build();

        // ── Tab view + bar ───────────────────────────────────────────────
        let tab_view = libadwaita::TabView::new();

        let tab_bar = libadwaita::TabBar::new();
        tab_bar.set_view(Some(&tab_view));
        tab_bar.set_autohide(false); // always show even with one tab

        // "+" new-tab button — sits immediately after the last tab
        let new_tab_btn = gtk4::Button::from_icon_name("tab-new-symbolic");
        new_tab_btn.add_css_class("flat");
        new_tab_btn.add_css_class("new-tab-btn");
        new_tab_btn.set_tooltip_text(Some("Open new tab"));
        new_tab_btn.set_valign(gtk4::Align::Center);

        // ── Nav bar ──────────────────────────────────────────────────────
        let nav_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        nav_box.add_css_class("browser-nav-bar");

        let back_btn   = gtk4::Button::from_icon_name("go-previous-symbolic");
        let fwd_btn    = gtk4::Button::from_icon_name("go-next-symbolic");
        let reload_btn = gtk4::Button::from_icon_name("view-refresh-symbolic");
        back_btn.set_sensitive(false);
        fwd_btn.set_sensitive(false);
        for b in &[&back_btn, &fwd_btn, &reload_btn] {
            b.add_css_class("flat");
        }

        let url_entry = gtk4::Entry::new();
        url_entry.set_hexpand(true);
        url_entry.set_placeholder_text(Some("Search or enter address"));

        let learn_toggle = gtk4::ToggleButton::new();
        learn_toggle.set_icon_name("media-record-symbolic");
        learn_toggle.set_tooltip_text(Some("Toggle learn panel"));
        learn_toggle.add_css_class("flat");

        // ── Overflow / "…" menu ──────────────────────────────────────────
        let overflow_menu = gio::Menu::new();
        overflow_menu.append(Some("New Tab"), Some("win.new-tab"));
        overflow_menu.append(Some("New Window"), Some("win.new-window"));
        overflow_menu.append(Some("History"), Some("win.history"));
        overflow_menu.append(Some("Developer Options"), Some("win.developer-options"));

        let menu_btn = gtk4::MenuButton::new();
        menu_btn.set_icon_name("view-more-symbolic");
        menu_btn.set_menu_model(Some(&overflow_menu));
        menu_btn.add_css_class("flat");
        menu_btn.set_valign(gtk4::Align::Center);
        menu_btn.set_tooltip_text(Some("Menu"));

        nav_box.append(&back_btn);
        nav_box.append(&fwd_btn);
        nav_box.append(&reload_btn);
        nav_box.append(&url_entry);
        nav_box.append(&menu_btn);

        // ── Learn panel ─n────────────────────────────────────────────────
        let mut learn_panel = LearnPanel::new();
        let replay_tx_clone = replay_tx.clone();
        learn_panel.set_replay_callback(std::rc::Rc::new(move |endpoint_id: i64| {
            tracing::info!("replay request for endpoint {}", endpoint_id);
            let _ = replay_tx_clone.send(endpoint_id);
        }));

        // ── Chrome-style tab/nav CSS ─────────────────────────────────────
        let chrome_css = gtk4::CssProvider::new();
        chrome_css.load_from_string(
            // Tab strip: #323437  Active tab / nav bar: #404246  (same → seamless join)
            ".browser-titlebar { \
                background: #323437; \
                border-bottom: none; \
                min-height: 34px; \
                color: #ffffff; \
            } \
            .browser-titlebar:backdrop { background-color: #323437; } \
            .titlebar, .titlebar:backdrop { border-bottom: none; box-shadow: none; } \
            windowcontrols { margin: 0 6px; } \
            .browser-titlebar button { color: #ffffff; } \
            .new-tab-btn { padding: 0 6px; } \
            tabbar, tabbar:backdrop { background-color: #323437; } \
            tabbar > revealer > box, \
            tabbar > revealer > box:backdrop { background-color: #323437; } \
            tabbar .start-action, \
            tabbar .start-action:backdrop { background-color: #323437; } \
            tabbar .end-action, \
            tabbar .end-action:backdrop { background-color: #323437; } \
            tabbar scrolledwindow, \
            tabbar scrolledwindow:backdrop { background-color: #323437; } \
            tabbar scrolledwindow undershoot { background: none; } \
            tabbox, tabbox:backdrop { background-color: #323437; } \
            tabboxchild { background-color: transparent; } \
            tab { \
                background: transparent; \
                border-radius: 8px 8px 0 0; \
                min-height: 26px; \
                min-width: 80px; \
                margin-top: 4px; \
                padding: 0 4px; \
                color: rgba(255,255,255,0.6); \
                transition: background 120ms ease, color 120ms ease; \
            } \
            tab:selected, tab:checked { \
                background-color: #56585f; \
                color: #ffffff; \
            } \
            tab:selected indicator, tab:checked indicator { \
                background-color: #8ab4f8; \
                min-height: 3px; \
                transform: none; \
            } \
            tab:hover:not(:selected):not(:checked) { \
                background-color: rgba(255,255,255,0.12); \
                color: rgba(255,255,255,0.85); \
            } \
            tab button.close { \
                min-width: 18px; min-height: 18px; \
                padding: 0; border-radius: 50%; \
                color: rgba(255,255,255,0.7); \
            } \
            tab button.close:hover { color: #ffffff; } \
            .browser-nav-bar, .browser-nav-bar:backdrop { \
                background: #56585f; \
                border-bottom: 1px solid rgba(0,0,0,0.45); \
                padding: 3px 6px; \
            } \
            .browser-nav-bar entry { \
                background: rgba(255,255,255,0.12); \
                border: none; \
                border-radius: 20px; \
                color: #ffffff; \
                caret-color: #ffffff; \
                padding: 2px 10px; \
            } \
            .browser-nav-bar entry:focus { \
                background: rgba(255,255,255,0.18); \
            } \
            .browser-nav-bar entry placeholder { \
                color: rgba(255,255,255,0.45); \
            } \
            .browser-nav-bar button.flat { color: #ffffff; } \
            .browser-nav-bar button.flat:hover { \
                background: rgba(255,255,255,0.12); \
            } \
            .browser-nav-bar button.flat:disabled { \
                color: rgba(255,255,255,0.3); \
            }",
        );
        gtk4::style_context_add_provider_for_display(
            &gtk4::gdk::Display::default().expect("no display"),
            &chrome_css,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );

        // ── Custom title bar — full layout control, tabs flush-left ─────
        // gtk4::Box gives us complete control; adw::HeaderBar forces centering.
        // WindowHandle makes the tab-strip area drag-to-move the window.
        // WindowControls provides the native min/max/close buttons.
        tab_bar.set_expand_tabs(false);

        // Row inside the drag handle: [tabbar][+]  then empty draggable space
        let tab_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        tab_row.append(&tab_bar);
        tab_row.append(&new_tab_btn);

        let drag_handle = gtk4::WindowHandle::new();
        drag_handle.set_hexpand(true);
        drag_handle.set_child(Some(&tab_row));

        learn_toggle.set_valign(gtk4::Align::Center);
        learn_toggle.set_margin_start(4);
        learn_toggle.set_margin_end(4);

        let win_controls = gtk4::WindowControls::new(gtk4::PackType::End);
        win_controls.set_valign(gtk4::Align::Center);

        let titlebar = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        titlebar.add_css_class("browser-titlebar");
        titlebar.append(&drag_handle);
        titlebar.append(&learn_toggle);
        titlebar.append(&win_controls);

        window.set_titlebar(Some(&titlebar));
        // "flat" prevents adwaita's `.titlebar:not(.flat)` rule from firing,
        // which is what draws the 1px separator shadow between titlebar and content.
        titlebar.add_css_class("flat");

        // ── Assemble layout ──────────────────────────────────────────────
        // adw::ToolbarView guarantees the content fills all remaining space
        // between the top bar and the (optional) bottom bar.
        let toolbar_view = libadwaita::ToolbarView::new();
        toolbar_view.set_top_bar_style(libadwaita::ToolbarStyle::Flat);
        toolbar_view.set_bottom_bar_style(libadwaita::ToolbarStyle::Flat);
        toolbar_view.add_top_bar(&nav_box);
        toolbar_view.set_content(Some(&tab_view));
        toolbar_view.add_bottom_bar(&learn_panel.revealer);
        window.set_child(Some(&toolbar_view));

        // ── State ────────────────────────────────────────────────────────
        let state = Rc::new(RefCell::new(WindowState {
            tabs: Vec::new(),
            make_view,
            capture_tx,
        }));

        let bw = Rc::new(BrowserWindow {
            window,
            tab_view,
            url_entry,
            back_btn,
            fwd_btn,
            reload_btn,
            learn_toggle,
            learn_panel,
            state,
            session_snapshot:  Rc::new(RefCell::new(Vec::new())),
            geometry_snapshot: Rc::new(RefCell::new(None)),
        });

        bw.wire_signals(Rc::downgrade(&bw), new_tab_btn);
        bw.start_ui_drain(ui_rx);
        if let Some(rx) = new_tab_rx {
            Self::start_new_tab_drain(Rc::downgrade(&bw), rx);
        }
        Self::start_replay_drain(replay_rx);

        let urls = if initial_urls.is_empty() {
            vec!["https://start.duckduckgo.com".to_owned()]
        } else {
            initial_urls
        };
        for url in &urls {
            bw.open_tab(url);
        }

        if let Some((w, h)) = initial_geometry {
            bw.window.set_default_size(w, h);
        }

        bw.window.present();
        bw
    }

    /// Returns the URLs of all open tabs, in order. Used to persist the session.
    pub fn session_urls(&self) -> Vec<String> {
        self.session_snapshot.borrow().clone()
    }

    /// Returns the window size captured at close time.
    pub fn session_geometry(&self) -> Option<(i32, i32)> {
        *self.geometry_snapshot.borrow()
    }

    // ── Tab operations ────────────────────────────────────────────────────

    /// Create a new tab and navigate to `url` (empty string = blank page).
    /// Supports `app://<command>` URLs for native app embedding.
    pub fn open_tab(&self, url: &str) {
        let (handle, capture_tx) = if url.starts_with("app://") {
            // Native app embedding
            match NativeAppHandle::new(&url[6..]) {
                Ok(handle) => {
                    let capture_tx = self.state.borrow().capture_tx.clone();
                    (Box::new(handle) as Box<dyn WebViewHandle>, capture_tx)
                }
                Err(e) => {
                    tracing::error!("Failed to spawn native app '{}': {}", url, e);
                    // Fall back to error page via webview
                    let state = self.state.borrow();
                    let handle = (state.make_view)();
                    (handle, state.capture_tx.clone())
                }
            }
        } else {
            let state = self.state.borrow();
            let handle = (state.make_view)();
            (handle, state.capture_tx.clone())
        };

        tracing::info!("open_tab: {}", if url.is_empty() { "<blank>" } else { url });

        // Capture signals
        handle.connect_capture(capture_tx);

        // Insert into TabView
        let widget = handle.gtk_widget();
        let page = self.tab_view.append(&widget);
        page.set_title("New Tab");
        page.set_loading(true);

        // Wrap handle in Rc for shared closure access
        let tab = Tab::new(handle, page.clone());
        let handle_rc = Rc::clone(&tab.handle);
        self.state.borrow_mut().tabs.push(tab);

        // Per-tab signal connections
        let url_entry  = self.url_entry.clone();
        let back_btn   = self.back_btn.clone();
        let fwd_btn    = self.fwd_btn.clone();
        let reload_btn = self.reload_btn.clone();
        let tab_view   = self.tab_view.clone();
        let page_ref   = page.clone();

        handle_rc.connect_url_changed(Box::new({
            let url_entry = url_entry.clone();
            let back_btn  = back_btn.clone();
            let fwd_btn   = fwd_btn.clone();
            let tab_view  = tab_view.clone();
            let page_ref  = page_ref.clone();
            let h         = Rc::clone(&handle_rc);
            move |url| {
                tracing::info!("navigate → {}", url.as_deref().unwrap_or("<none>"));
                if tab_view.selected_page().as_ref() == Some(&page_ref) {
                    // Don't overwrite the URL bar while the user is editing it
                    // (page redirects and SPA navigation fire this during typing).
                    if !url_entry.has_focus() {
                        url_entry.set_text(url.as_deref().unwrap_or(""));
                    }
                    back_btn.set_sensitive(h.can_go_back());
                    fwd_btn.set_sensitive(h.can_go_forward());
                }
            }
        }));

        handle_rc.connect_title_changed(Box::new({
            let page_ref = page_ref.clone();
            move |title| {
                page_ref.set_title(title.as_deref().unwrap_or("New Tab"));
            }
        }));

        handle_rc.connect_load_changed(Box::new({
            let tab_view  = tab_view.clone();
            let page_ref  = page_ref.clone();
            let reload_btn = reload_btn.clone();
            let back_btn  = back_btn.clone();
            let fwd_btn   = fwd_btn.clone();
            let h         = Rc::clone(&handle_rc);
            move |is_loading| {
                tracing::info!("load {}", if is_loading { "started" } else { "finished" });
                page_ref.set_loading(is_loading);
                if tab_view.selected_page().as_ref() == Some(&page_ref) {
                    reload_btn.set_icon_name(if is_loading {
                        "process-stop-symbolic"
                    } else {
                        "view-refresh-symbolic"
                    });
                    back_btn.set_sensitive(h.can_go_back());
                    fwd_btn.set_sensitive(h.can_go_forward());
                }
            }
        }));

        // Switch to new tab
        self.tab_view.set_selected_page(&page);

        // Navigate
        if !url.is_empty() {
            if let Some(tab) = self.state.borrow().tab_for_page(&page) {
                tab.navigate(url);
            }
        }
    }

    fn remove_tab_for_page(&self, page: &libadwaita::TabPage) {
        tracing::info!("tab closed");
        self.state.borrow_mut().tabs.retain(|t| &t.page != page);
    }

    // ── Signal wiring ─────────────────────────────────────────────────────

    fn wire_signals(&self, bw_weak: Weak<BrowserWindow>, new_tab_btn: gtk4::Button) {
        // ── Active tab changed → sync chrome ─────────────────────────────
        {
            let state      = Rc::clone(&self.state);
            let url_entry  = self.url_entry.clone();
            let back_btn   = self.back_btn.clone();
            let fwd_btn    = self.fwd_btn.clone();
            let reload_btn = self.reload_btn.clone();

            self.tab_view.connect_notify_local(Some("selected-page"), move |tv, _| {
                let Some(page) = tv.selected_page() else { return };
                let state = state.borrow();
                let Some(tab) = state.tab_for_page(&page) else { return };

                url_entry.set_text(tab.handle.url().as_deref().unwrap_or(""));
                back_btn.set_sensitive(tab.handle.can_go_back());
                fwd_btn.set_sensitive(tab.handle.can_go_forward());
                reload_btn.set_icon_name(if tab.handle.is_loading() {
                    "process-stop-symbolic"
                } else {
                    "view-refresh-symbolic"
                });
            });
        }

        // ── Tab close button ──────────────────────────────────────────────
        {
            let bw_weak = bw_weak.clone();
            self.tab_view.connect_close_page(move |tv, page| {
                if let Some(bw) = bw_weak.upgrade() {
                    bw.remove_tab_for_page(page);
                    // Close the window when the last tab is removed.
                    // The app stays alive via app.hold() in main.rs.
                    if bw.state.borrow().tabs.is_empty() {
                        bw.window.close();
                    }
                }
                tv.close_page_finish(page, true);
                glib::Propagation::Stop
            });
        }

        // ── "+" new tab button ───────────────────────────────────────────
        {
            let bw_weak = bw_weak.clone();
            new_tab_btn.connect_clicked(move |_| {
                if let Some(bw) = bw_weak.upgrade() {
                    bw.open_tab("");
                }
            });
        }

        // ── URL entry: Enter to navigate ──────────────────────────────────
        {
            let state    = Rc::clone(&self.state);
            let tab_view = self.tab_view.clone();
            let bw_weak  = bw_weak.clone();
            self.url_entry.connect_activate(move |entry| {
                let url = normalise(entry.text().as_str());
                if url.is_empty() { return; }

                // Handle app:// URLs by opening a new native app tab
                if url.starts_with("app://") {
                    if let Some(bw) = bw_weak.upgrade() {
                        bw.open_tab(&url);
                    }
                    return;
                }

                let state = state.borrow();
                if let Some(page) = tab_view.selected_page() {
                    if let Some(tab) = state.tab_for_page(&page) {
                        tab.navigate(&url);
                    }
                }
            });
        }

        // ── URL entry: select-all on focus ────────────────────────────────
        self.url_entry.connect_has_focus_notify(|entry| {
            if entry.has_focus() {
                entry.select_region(0, -1);
            }
        });

        // ── Back ──────────────────────────────────────────────────────────
        {
            let state    = Rc::clone(&self.state);
            let tab_view = self.tab_view.clone();
            self.back_btn.connect_clicked(move |_| {
                let state = state.borrow();
                if let Some(page) = tab_view.selected_page() {
                    if let Some(tab) = state.tab_for_page(&page) { tab.handle.go_back(); }
                }
            });
        }

        // ── Forward ───────────────────────────────────────────────────────
        {
            let state    = Rc::clone(&self.state);
            let tab_view = self.tab_view.clone();
            self.fwd_btn.connect_clicked(move |_| {
                let state = state.borrow();
                if let Some(page) = tab_view.selected_page() {
                    if let Some(tab) = state.tab_for_page(&page) { tab.handle.go_forward(); }
                }
            });
        }

        // ── Reload / stop ─────────────────────────────────────────────────
        {
            let state    = Rc::clone(&self.state);
            let tab_view = self.tab_view.clone();
            self.reload_btn.connect_clicked(move |btn| {
                let state = state.borrow();
                if let Some(page) = tab_view.selected_page() {
                    if let Some(tab) = state.tab_for_page(&page) {
                        if btn.icon_name().as_deref() == Some("process-stop-symbolic") {
                            tab.handle.stop_loading();
                        } else {
                            tab.handle.reload();
                        }
                    }
                }
            });
        }

        // ── Learn panel toggle ────────────────────────────────────────────
        {
            let revealer = self.learn_panel.revealer.clone();
            self.learn_toggle.connect_toggled(move |btn| {
                revealer.set_reveal_child(btn.is_active());
            });
        }

        // ── Session snapshot on close ─────────────────────────────────────
        // Capture tab URLs and window size just before the window closes so
        // run_ui() can persist them after app.run() returns.
        {
            let state    = Rc::clone(&self.state);
            let snapshot = Rc::clone(&self.session_snapshot);
            let geo      = Rc::clone(&self.geometry_snapshot);
            self.window.connect_close_request(move |window| {
                let urls: Vec<String> = state.borrow().tabs
                    .iter()
                    .filter_map(|t| t.handle.url())
                    .filter(|u| !u.is_empty() && u != "about:blank" && !u.starts_with("app://"))
                    .collect();
                *snapshot.borrow_mut() = urls;
                *geo.borrow_mut() = Some((window.width(), window.height()));
                glib::Propagation::Proceed
            });
        }

        // ── Keyboard shortcuts ────────────────────────────────────────────
        // Use Capture phase so shortcuts fire even when the WebView has
        // keyboard focus.  Only browser-level keys (Ctrl/Alt combos that
        // web pages don't rely on) are intercepted.
        {
            let key_ctrl = gtk4::EventControllerKey::new();
            key_ctrl.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let bw_weak = bw_weak.clone();
            key_ctrl.connect_key_pressed(move |_, key, _code, mods| {
                use gtk4::gdk::{Key, ModifierType};
                let ctrl  = mods.contains(ModifierType::CONTROL_MASK);
                let alt   = mods.contains(ModifierType::ALT_MASK);
                let shift = mods.contains(ModifierType::SHIFT_MASK);
                let Some(bw) = bw_weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };

                match (ctrl, alt, shift, key) {
                    // New tab
                    (true, false, false, Key::t) => {
                        bw.open_tab("");
                        glib::Propagation::Stop
                    }
                    // Close current tab
                    (true, false, false, Key::w) => {
                        if let Some(page) = bw.tab_view.selected_page() {
                            bw.tab_view.close_page(&page);
                        }
                        glib::Propagation::Stop
                    }
                    // Focus URL bar
                    (true, false, false, Key::l) => {
                        bw.url_entry.grab_focus();
                        glib::Propagation::Stop
                    }
                    // Reload (Ctrl+R or F5)
                    (true, false, false, Key::r) | (false, false, false, Key::F5) => {
                        let state = bw.state.borrow();
                        if let Some(page) = bw.tab_view.selected_page() {
                            if let Some(tab) = state.tab_for_page(&page) {
                                tab.handle.reload();
                            }
                        }
                        glib::Propagation::Stop
                    }
                    // Go back (Alt+Left)
                    (false, true, false, Key::Left) => {
                        let state = bw.state.borrow();
                        if let Some(page) = bw.tab_view.selected_page() {
                            if let Some(tab) = state.tab_for_page(&page) {
                                tab.handle.go_back();
                            }
                        }
                        glib::Propagation::Stop
                    }
                    // Go forward (Alt+Right)
                    (false, true, false, Key::Right) => {
                        let state = bw.state.borrow();
                        if let Some(page) = bw.tab_view.selected_page() {
                            if let Some(tab) = state.tab_for_page(&page) {
                                tab.handle.go_forward();
                            }
                        }
                        glib::Propagation::Stop
                    }
                    // Next tab (Ctrl+Tab)
                    (true, false, false, Key::Tab) => {
                        let n = bw.tab_view.n_pages();
                        if n > 1 {
                            let cur = bw.tab_view.selected_page()
                                .map(|p| bw.tab_view.page_position(&p))
                                .unwrap_or(0);
                            let page = bw.tab_view.nth_page((cur + 1) % n);
                            bw.tab_view.set_selected_page(&page);
                        }
                        glib::Propagation::Stop
                    }
                    // Previous tab (Ctrl+Shift+Tab)
                    (true, false, true, Key::Tab)
                    | (true, false, true, Key::ISO_Left_Tab) => {
                        let n = bw.tab_view.n_pages();
                        if n > 1 {
                            let cur = bw.tab_view.selected_page()
                                .map(|p| bw.tab_view.page_position(&p))
                                .unwrap_or(0);
                            let page = bw.tab_view.nth_page(((cur - 1) + n) % n);
                            bw.tab_view.set_selected_page(&page);
                        }
                        glib::Propagation::Stop
                    }
                    // Jump to tab 1–9 (Ctrl+1 through Ctrl+9)
                    (true, false, false, k) => {
                        if let Some(d) = k.to_unicode().and_then(|c| c.to_digit(10)) {
                            if d >= 1 {
                                let idx = (d - 1) as i32;
                                if idx < bw.tab_view.n_pages() {
                                    let page = bw.tab_view.nth_page(idx);
                                    bw.tab_view.set_selected_page(&page);
                                }
                            }
                            glib::Propagation::Stop
                        } else {
                            glib::Propagation::Proceed
                        }
                    }
                    _ => glib::Propagation::Proceed,
                }
            });
            self.window.add_controller(key_ctrl);
        }

        // ── Overflow menu actions ─────────────────────────────────────────
        {
            // new-tab
            let new_tab_action = gio::SimpleAction::new("new-tab", None);
            let bw_weak2 = bw_weak.clone();
            new_tab_action.connect_activate(move |_, _| {
                if let Some(bw) = bw_weak2.upgrade() {
                    bw.open_tab("");
                }
            });
            self.window.add_action(&new_tab_action);

            // new-window — open a new browser window
            let new_window_action = gio::SimpleAction::new("new-window", None);
            let app = self.window.application();
            new_window_action.connect_activate(move |_, _| {
                if let Some(app) = &app {
                    app.activate();
                }
            });
            self.window.add_action(&new_window_action);

            // history — placeholder (disabled until implemented)
            let history_action = gio::SimpleAction::new("history", None);
            history_action.set_enabled(false);
            self.window.add_action(&history_action);

            // developer-options — open WebKit inspector for active tab
            let dev_action = gio::SimpleAction::new("developer-options", None);
            let state    = Rc::clone(&self.state);
            let tab_view = self.tab_view.clone();
            dev_action.connect_activate(move |_, _| {
                tracing::info!("developer-options: opening inspector");
                let state = state.borrow();
                if let Some(page) = tab_view.selected_page() {
                    if let Some(tab) = state.tab_for_page(&page) {
                        tab.handle.show_inspector();
                    } else {
                        tracing::warn!("developer-options: no tab found for selected page");
                    }
                } else {
                    tracing::warn!("developer-options: no selected page");
                }
            });
            self.window.add_action(&dev_action);
        }
    }

    // ── UI update drain ───────────────────────────────────────────────────

    /// Poll `ui_rx` on a 200 ms timer and forward endpoint data to the learn panel.
    fn start_ui_drain(&self, ui_rx: mpsc::Receiver<UiUpdate>) {
        let learn_panel = self.learn_panel.clone();
        let state       = Rc::clone(&self.state);
        let tab_view    = self.tab_view.clone();

        // Receiver is not Clone; wrap in a cell owned by the timer closure.
        let rx_cell = RefCell::new(ui_rx);
        // Holds the latest unconsumed update — populated whether the panel is
        // open or not so the data is ready when the user opens the panel.
        let pending: Rc<RefCell<Option<UiUpdate>>> = Rc::new(RefCell::new(None));

        glib::timeout_add_local(Duration::from_millis(200), move || {
            // Drain the channel, keeping only the last update.
            let mut drained = 0usize;
            while let Ok(update) = rx_cell.borrow_mut().try_recv() {
                *pending.borrow_mut() = Some(update);
                drained += 1;
            }
            if drained > 1 {
                tracing::debug!("ui drain: dropped {}/{} stale updates", drained - 1, drained);
            }

            // Only rebuild the widget tree when the panel is visible and we
            // have fresh data.
            if !learn_panel.revealer.reveals_child() {
                return glib::ControlFlow::Continue;
            }

            let Some(update) = pending.borrow_mut().take() else {
                return glib::ControlFlow::Continue;
            };

            // WebSocket updates have window_id=1
            if update.window_id == 1 {
                let t0 = std::time::Instant::now();
                learn_panel.update_ws_from_json(&update.json);
                let elapsed = t0.elapsed();
                if elapsed.as_millis() > 16 {
                    tracing::warn!("ui drain ws update took {elapsed:?} — main thread stall");
                } else {
                    tracing::debug!("ui drain ws update in {elapsed:?}");
                }
                return glib::ControlFlow::Continue;
            }

            let domain = {
                let state = state.borrow();
                tab_view
                    .selected_page()
                    .and_then(|p| state.tab_for_page(&p))
                    .and_then(|t| t.handle.url())
                    .and_then(|u| url::Url::parse(&u).ok())
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .unwrap_or_default()
            };

            let t0 = std::time::Instant::now();
            learn_panel.update_from_json(&update.json, &domain);
            let elapsed = t0.elapsed();
            if elapsed.as_millis() > 16 {
                tracing::warn!("ui drain update_from_json took {elapsed:?} — main thread stall");
            } else {
                tracing::debug!("ui drain update_from_json in {elapsed:?}");
            }
            glib::ControlFlow::Continue
        });
    }

    // ── New tab request drain ────────────────────────────────────────────────

    /// Poll for new tab requests from web content (middle-click, target="_blank").
    fn start_new_tab_drain(bw_weak: Weak<Self>, rx: mpsc::Receiver<NewTabRequest>) {
        // Wrap receiver in a cell owned by the timer closure.
        let rx_cell = RefCell::new(rx);

        glib::timeout_add_local(Duration::from_millis(100), move || {
            // Drain all pending new tab requests.
            while let Ok(req) = rx_cell.borrow_mut().try_recv() {
                tracing::info!("new tab request from web content: {}", req.url);
                if let Some(bw) = bw_weak.upgrade() {
                    bw.open_tab(&req.url);
                }
            }
            glib::ControlFlow::Continue
        });
    }

    // ── Replay request drain ───────────────────────────────────────────────

    /// Poll for replay requests from the learn panel.
    fn start_replay_drain(rx: mpsc::Receiver<i64>) {
        let rx_cell = RefCell::new(rx);

        glib::timeout_add_local(Duration::from_millis(100), move || {
            while let Ok(endpoint_id) = rx_cell.borrow_mut().try_recv() {
                tracing::info!("replay request for endpoint {} — Phase 1 placeholder (no-op)", endpoint_id);
                // Phase 2: Actually fire the replay request using reqwest
                // This requires getting cookies from WebKit, building the request, etc.
            }
            glib::ControlFlow::Continue
        });
    }
}
