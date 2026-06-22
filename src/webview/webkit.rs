//! WebKitGTK 6.0 backend — Linux implementation of `WebViewHandle`.
//!
//! Network capture strategy (unchanged from the previous XEmbed architecture):
//! - `resource-load-started` fires for ALL HTTP below JS layer (fetch, XHR,
//!   service workers, preload, beacon). TLS is terminated by WebKit; we see
//!   plaintext. No proxy needed, no certificates to manage.
//! - WebSocket frames captured via the JS patch in `browser/injection.rs`
//!   posting through `window.webkit.messageHandlers.ipc`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{mpsc, atomic::{AtomicUsize, Ordering}};
use std::sync::Arc;

use glib::prelude::*;
use gtk4::prelude::*;
use webkit6::prelude::*;
use webkit6::{
    HardwareAccelerationPolicy, LoadEvent, UserContentInjectedFrames,
    UserScript, UserScriptInjectionTime, WebContext as WkContext,
    WebView, ContextMenuItem, ContextMenuAction,
};

use crate::browser::injection::{DARK_MODE_PATCH, WS_PATCH};
use crate::learn::events::{CapturedEvent, RawHttpRequest, parse_ws_ipc};

use super::{WebContext, WebViewHandle, NewTabRequest};

// ── Context ────────────────────────────────────────────────────────────────

/// Shared WebKitGTK context — one cookie jar and cache for the whole browser.
pub struct WebKitContext {
    inner: WkContext,
    /// Channel for new tab requests from web content (middle-click, target="_blank").
    new_tab_tx: mpsc::Sender<NewTabRequest>,
    new_tab_rx: RefCell<Option<mpsc::Receiver<NewTabRequest>>>,
}

impl WebContext for WebKitContext {
    fn new() -> anyhow::Result<Self> {
        // Disable the bubblewrap (bwrap) sandbox.
        //
        // The sandbox requires `newuidmap`/`newgidmap` setuid binaries provided
        // by the `uidmap` system package.  Without them, bwrap fails to create a
        // user namespace and the web process crashes immediately.
        //
        // System fix (preferred):
        //   sudo apt install uidmap
        // That installs the setuid binaries and the sandbox works properly.
        //
        // Fallback: the env var below disables the sandbox entirely.  It must
        // be set before WebContext is created so the web process inherits it.
        if std::env::var("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS").is_err() {
            // Only set if the caller hasn't already overridden it.
            std::env::set_var("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS", "1");
        }

        let inner = WkContext::default()
            .ok_or_else(|| anyhow::anyhow!("failed to create WebKitGTK WebContext"))?;

        // Full browser cache model: enables both the in-memory and on-disk
        // resource caches (the default DocumentViewer model disables both).
        inner.set_cache_model(webkit6::CacheModel::WebBrowser);

        // Favicon database — persists site icons so tabs show them immediately
        // on revisit without a network round-trip.  The WebsiteDataManager
        // lives on the default NetworkSession used by WebContext::default().
        if let Some(ns) = webkit6::NetworkSession::default() {
            if let Some(wdm) = ns.website_data_manager() {
                wdm.set_favicons_enabled(true);
            }
        }

        let (new_tab_tx, new_tab_rx) = mpsc::channel();

        Ok(Self {
            inner,
            new_tab_tx,
            new_tab_rx: RefCell::new(Some(new_tab_rx)),
        })
    }

    fn new_view(&self) -> Box<dyn WebViewHandle> {
        Box::new(WebKitHandle::new(&self.inner, self.new_tab_tx.clone()))
    }

    fn new_tab_receiver(&self) -> Option<mpsc::Receiver<NewTabRequest>> {
        self.new_tab_rx.borrow_mut().take()
    }
}

// ── Handle ─────────────────────────────────────────────────────────────────

/// A single WebKitGTK view. Wraps `webkit6::WebView`.
///
/// The public GTK widget is a `gtk4::Paned` (vertical split):
///   top  — the page WebView (always visible)
///   bottom — the inspector WebView (shown on demand, resizable)
pub struct WebKitHandle {
    webview: WebView,
    /// Container returned from `gtk_widget()`. Inspector is added/removed
    /// as the bottom child dynamically.
    paned: gtk4::Paned,
}

