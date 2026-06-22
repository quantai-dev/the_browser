# The Browser — Implementation Plan

## Phase 1: Browser Shell + Learn Mode

### Goals

By the end of Phase 1 we have a working browser window that passively learns the API structure of any site you visit. No custom views, no plugin system, no sync — just capture, learn, and display.

**Done when:** browse any site for a few minutes, open the learn panel, see structured endpoints with inferred schemas. Fire one reconstructed call from Rust and get a valid response back.

---

## Core Philosophy

### We Are The Browser

All network traffic flows through our webkit2gtk process. We capture natively at the engine level — below JavaScript, below CSP, including service worker requests. webkit2gtk terminates TLS; we receive plaintext. No proxy, no JS shim for HTTP, no certificate management.

JS injection is retained for exactly one purpose: WebSocket frame capture, which webkit2gtk does not model as resource loads.

### Native Chrome, Native Content

The browser chrome (URL bar, tabs, learn panel) is rendered by egui via wgpu — the same stack used in the companion project ert-rust. The web content area is a real webkit2gtk WebView embedded into the winit window via the X11 XEmbed protocol. Two rendering systems, one window, clean boundary at the content rect.

### Central Process, Ephemeral Windows

A `BrowserCore` struct owns all shared state and outlives any individual window. Closing the last window does not exit the process. Windows are views into the core — they are created and destroyed freely while the core continues running.

---

## Stack

| Layer | Choice | Crates |
|-------|--------|--------|
| Window management | winit | `winit` |
| GPU rendering | wgpu | `wgpu` |
| UI framework | egui | `egui`, `egui-wgpu`, `egui-winit` |
| WebView engine | webkit2gtk (direct) | `webkit2gtk`, `glib`, `gtk` |
| X11 embedding | x11rb | `x11rb` |
| Async runtime | Tokio | `tokio` |
| Storage | SQLite | `sqlx` |
| JSON | serde_json | `serde`, `serde_json` |
| URL parsing | — | `url` |
| Pattern matching | — | `regex` |
| HTTP replay | reqwest | `reqwest` |
| Error handling | — | `anyhow`, `thiserror` |
| Test HTTP server | axum | `axum` (dev) |
| Property testing | proptest | `proptest` (dev) |

### Stack Lineage

The egui/wgpu/winit layer is taken directly from the ert-rust project (`egui = "0.31"`, `wgpu = "24"`, `winit = "0.30"`). The `WindowManager`, per-window `egui::Context`/`egui_winit::State`/`egui_wgpu::Renderer` pattern, shared `Arc<Device>`/`Arc<Queue>`, and winit `ApplicationHandler` event routing all port over with minimal changes.

---

## Project Structure

```
the_browser/
├── Cargo.toml
├── migrations/
│   └── 001_initial.sql
├── src/
│   ├── main.rs                  # entry point: BrowserCore init, event loop
│   ├── core.rs                  # BrowserCore — owns WebContext, DB, pipeline
│   ├── browser/
│   │   ├── mod.rs
│   │   ├── window.rs            # BrowserWindow: winit + wgpu + egui + tabs
│   │   ├── window_manager.rs    # WindowManager (adapted from ert-rust)
│   │   ├── tab.rs               # Tab: WebView + per-tab state
│   │   ├── embed.rs             # XEmbed: reparent + resize + show/hide
│   │   ├── capture.rs           # webkit2gtk resource-load-started signals
│   │   └── injection.rs         # WebSocket-only JS patch
│   ├── learn/
│   │   ├── mod.rs
│   │   ├── events.rs            # CapturedEvent, RawHttpRequest, WsFrame
│   │   ├── cluster.rs           # URL pattern clustering
│   │   ├── schema.rs            # JSON schema inference + accumulation
│   │   ├── auth.rs              # auth pattern detection
│   │   └── session.rs           # site session: upsert + observation write
│   ├── storage/
│   │   ├── mod.rs
│   │   ├── db.rs                # sqlx pool, migrations
│   │   └── models.rs            # Site, Endpoint, Observation structs
│   └── ui/
│       ├── mod.rs
│       ├── chrome.rs            # egui chrome widgets: tab bar, URL bar, nav buttons
│       └── learn_panel.rs       # egui learn panel widget
```

---

## Window Layout