impl WebKitHandle {
    fn new(context: &WkContext, new_tab_tx: mpsc::Sender<NewTabRequest>) -> Self {
        let webview = WebView::builder().web_context(context).build();

        if let Some(settings) = WebViewExt::settings(&webview) {
            // GPU compositing via DMABuf (Wayland) or DRI3 (X11).
            // If WebKit crashes at startup, set WEBKIT_DISABLE_DMABUF_RENDERER=1.
            settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Always);
            // Kinetic/momentum scrolling within the page.
            settings.set_enable_smooth_scrolling(true);
            // Back/forward page cache — keeps rendered pages in memory so
            // navigation is near-instant instead of a full reload.
            settings.set_enable_page_cache(true);
            // WebGL — required by many modern sites; also lets WebKit use the
            // GPU for canvas operations.
            settings.set_enable_webgl(true);
            // Site-specific quirks work around known rendering bugs in popular
            // sites (same idea as Chrome's site-compatibility layer).
            settings.set_enable_site_specific_quirks(true);
            // Don't mirror console.log to stdout — avoids overhead on
            // console-heavy pages and keeps our terminal output clean.
            settings.set_enable_write_console_messages_to_stdout(false);
            // Enable the built-in WebKit inspector (DevTools).
            settings.set_enable_developer_extras(true);
            // WebRTC / getUserMedia — camera, microphone, screen-share APIs.
            settings.set_enable_media_stream(true);
            // EME — DRM content (Netflix, Spotify, Disney+). Requires a
            // system CDM (e.g. WidevineCDM) to actually decrypt; enabling
            // here activates the JS API so sites know DRM is available.
            settings.set_enable_encrypted_media(true);
            // Media Capabilities API — lets streaming sites query which
            // codecs can be decoded efficiently, improving adaptive bitrate
            // selection (e.g. preferring hardware-decoded AV1 over VP9).
            settings.set_enable_media_capabilities(true);
        }

        webview.set_hexpand(true);
        webview.set_vexpand(true);

        // ── Inspector sidebar ─────────────────────────────────────────────
        // A vertical Paned lets the user drag the divider between the page
        // and the inspector. The inspector child is added/removed when the
        // developer tools are opened/closed.
        let paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
        paned.set_hexpand(true);
        paned.set_vexpand(true);
        paned.set_start_child(Some(&webview));
        paned.set_resize_start_child(true);
        paned.set_shrink_start_child(false);
        paned.set_resize_end_child(true);
        paned.set_shrink_end_child(true);

        // Track inspector state to prevent double-removal and race conditions
        let inspector_attached = std::rc::Rc::new(std::cell::RefCell::new(false));

        match webview.inspector() {
            None => tracing::warn!("webview.inspector() is None — developer_extras disabled?"),
            Some(inspector) => {
                // Signal semantics (from GIR / WebKit GTK docs):
                //
                //   attach     (when=last): fires on first open via attach().
                //              Default handler auto-embeds into the inspected
                //              view. Return true to suppress default and embed
                //              ourselves into the right pane.
                //
                //   open-window (when=last): fires ONLY after detach(), to show
                //               the inspector in a popup. Return true to suppress
                //               the popup (we re-attach instead).
                //
                //   closed:    fires when the inspector is closed; remove the
                //              end child from the paned.
                //
                // open-window does NOT fire on first open — that is why the
                // previous approach (hooking open-window + calling show()) saw
                // no signal and ended up fighting the default popup window.
                {
                    let paned = paned.clone();
                    let attached = inspector_attached.clone();
                    inspector.connect_attach(move |insp| {
                        tracing::info!(
                            "inspector attach signal  web_view={} is_attached={}",
                            insp.web_view().is_some(),
                            insp.is_attached(),
                        );
                        if *attached.borrow() {
                            tracing::info!("inspector attach: already embedded, suppressing");
                            return true;
                        }
                        match insp.web_view() {
                            Some(iview) => {
                                let w = paned.width();
                                let pos = if w > 100 { w * 7 / 10 } else { 800 };
                                tracing::info!("inspector attach: embedding in right pane pos={pos}");
                                paned.set_position(pos);
                                paned.set_end_child(Some(&iview));
                                *attached.borrow_mut() = true;
                                true // suppress default auto-attach behaviour
                            }
                            None => {
                                tracing::warn!("inspector attach: web_view() is None — cannot embed");
                                false // let default handler run
                            }
                        }
                    });
                }
                // open-window fires when the inspector exits attached mode (after
                // detach()) and wants to show in a window. Return true to keep it
                // in our paned by re-attaching instead of spawning a popup.
                {
                    let paned = paned.clone();
                    let attached = inspector_attached.clone();
                    inspector.connect_open_window(move |insp| {
                        tracing::info!(
                            "inspector open_window signal  web_view={} is_attached={}",
                            insp.web_view().is_some(),
                            insp.is_attached(),
                        );
                        // Re-embed if somehow removed.
                        if paned.end_child().is_none() {
                            if let Some(iview) = insp.web_view() {
                                let w = paned.width();
                                let pos = if w > 100 { w * 7 / 10 } else { 800 };
                                paned.set_position(pos);
                                paned.set_end_child(Some(&iview));
                                *attached.borrow_mut() = true;
                            }
                        }
                        true // always suppress popup window
                    });
                }
                // Closed: remove the inspector child from the pane.
                // Use idle_add to defer the removal to the next main loop iteration,
                // preventing race conditions with signal handlers that may still
                // reference the inspector widget.
                {
                    let paned = paned.clone();
                    let attached = inspector_attached.clone();
                    inspector.connect_closed(move |_| {
                        tracing::info!("inspector closed");
                        if *attached.borrow() {
                            *attached.borrow_mut() = false;
                            // Defer removal to prevent segfault during signal handling
                            let paned = paned.clone();
                            glib::idle_add_local_once(move || {
                                paned.set_end_child(None::<&gtk4::Widget>);
                            });
                        }
                    });
                }
            }
        }

        // ── Middle-click / target="_blank" / window.open() ───────────────
        // The "create" signal fires when page content requests a new window.
        // We extract the URL and send it to BrowserWindow to create a new tab,
        // then return None to suppress WebKit's default popup window.
        {
            let tx = new_tab_tx.clone();
            webview.connect_create(move |_parent, nav_action| {
                // Extract the target URL from the navigation action.
                let url = nav_action.request()
                    .and_then(|req| req.uri())
                    .map(|s| s.to_string())
                    .unwrap_or_default();

                tracing::info!("create signal: new window requested for {}", url);

                // Send the URL to BrowserWindow to open in a new tab.
                if !url.is_empty() && url != "about:blank" {
                    let _ = tx.send(NewTabRequest { url });
                }

                // Return None to suppress WebKit's default popup window.
                // BrowserWindow will create a proper tab via the channel.
                None
            });
        }

        // ── Track hovered links for middle-click ────────────────────────────
        // Use mouse-target-changed signal to track what link the cursor is over.
        {
            let hovered_link = Rc::new(RefCell::new(None::<String>));
            let hovered_link_clone = hovered_link.clone();

            webview.connect_mouse_target_changed(move |_wv, hit_test, _modifiers| {
                if hit_test.context_is_link() {
                    if let Some(uri) = hit_test.link_uri() {
                        *hovered_link_clone.borrow_mut() = Some(uri.to_string());
                    } else {
                        *hovered_link_clone.borrow_mut() = None;
                    }
                } else {
                    *hovered_link_clone.borrow_mut() = None;
                }
            });

            // ── Middle-click on links to open in new tab ────────────────────
            let tx = new_tab_tx.clone();
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(0); // Listen for all buttons

            let hovered_link_for_click = hovered_link.clone();
            gesture.connect_pressed(move |gesture, _n_press, _x, _y| {
                // Check if this is a middle-click (button 2).
                if gesture.current_button() != 2 {
                    return;
                }

                // Get the hovered link URL.
                if let Some(url) = hovered_link_for_click.borrow().as_ref() {
                    if !url.is_empty() && url != "about:blank" {
                        tracing::info!("middle-click: opening link in new tab: {}", url);
                        let _ = tx.send(NewTabRequest { url: url.clone() });
                    }
                }
            });

            webview.add_controller(gesture);
        }