```
winit Window (wgpu surface — egui renders here)
┌────────────────────────────────────────────────┐
│ egui TopPanel: Tab Bar (~36px)                 │
│  [github.com ×]  [notion.so ×]  [+]           │
├────────────────────────────────────────────────┤
│ egui TopPanel: Chrome Bar (~48px)              │
│  ← →  [ https://github.com           ]  ●     │
├────────────────────────────────────────────────┤
│                                                │
│  webkit2gtk WebView (XEmbed child window)      │
│  positioned at (0, 84), fills to learn panel  │
│                                                │
├────────────────────────────────────────────────┤
│ egui BottomPanel: Learn Panel (collapsible)    │
│  github.com — 12 endpoints                    │
│  GET /api/v1/repos/{owner}/{repo}              │
└────────────────────────────────────────────────┘
```

The wgpu surface covers the entire winit window. egui renders the chrome panels. The content rect (between chrome bar and learn panel) is where the webkit2gtk WebView lives — egui leaves that area empty, the embedded X11 window fills it.

On learn panel toggle: the content rect shrinks or grows, and `embed.rs` calls `XMoveResizeWindow` to match. On window resize: both the wgpu surface and the embedded WebView are resized in the same handler.

For multi-tab: all tabs have WebViews created and realized. Only the active tab's WebView is mapped (`XMapWindow`); others are unmapped (`XUnmapWindow`). Tab switch = unmap previous + map next + update URL bar.

---

## BrowserCore — Central Process

`BrowserCore` is created once at startup and never destroyed until explicit quit. It owns everything that must survive window lifetime.

```rust
// core.rs
pub struct BrowserCore {
    // Shared across all WebViews — owns cookie store, disk cache, permissions
    pub web_context: webkit2gtk::WebContext,

    // SQLite pool — learned endpoints, history
    pub db: sqlx::SqlitePool,

    // Channel into the Tokio pipeline (cloned into webkit2gtk signal closures)
    pub capture_tx: std::sync::mpsc::Sender<CapturedEvent>,

    // Channel from Tokio pipeline back to main thread for UI updates
    pub ui_rx: std::sync::mpsc::Receiver<UiUpdate>,

    // Window lifecycle
    pub window_manager: WindowManager,
}

impl BrowserCore {
    pub async fn new() -> anyhow::Result<Self> { ... }
    pub fn open_window(&mut self, event_loop: &ActiveEventLoop) -> WindowId { ... }
    pub fn close_window(&mut self, id: WindowId) {
        self.window_manager.remove(id);
        // No process exit — core keeps running
    }
    pub fn quit(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.exit();
    }
}
```

**`webkit2gtk::WebContext` is shared.** All WebViews are constructed with `WebView::with_context(&core.web_context)`. This means:
- One cookie jar for the entire browser session
- One disk cache shared across all tabs and windows
- Log into a site once — all tabs have the session

**Process lifetime:** the event loop runs until `event_loop.exit()` is called explicitly (menu quit, Cmd+Q, or `core.quit()`). Closing the last window removes it from `WindowManager` but does not call exit.

```rust
// main.rs
impl ApplicationHandler for App {
    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WinitWindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                let app_id = self.core.window_manager.lookup(id);
                self.core.close_window(app_id);
                // No exit here
            }
            _ => { ... }
        }
    }
}
```

---

## Multi-Window & Tab Architecture

### WindowManager (from ert-rust)

```rust
// browser/window_manager.rs
pub struct WindowManager {
    windows: HashMap<WindowId, BrowserWindow>,
    winit_to_id: HashMap<winit::window::WindowId, WindowId>,
    device: Arc<wgpu::Device>,    // shared across all windows
    queue: Arc<wgpu::Queue>,      // shared across all windows
    instance: Arc<wgpu::Instance>,
}
```

Shared `Arc<Device>` and `Arc<Queue>` means wgpu resources (textures, buffers) can be shared across windows — relevant when the learn panel for one window wants to display data that was captured in another.

### BrowserWindow

```rust
// browser/window.rs
pub struct BrowserWindow {
    pub winit_window: Arc<winit::window::Window>,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    egui_ctx: egui::Context,
    egui_winit: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub chrome: ChromeState,       // URL bar text, nav button state, learn panel open
}
```

### Tab