        // ── Context menu: "Open Link in New Tab" ────────────────────────────
        // Add a context menu item for links. When clicked, WebKit will emit
        // the "create" signal which we handle above.
        {
            webview.connect_context_menu(move |_webview, context_menu, hit_test_result| {
                // Only modify menu when we're on a link.
                if !hit_test_result.context_is_link() {
                    return false;
                }

                // Add "Open Link in New Tab" using a stock action.
                // WebKitGTK will handle this by triggering the "create" signal.
                let menu_item = ContextMenuItem::from_stock_action_with_label(
                    ContextMenuAction::OpenLinkInNewWindow,
                    "Open Link in New Tab",
                );
                context_menu.append(&menu_item);
                false
            });
        }

        Self { webview, paned }
    }
}

impl WebViewHandle for WebKitHandle {
    // ── Navigation ────────────────────────────────────────────────────────

    fn navigate(&self, url: &str) {
        self.webview.load_uri(url);
    }

    fn go_back(&self) {
        if self.webview.can_go_back() {
            self.webview.go_back();
        }
    }

    fn go_forward(&self) {
        if self.webview.can_go_forward() {
            self.webview.go_forward();
        }
    }

    fn reload(&self) {
        self.webview.reload();
    }

    fn stop_loading(&self) {
        self.webview.stop_loading();
    }

    // ── State queries ─────────────────────────────────────────────────────

    fn url(&self) -> Option<String> {
        self.webview.uri().map(|s| s.to_string())
    }

    fn title(&self) -> Option<String> {
        self.webview.title().map(|s| s.to_string())
    }

    fn can_go_back(&self) -> bool {
        self.webview.can_go_back()
    }

    fn can_go_forward(&self) -> bool {
        self.webview.can_go_forward()
    }

    fn is_loading(&self) -> bool {
        self.webview.is_loading()
    }

    // ── Scripting ─────────────────────────────────────────────────────────

    fn add_user_script(&self, source: &str) {
        if let Some(ucm) = self.webview.user_content_manager() {
            let script = UserScript::new(
                source,
                UserContentInjectedFrames::TopFrame,
                UserScriptInjectionTime::Start,
                &[],
                &[],
            );
            ucm.add_script(&script);
        }
    }

    fn evaluate_script(&self, script: &str) {
        // webkit6 API: evaluate_javascript(script, world_name, source_uri, cancellable, cb)
        self.webview.evaluate_javascript(
            script,
            None,
            None,
            None::<&gio::Cancellable>,
            |_result| {},
        );
    }

    // ── Capture ───────────────────────────────────────────────────────────