```rust
// browser/tab.rs
pub struct Tab {
    pub id: TabId,
    pub embedded: EmbeddedWebView,   // webkit2gtk WebView + XID
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub schema_accumulator: HashMap<String, SchemaAccumulator>,
}
```

Each `Tab` owns one `EmbeddedWebView`. On creation the WebView is realized and embedded into the parent window. On tab switch, the previous tab's WebView is hidden and the new one shown.

---

## Threading Model

```
main thread (winit event loop + GLib pump)
  │
  │  winit events (keyboard, mouse, resize, close)
  │  → egui_winit::State::on_window_event()
  │
  │  webkit2gtk resource-load-started signal fires
  │  → clone capture_tx, send CapturedEvent
  │
  │  about_to_wait: pump GLib
  │  → glib::MainContext::default().iteration(false) in loop
  │  → drains pending webkit2gtk signals, GTK redraws
  │
  │  about_to_wait: drain ui_rx (non-blocking)
  │  → ui_rx.try_recv() → chrome_widgets.update(update)
  │
  ↕  std::sync::mpsc  (capture_tx / capture_rx)
  ↕  std::sync::mpsc  (ui_tx / ui_rx)
  │
tokio thread (spawned before event loop starts)
  │
  └─ capture_rx.recv() → filter → cluster → schema → auth → session → sqlx
     → ui_tx.send(UiUpdate { window_id, tab_id, json })
```

### GLib Integration

webkit2gtk's signals fire on the GLib main loop. winit's event loop is not GLib. The bridge is manual GLib pumping in winit's `about_to_wait` callback — the hook that fires when the event queue is empty and the loop is about to sleep:

```rust
fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
    // Drain all pending GLib events without blocking.
    // This fires any queued webkit2gtk signals (resource loads,
    // navigation callbacks, WebSocket IPC, etc.)
    let ctx = glib::MainContext::default();
    while ctx.iteration(false) {}

    // Drain UI updates from the Tokio pipeline
    if let Some(core) = self.core.as_mut() {
        while let Ok(update) = core.ui_rx.try_recv() {
            core.window_manager.apply_ui_update(update);
        }
    }

    // Request redraws for all windows
    for window in self.core.as_ref().unwrap().window_manager.windows() {
        window.winit_window.request_redraw();
    }
}
```

`ctx.iteration(false)` is non-blocking — it processes one pending GLib event and returns immediately if none are queued. Calling it in a loop drains the full backlog without starving winit. webkit2gtk signals including `resource-load-started` are GLib signals and will fire here.

### Rules
- All GTK/webkit2gtk/GLib calls on main thread only
- All sqlx calls inside the Tokio task only
- `capture_tx` is `Send` and can be cloned into webkit2gtk signal closures
- `ui_rx.try_recv()` is non-blocking; called in `about_to_wait` only
- `egui_ctx.request_repaint()` can be called from any thread to wake the event loop

---

## XEmbed Integration

XEmbed is the X11 protocol for embedding one application's window inside another. It is how browser plugins worked, how terminal multiplexers embed terminals, and how we embed webkit2gtk inside the winit window.

### Initialization Sequence

```rust
// browser/embed.rs

pub struct EmbeddedWebView {
    pub webview: webkit2gtk::WebView,
    xid: u64,                    // X11 window ID of the webkit2gtk widget
    parent_xid: u64,             // X11 window ID of the winit window
    conn: Arc<x11rb::xcb_ffi::XCBConnection>,
}

impl EmbeddedWebView {
    pub fn new(
        web_context: &webkit2gtk::WebContext,
        parent_xid: u64,
        conn: Arc<x11rb::xcb_ffi::XCBConnection>,
    ) -> anyhow::Result<Self> {
        // 1. Create WebView with shared context
        let webview = webkit2gtk::WebView::with_context(web_context);

        // 2. Wrap in a hidden GtkWindow to force X11 window realization
        let container = gtk::Window::new(gtk::WindowType::Toplevel);
        container.add(&webview);
        container.set_decorated(false);
        container.show_all();  // forces GDK/X11 window creation

        // 3. Get X11 window ID
        let gdk_window = webview.window().context("WebView has no GDK window")?;
        let xid = unsafe { gdkx11::ffi::gdk_x11_window_get_xid(gdk_window.as_ptr()) };

        // 4. Reparent into winit window
        use x11rb::protocol::xproto::ConnectionExt;
        conn.reparent_window(xid as u32, parent_xid as u32, 0, 0)?;
        conn.flush()?;

        Ok(Self { webview, xid, parent_xid, conn })
    }

    pub fn resize(&self, x: i32, y: i32, width: u32, height: u32) {
        use x11rb::protocol::xproto::ConnectionExt;
        let _ = self.conn.configure_window(
            self.xid as u32,
            &x11rb::protocol::xproto::ConfigureWindowAux::new()
                .x(x).y(y).width(width).height(height),
        );
        let _ = self.conn.flush();
    }

    pub fn show(&self) {
        use x11rb::protocol::xproto::ConnectionExt;
        let _ = self.conn.map_window(self.xid as u32);
        let _ = self.conn.flush();
    }

    pub fn hide(&self) {
        use x11rb::protocol::xproto::ConnectionExt;
        let _ = self.conn.unmap_window(self.xid as u32);
        let _ = self.conn.flush();
    }
}
```

### Getting Parent XID from winit

```rust
use winit::platform::x11::WindowExtX11;
let parent_xid = winit_window.xlib_window()
    .context("Not running on X11")?;
```

### Resize on Window Events

```rust
WindowEvent::Resized(size) => {
    // Resize wgpu surface
    surface_config.width  = size.width;
    surface_config.height = size.height;
    surface.configure(&device, &surface_config);

    // Recompute content rect
    let chrome_height = window.chrome.total_height(); // tab bar + chrome bar
    let learn_height  = window.chrome.learn_panel_height(); // 0 if closed
    let content_y = chrome_height;
    let content_h = size.height.saturating_sub(chrome_height + learn_height);

    // Resize the active tab's embedded WebView
    if let Some(tab) = window.active_tab_mut() {
        tab.embedded.resize(0, content_y as i32, size.width, content_h);
    }
}
```

### Input Routing

X11 delivers mouse and keyboard events to whichever window is under the cursor / has focus. When the cursor is in the content area, events go to the webkit2gtk X11 window directly — no manual routing needed. When the cursor is in the egui chrome area, events go to the winit X11 window and are processed by `egui_winit`. This is the fundamental advantage of XEmbed over other approaches.

### Keyboard Focus Management

On click in content area: webkit2gtk receives focus automatically via X11.
On click in URL bar (egui): winit receives the click, egui gains focus. webkit2gtk loses keyboard focus automatically.
For programmatic focus transfer (e.g. Escape from URL bar → restore content focus):

```rust
use x11rb::protocol::xproto::ConnectionExt;
conn.set_input_focus(
    x11rb::protocol::xproto::InputFocus::POINTER_ROOT,
    tab.embedded.xid as u32,
    x11rb::CURRENT_TIME,
)?;
```

---

## Network Capture

### Primary: webkit2gtk Resource Load Signals

Same as described in the Core Philosophy section. `browser/capture.rs` connects `resource-load-started` on each WebView after creation. The signal closure clones `capture_tx` (from `BrowserCore`) and sends `CapturedEvent::Http(...)` into the pipeline.

All HTTP traffic — fetch, XHR, service worker requests, EventSource, Beacon, prefetch — is captured. TLS is transparent. Every request header including `Cookie` and `Authorization` is available.

Static assets (CSS, images, fonts, JS files) are filtered in the capture layer before entering the pipeline.

See the full signal connection code in v2.0 of this document — it is unchanged.

### Supplement: WebSocket JS Patch

`browser/injection.rs` contains the WebSocket frame patch only. Loaded via webkit2gtk's `add_script()` / user script API. Unchanged from v2.0.

---

## Capture Event Model

Unchanged from v2.0. `CapturedEvent`, `RawHttpRequest`, `WsFrame`, `WsDirection` are defined in `learn/events.rs`. The Tokio pipeline pattern-matches on variant.

`UiUpdate` gains routing fields:

```rust
pub struct UiUpdate {
    pub window_id: WindowId,
    pub tab_id: TabId,
    pub json: String,
}
```

---

## Learn Mode Pipeline

Unchanged from v2.0. Five stages: filter → cluster → schema → auth → session. Pure functions, independently testable. WebSocket frames go through a parallel branch.

---

## URL Pattern Clustering