    fn connect_capture(&self, tx: mpsc::Sender<CapturedEvent>) {
        // ── HTTP via resource-load-started ────────────────────────────────
        //
        // Two-stage filter keeps GTK main-thread work minimal:
        //
        //   Stage 1 (request time):  URL-extension filter — skip obvious static
        //            assets without registering a connect_finished at all.
        //   Stage 2 (response time): Content-Type filter — skip anything that
        //            isn't a structured API response (JSON, msgpack, etc.).
        //
        // Request headers are extracted only AFTER the content-type passes
        // Stage 2, so pages with many non-API requests (CDN assets without
        // extensions) pay zero header-extraction cost.
        //
        // Never call res.data() — it blocks the GTK main thread until the
        // full response body is read synchronously.
        {
            let tx = tx.clone();
            // Shared counter used only for diagnostics.
            let pending_count = Arc::new(AtomicUsize::new(0));

            self.webview
                .connect_resource_load_started(move |_view, resource, request| {
                    let t0 = std::time::Instant::now();

                    let url = request
                        .uri()
                        .map(|u| u.to_string())
                        .unwrap_or_default();

                    // Stage 1: cheap URL-extension pre-filter.
                    if is_static_asset_url(&url) {
                        return;
                    }

                    let method = request
                        .http_method()
                        .map(|m| m.to_string())
                        .unwrap_or_else(|| "GET".into());

                    // Capture raw headers now — they're only available on
                    // the URIRequest object which belongs to this callback.
                    let raw_headers = request.http_headers();

                    let tx            = tx.clone();
                    let pending_count = Arc::clone(&pending_count);
                    let count         = pending_count.fetch_add(1, Ordering::Relaxed) + 1;

                    let t1 = t0.elapsed();
                    tracing::debug!("rls {method} {url}  setup={t1:?}  pending={count}");

                    resource.connect_finished(move |res| {
                        let t2 = std::time::Instant::now();
                        pending_count.fetch_sub(1, Ordering::Relaxed);

                        let response = match res.response() {
                            Some(r) => r,
                            None => return,
                        };

                        let status = response.status_code();
                        let res_headers =
                            extract_soup_headers(response.http_headers().as_ref());
                        let content_type = res_headers
                            .get("content-type")
                            .cloned()
                            .unwrap_or_default();

                        // Stage 2: content-type filter.
                        if !is_api_content_type(&content_type) {
                            tracing::trace!(
                                "skip {url} ({content_type}) in {:?}", t2.elapsed()
                            );
                            return;
                        }

                        // Extract request headers only for confirmed API calls.
                        let req_headers =
                            extract_soup_headers(raw_headers.as_ref());

                        let elapsed = t2.elapsed();
                        if elapsed.as_millis() > 5 {
                            tracing::warn!(
                                "slow connect_finished {elapsed:?}: {method} {url} \
                                 status={status} ct={content_type}"
                            );
                        } else {
                            tracing::debug!(
                                "capture {method} {url} status={status} \
                                 ct={content_type} in {elapsed:?}"
                            );
                        }

                        let req = RawHttpRequest {
                            url:         url.clone(),
                            method:      method.clone(),
                            req_headers,
                            status:      status as u32,
                            res_headers,
                            body:        String::new(),
                            content_type,
                        };
                        let _ = tx.send(CapturedEvent::Http(req));
                    });
                });
        }

        // ── WebSocket via JS patch + IPC message handler ──────────────────
        {
            let Some(ucm) = self.webview.user_content_manager() else {
                return;
            };

            self.add_user_script(DARK_MODE_PATCH);
            self.add_user_script(WS_PATCH);

            // webkit6: register_script_message_handler(name, world_name)
            ucm.register_script_message_handler("ipc", None);

            let tx_ws = tx.clone();
            // In webkit6 the signal passes a jsc::Value instead of JavascriptResult.
            ucm.connect_script_message_received(Some("ipc"), move |_ucm, value| {
                let t0 = std::time::Instant::now();
                // jsc::Value::to_string() converts the JSC value to a JS string
                // representation and returns it as a GString.
                let msg = value.to_string();
                let t1 = t0.elapsed();

                match parse_ws_ipc(&msg) {
                    Ok(event) => {
                        let _ = tx_ws.send(event);
                    }
                    Err(e) => tracing::debug!("ws ipc parse error: {e}"),
                }

                let total = t0.elapsed();
                if total.as_millis() > 5 {
                    tracing::warn!(
                        "slow ws-ipc total={total:?}  to_string={t1:?}  \
                         msg_len={}",
                        msg.len()
                    );
                } else {
                    tracing::debug!("ws-ipc in {total:?}  len={}", msg.len());
                }
            });
        }
    }

    // ── Change notifications ──────────────────────────────────────────────

    fn connect_url_changed(&self, f: Box<dyn Fn(Option<String>) + 'static>) {
        self.webview.connect_notify_local(Some("uri"), move |wv, _pspec| {
            let uri = wv.uri().map(|s| s.to_string());
            f(uri);
        });
    }

    fn connect_title_changed(&self, f: Box<dyn Fn(Option<String>) + 'static>) {
        self.webview.connect_notify_local(Some("title"), move |wv, _pspec| {
            let title = wv.title().map(|s| s.to_string());
            f(title);
        });
    }

    fn connect_load_changed(&self, f: Box<dyn Fn(bool) + 'static>) {
        self.webview.connect_load_changed(move |_wv, event| {
            // LoadEvent has no Failed variant; a failed load still emits Finished.
            let loading = !matches!(event, LoadEvent::Finished);
            f(loading);
        });
    }

    // ── Developer tools ───────────────────────────────────────────────────