Unchanged from v2.0. Numeric → `{id}`, UUID → `{uuid}`, hex 20+ chars → `{hash}`. No slug heuristic. Single-observation URLs stored as literals, promoted on second match.

---

## Schema Inference

Unchanged from v2.0. `SchemaAccumulator` struct, 70% presence threshold, nullable tracking, type conflict → `"any"`.

---

## Auth Detection

Unchanged from v2.0.

---

## Session Boundaries

Unchanged from v2.0. Domain + 30-minute inactivity gap.

---

## Storage

Unchanged from v2.0. Migration, `raw_urls` table, `ws_endpoints` table, `obs_count` denormalized column.

---

## Cookie Extraction for Replay

Unchanged from v2.0. `webkit2gtk::CookieManager` is accessible from `BrowserCore::web_context`. Cookies are in our process — no proxy or interception needed.

---

## UI Push Mechanism

The Tokio pipeline sends `UiUpdate { window_id, tab_id, json }` to `ui_rx`. In `about_to_wait`, the main thread drains it:

```rust
while let Ok(update) = core.ui_rx.try_recv() {
    if let Some(window) = core.window_manager.get_mut(update.window_id) {
        window.chrome.pending_endpoint_update = Some(update.json);
    }
}
```

The pending update is consumed during the next egui frame draw in `ui/learn_panel.rs`. There is no `evaluate_script` call — egui state is just a Rust struct. The learn panel reads `chrome.pending_endpoint_update` and calls its own `update_endpoints()`.

This is cleaner than the previous WebView-based approach where updates had to be serialized through `evaluate_script()`.

---

## Automated Test Guidelines

### Unit Tests

Unchanged from v2.0. All `cluster.rs`, `schema.rs`, `auth.rs`, `events.rs` unit tests apply directly. The pipeline is pure Rust with no egui or WebView dependencies.

Reference the full test specifications in v2.0 for:
- `classify_segment()` — all segment type cases
- `cluster_urls()` — single/multiple observation promotion, nested patterns, idempotency
- `SchemaAccumulator` — required threshold (70%), nullable, type conflicts, serialize/deserialize roundtrip
- `detect_auth()` — all auth types, case-insensitive headers, co-occurrence
- `parse_ipc_message()` — valid/invalid/missing fields

Property-based tests with `proptest`:
- `classify_segment` is total (never panics on arbitrary input)
- `cluster_urls` preserves segment count
- `SchemaAccumulator::observe` is total on arbitrary JSON
- Clustering is idempotent

### Integration Tests

Unchanged from v2.0. Pipeline integration, DB persistence, HAR fixture replay, WebSocket endpoint storage. These are pure Rust tests against in-memory SQLite — no egui or WebView.

### egui Widget Tests

egui widgets are pure functions of state → painted commands. Test by checking the `ChromeState` mutations, not rendered output:

```rust
#[test]
fn url_bar_submit_updates_state() {
    let mut chrome = ChromeState::default();
    chrome.url_input = "https://example.com".into();
    let action = chrome.handle_submit();
    assert_eq!(action, ChromeAction::Navigate("https://example.com".into()));
}

#[test]
fn tab_switch_hides_previous_shows_next() {
    let mut window_state = mock_browser_window_with_two_tabs();
    window_state.switch_tab(1);
    assert_eq!(window_state.active_tab, 1);
    assert!(window_state.tabs[0].embedded.is_hidden());
    assert!(window_state.tabs[1].embedded.is_visible());
}

#[test]
fn learn_panel_toggle_changes_content_rect() {
    let mut chrome = ChromeState::default();
    let rect_open   = chrome.content_rect(800, 600);
    chrome.learn_panel_open = false;
    let rect_closed = chrome.content_rect(800, 600);
    assert!(rect_open.height() < rect_closed.height());
}
```

### XEmbed Tests

These test the embed module in isolation, without a full browser stack. They require an X11 display (`DISPLAY` env var set; skip gracefully if absent).

```rust
#[test]
#[cfg(target_os = "linux")]
fn webview_xid_is_nonzero_after_realization() {
    gtk::init().unwrap();
    let ctx = webkit2gtk::WebContext::default().unwrap();
    let wv  = webkit2gtk::WebView::with_context(&ctx);
    let win = gtk::Window::new(gtk::WindowType::Toplevel);
    win.add(&wv);
    win.show_all();
    // Pump GLib until window is realized
    let glib_ctx = glib::MainContext::default();
    for _ in 0..10 { glib_ctx.iteration(false); }
    let xid = embed::get_xid(&wv);
    assert!(xid.is_ok());
    assert!(xid.unwrap() > 0);
}

#[test]
#[cfg(target_os = "linux")]
fn resize_does_not_panic_with_zero_dimensions() {
    // Verifies XMoveResizeWindow handles edge cases
    // (zero-height content area when learn panel fills window)
    let embedded = setup_test_webview();
    embedded.resize(0, 84, 800, 0); // must not panic
}
```

### End-to-End Tests

Same test server infrastructure from v2.0 (axum, deterministic endpoints). E2E tests now additionally verify:

- **Multi-tab capture**: two tabs open to different origins, both capture independently, endpoints from each domain stored separately
- **Tab switch preserves state**: switch away from a tab, switch back, endpoint list still shows previous domain's data
- **Window close without quit**: open two windows, close one, second window still captures traffic
- **Learn panel in egui**: query `ChromeState::endpoints` directly (no DOM needed) after navigation

---

## Cargo.toml

```toml
[package]
name = "the_browser"
version = "0.1.0"
edition = "2021"

[dependencies]
# Window + rendering (from ert-rust)
winit       = "0.30"
wgpu        = "24"
egui        = "0.31"
egui-wgpu   = "0.31"
egui-winit  = "0.31"

# WebKit + GTK (Linux)
webkit2gtk  = { version = "0.20", features = ["v2_40"] }
glib        = "0.20"
gtk         = "0.18"
gdk         = "0.18"
gdkx11      = "0.18"

# X11 embedding
x11rb       = { version = "0.13", features = ["xcb"] }

# Async + storage
tokio       = { version = "1", features = ["full"] }
sqlx        = { version = "0.8", features = ["sqlite", "runtime-tokio", "migrate"] }

# Serialization
serde       = { version = "1", features = ["derive"] }
serde_json  = "1"

# Utilities
regex       = "1"
url         = "2"
reqwest     = { version = "0.12", features = ["json", "cookies"] }
anyhow      = "1"
thiserror   = "2"

[dev-dependencies]
proptest    = "1"
axum        = "0.7"
tokio-test  = "0.4"
tempfile    = "3"
```

System packages required on Linux:
```
sudo apt install \
  libwebkit2gtk-4.1-dev \
  libgtk-3-dev \
  libgdk-3-dev \
  libx11-xcb-dev \
  libxcb-xfixes0-dev
```

---

## Build Order

### Week 1 — Window + egui Chrome + XEmbed

1. Port `WindowManager` from ert-rust. Adapt `WindowId` → `BrowserWindowId`. Verify shared `Arc<Device>`/`Arc<Queue>` compiles.
2. Open a single winit window. Render a solid color with wgpu. Verify resize works.
3. Add egui rendering (from ert-rust `egui_renderer.rs`). Render a placeholder URL bar panel. Verify text input works.
4. `gtk::init()` in `main()` before event loop. Add GLib pump in `about_to_wait`. Verify it compiles and runs without deadlock.
5. Create a `webkit2gtk::WebContext`. Create a `webkit2gtk::WebView`, realize it in a hidden `gtk::Window`, get its XID.
6. `XReparentWindow` the WebView into the winit window. Navigate WebView to `https://example.com`. Verify it renders in the content rect.
7. Wire window resize: wgpu surface resize + `XMoveResizeWindow` to match content rect below egui panels.
8. Add tab bar panel in egui. Two tabs, tab switch shows/hides WebViews via `XMapWindow`/`XUnmapWindow`.
9. URL bar in egui submits via `enter`: calls `webview.load_uri(url)`.
10. Nav signals from webkit2gtk (`load-changed`) → update URL bar text via `ChromeState`.
11. `BrowserCore` struct: move `WebContext`, channels, and `WindowManager` into it. `WindowEvent::CloseRequested` removes window but does not exit.

**Checkpoint:** a functional browser. Multiple tabs, back/forward, URL bar, resize. Closing the window does not kill the process (verify: reopen window from a second `open_window()` call on a timer).

---

### Week 2 — Native HTTP Capture