    fn show_inspector(&self) {
        let Some(inspector) = self.webview.inspector() else {
            tracing::warn!("show_inspector: no inspector (developer_extras off?)");
            return;
        };

        let is_attached  = inspector.is_attached();
        let can_attach   = inspector.can_attach();
        let has_web_view = inspector.web_view().is_some();
        let has_pane     = self.paned.end_child().is_some();
        tracing::info!(
            "show_inspector: is_attached={is_attached} can_attach={can_attach} \
             web_view={has_web_view} pane_occupied={has_pane}"
        );

        if has_pane {
            // Inspector panel already visible — just bring it forward.
            tracing::info!("show_inspector: already embedded, calling show()");
            inspector.show();
            return;
        }

        // Strategy:
        //   1. Call show() to initialise the inspector WebView.
        //      This fires the `open-window` signal (when=last) BEFORE the
        //      default class handler can create a popup window.
        //   2. Our connect_open_window handler intercepts the signal,
        //      embeds the WebView into the right pane, and returns true
        //      to suppress the default popup creation.
        //   3. After show() returns, if both views share the same root
        //      GtkWindow, can_attach becomes true. We then call attach()
        //      which fires the `attach` signal so WebKit switches the
        //      inspector frontend to docked rendering mode.
        //
        // NOTE: attach() alone is a no-op when can_attach=false (before
        // the inspector WebView has ever been shown).
        tracing::info!("show_inspector: calling show()");
        inspector.show();

        // After show(), check if our open-window handler successfully
        // embedded the WebView (pane now has an end child).
        let pane_has_child = self.paned.end_child().is_some();
        let can_attach_now = inspector.can_attach();
        tracing::info!(
            "show_inspector: after show() — pane_has_child={pane_has_child} \
             can_attach={can_attach_now} is_attached={}", inspector.is_attached()
        );

        if pane_has_child && can_attach_now && !inspector.is_attached() {
            tracing::info!("show_inspector: calling attach() to switch to docked mode");
            inspector.attach();
        }
    }

    // ── GTK4 integration ──────────────────────────────────────────────────

    fn gtk_widget(&self) -> gtk4::Widget {
        // Return the paned container (page + optional inspector) rather than
        // the bare WebView so the inspector panel is part of the tab widget.
        self.paned.clone().upcast()
    }
}

// ── Helpers ────────────────────────────────────────────────────────────────

/// Returns true if the URL clearly points to a static asset by extension or
/// by well-known path shape.  Strips query strings first.
fn is_static_asset_url(url: &str) -> bool {
    // data: URIs are always inline assets — they can never be API endpoints.
    // Open WebUI embeds dozens of 1×1 pixel avatars as data: URLs; without
    // this check every one registers a connect_finished callback that fires
    // synchronously in a burst, stalling the GTK main thread during page load.
    if url.starts_with("data:") {
        return true;
    }
    let path = url.split('?').next().unwrap_or(url).to_lowercase();
    // URL-path segments that are unambiguously image endpoints even without
    // a file extension (e.g. /api/v1/users/<id>/profile/image).
    if path.ends_with("/image") || path.ends_with("/icon") || path.ends_with("/avatar") {
        return true;
    }
    let ext = path.rsplit('.').next().unwrap_or("");
    matches!(
        ext,
        "js" | "css" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif"
            | "svg" | "ico" | "woff" | "woff2" | "ttf" | "eot" | "otf"
            | "map" | "mp4" | "webm" | "ogg" | "mp3" | "wav" | "flac"
    )
}

/// Returns true if the Content-Type looks like an API response worth capturing.
/// Excludes documents, media, and streaming connections the pipeline can't use.
fn is_api_content_type(content_type: &str) -> bool {
    let ct = content_type.to_lowercase();
    !ct.is_empty()
        && !ct.contains("text/html")
        && !ct.contains("text/css")
        && !ct.contains("text/javascript")
        && !ct.contains("application/javascript")
        && !ct.contains("application/x-javascript")
        && !ct.contains("image/")
        && !ct.contains("font/")
        && !ct.contains("audio/")
        && !ct.contains("video/")
        && !ct.contains("application/wasm")
        && !ct.contains("application/octet-stream")
        // SSE streams are long-lived and never "finish" in a useful way;
        // capturing them would hold closures open indefinitely and produce
        // a single low-value event when the stream eventually closes.
        && !ct.contains("text/event-stream")
        // Multipart streams (e.g. MJPEG) are also continuous and not useful.
        && !ct.contains("multipart/")
}

fn extract_soup_headers(
    headers: Option<&soup::MessageHeaders>,
) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(hdrs) = headers else {
        return map;
    };
    hdrs.foreach(|name: &str, value: &str| {
        map.insert(name.to_lowercase(), value.to_string());
    });
    map
}