1. `browser/capture.rs`: `connect_signals(webview, capture_tx)` — attach `resource-load-started` to each WebView on creation.
2. Set up mpsc channels in `BrowserCore`. Spawn Tokio thread. Pipeline stub logs to stdout.
3. Filter: drop `Content-Type` = CSS, JS, images, fonts.
4. Test: browse GitHub. All API calls appear in stdout. Static assets absent. Cookie and Authorization headers visible.
5. Compare against DevTools Network tab — verify completeness.

**Checkpoint:** all API traffic printed, no static assets, all request headers captured including Cookie.

---

### Week 3 — WebSocket Supplement + Pipeline

1. WebSocket JS patch in `injection.rs`. Load via `webkit2gtk::UserContentManager::add_script()`.
2. IPC messages received via `WebView::connect_script_message_received()`. Deserialize into `WsFrame`.
3. `learn/cluster.rs`: implement + full unit tests. All pass.
4. `learn/schema.rs`: implement + full unit tests + proptest. All pass.
5. Wire HTTP events through cluster + schema accumulator. Log patterns to stdout.
6. Test WebSocket capture against a local WS server. Verify frame capture.

**Checkpoint:** HTTP requests produce URL patterns and schema accumulations. WebSocket frames captured.

---

### Week 4 — Auth + Storage

1. `learn/auth.rs`: implement + full unit tests. All pass.
2. `storage/db.rs`: `Db::open()`, run migrations.
3. `learn/session.rs`: `upsert_site`, `upsert_endpoint`, `insert_observation`, session boundary logic.
4. Wire auth + session into Tokio pipeline. DB writes on session close.
5. Integration tests: full pipeline, persistence. All pass.
6. Manual: browse a site, `sqlite3 ~/.the_browser/data.db "SELECT * FROM endpoints"`.

**Checkpoint:** endpoints survive browser restart. `obs_count` increments with usage.

---

### Week 5 — Learn Panel

1. `ui/learn_panel.rs`: egui widget rendering endpoint list from `Vec<EndpointRow>`.
2. `UiUpdate` routed to correct window + tab via `window_id`/`tab_id`. `ChromeState` holds `pending_endpoint_update`.
3. Panel consumed in egui frame: `learn_panel.draw(ctx, &chrome.current_endpoints)`.
4. Domain filter: navigate event updates `chrome.current_domain`, Tokio queries DB for that domain and sends refresh.
5. Collapsible panel: toggle button, height animates via egui's built-in animation.
6. Content rect recalculated on toggle → `XMoveResizeWindow`.
7. egui widget unit tests: ChromeState mutations, content rect calculations.
8. E2E: verify endpoint list populates after navigation.

**Checkpoint:** learn panel shows API map for current site. Updates live. Resizes WebView correctly on toggle.

---

### Week 6 — Replay

1. `get_cookies_for_url()` via `webkit2gtk::CookieManager` (from `BrowserCore::web_context`).
2. `replay.rs`: `fire_request(endpoint, cookies)` → reqwest.
3. Replay button in learn panel egui widget → `ChromeAction::Replay(endpoint_id)`.
4. Main thread handles action: get cookies → send to Tokio → fire reqwest → send result back as `UiUpdate`.
5. Learn panel displays replay result: status, body, schema match indicator.
6. E2E replay test.

**Checkpoint:** replay button returns live authenticated response in the learn panel.

---

## Go / No-Go

| Gate | Question | If No |
|------|----------|-------|
| End of Week 1, step 6 | Does XEmbed work? webkit2gtk renders in the correct rect? | Fallback: separate OS windows positioned adjacently; investigate Wayland subsurface |
| End of Week 1, step 4 | Does GLib pump in `about_to_wait` work without deadlock or missed signals? | Use a dedicated GLib thread with a channel bridge instead |
| End of Week 1 | Is resize smooth? XMoveResizeWindow keeps up with drag? | Add debounce; investigate if xcb sync is needed |
| End of Week 2 | Does `resource-load-started` capture all traffic visible in DevTools? | Check webkit2gtk version header access; test with a known-header request |
| End of Week 4 | Is SQLite write volume manageable after a week of browsing? | Add observation deduplication; enable WAL mode |
| End of Week 6 | Do replayed requests return valid authenticated responses? | `CookieManager` async timing — add explicit flush before cookie read |

---

*Document Version: 3.0*
*Last Updated: 2026-03-20*
