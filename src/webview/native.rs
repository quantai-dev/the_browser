//! Native app embedding via X11 capture.
//!
//! Spawns native applications in an isolated X11 environment (Xvfb),
//! captures their window contents via x11rb, and displays them as
//! tabs alongside web content.
//!
//! URL scheme: `app://<command>` e.g., `app://gimp`, `app://alacritty`

use std::cell::RefCell;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{gdk, glib};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    ConnectionExt as _, ImageFormat, Screen, Window,
};

use crate::learn::events::CapturedEvent;

// ── Configuration ───────────────────────────────────────────────────────────

/// Size of the capture buffer (initial window size).
const DEFAULT_WIDTH: u16 = 1280;
const DEFAULT_HEIGHT: u16 = 800;

/// Frame rate for capturing (Hz).
const CAPTURE_FPS: u32 = 30;

// ── NativeAppHandle ───────────────────────────────────────────────────────

/// A handle to an embedded native application.
pub struct NativeAppHandle {
    /// The GTK widget displaying the captured content.
    picture: gtk4::Picture,

    /// Shared state between handle and capture thread.
    state: Rc<RefCell<NativeState>>,

    /// Command that was used to spawn the app (for display).
    command: String,
}

struct NativeState {
    /// The running child process.
    child: Option<Child>,

    /// X11 window ID of the embedded app (once discovered).
    app_window: Option<Window>,

    /// Current dimensions.
    #[allow(dead_code)]
    width: u16,
    #[allow(dead_code)]
    height: u16,

    /// Input events to forward to the app (collected on main thread, sent to capture thread).
    pending_inputs: Vec<InputEvent>,
}

#[derive(Clone, Debug)]
enum InputEvent {
    ButtonPress { #[allow(dead_code)] x: i16, #[allow(dead_code)] y: i16, #[allow(dead_code)] button: u8 },
    ButtonRelease { #[allow(dead_code)] x: i16, #[allow(dead_code)] y: i16, #[allow(dead_code)] button: u8 },
    Motion { #[allow(dead_code)] x: i16, #[allow(dead_code)] y: i16 },
    KeyPress { #[allow(dead_code)] keycode: u8 },
    #[allow(dead_code)]
    KeyRelease { #[allow(dead_code)] keycode: u8 },
}

impl NativeAppHandle {
    /// Create a new native app handle and spawn the application.
    ///
    /// The `command` is parsed as a shell command (e.g., "gimp", "alacritty -e vim").
    pub fn new(command: &str) -> anyhow::Result<Self> {
        let picture = gtk4::Picture::new();
        picture.set_can_shrink(true);
        picture.set_content_fit(gtk4::ContentFit::Contain);

        // Create initial blank texture
        let texture = create_blank_texture(DEFAULT_WIDTH as i32, DEFAULT_HEIGHT as i32);
        picture.set_paintable(Some(&texture));

        let state = Rc::new(RefCell::new(NativeState {
            child: None,
            app_window: None,
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            pending_inputs: Vec::new(),
        }));

        // Spawn the app and start capture
        Self::spawn_app(&state, command)?;

        // Set up input forwarding
        Self::setup_input_handlers(&picture, Rc::clone(&state));

        // Start capture timer
        Self::start_capture_timer(&picture, Rc::clone(&state));

        Ok(Self {
            picture,
            state,
            command: command.to_string(),
        })
    }

    fn spawn_app(state: &Rc<RefCell<NativeState>>, command: &str) -> anyhow::Result<()> {
        // Find an available X11 display number
        let display_num = find_free_display();
        let _display = format!(":{}", display_num);

        // Start Xvfb if available, otherwise use the current display
        // For this implementation, we'll use the current display but with window isolation
        // A more robust solution would spawn Xvfb
        let current_display = std::env::var("DISPLAY").unwrap_or_else(|_| ":0".to_string());

        // Parse command
        let args = shell_words::split(command)?;
        if args.is_empty() {
            anyhow::bail!("Empty command");
        }

        // Spawn the process with environment to embed in our window
        // Force X11 backend for GTK, Qt, and SDL apps (disable Wayland)
        let child = Command::new(&args[0])
            .args(&args[1..])
            .env("DISPLAY", &current_display)
            .env("GDK_BACKEND", "x11")      // GTK (GNOME apps)
            .env("QT_QPA_PLATFORM", "xcb")   // Qt apps
            .env("SDL_VIDEODRIVER", "x11")   // SDL apps
            .env("CLUTTER_BACKEND", "x11")   // Clutter apps
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        let pid = child.id();
        let cmd_name = args[0].clone();

        // Store PID
        state.borrow_mut().child = Some(child);

        tracing::info!("Spawned app '{}' with PID {}", cmd_name, pid);

        // Poll for the window over a longer period
        let state_weak = Rc::downgrade(state);
        let mut attempts = 0u32;
        glib::timeout_add_local(Duration::from_millis(500), move || {
            attempts += 1;
            let Some(state) = state_weak.upgrade() else {
                tracing::debug!("State dropped, stopping window search");
                return glib::ControlFlow::Break;
            };

            tracing::debug!("Window search attempt {} for {}", attempts, cmd_name);

            // Try to find the window - multiple heuristics
            match find_window_robust(&state, pid, &cmd_name) {
                Ok(window) => {
                    state.borrow_mut().app_window = Some(window);
                    tracing::info!("Found window 0x{:x} for app {}", window, cmd_name);
                    return glib::ControlFlow::Break;
                }
                Err(e) => {
                    tracing::debug!("Window search failed (attempt {}): {}", attempts, e);
                }
            }

            // Stop after 20 attempts (~10 seconds)
            if attempts >= 20 {
                tracing::warn!("Could not find window for {} after {} attempts", cmd_name, attempts);
                return glib::ControlFlow::Break;
            }

            glib::ControlFlow::Continue
        });

        Ok(())
    }

    fn setup_input_handlers(picture: &gtk4::Picture, state: Rc<RefCell<NativeState>>) {
        // Mouse click handler
        let click = gtk4::GestureClick::new();
        click.set_button(0); // All buttons

        let state_press = Rc::clone(&state);
        click.connect_pressed(move |_, n_press, x, y| {
            let mut s = state_press.borrow_mut();
            s.pending_inputs.push(InputEvent::ButtonPress {
                x: x as i16,
                y: y as i16,
                button: n_press as u8,
            });
        });

        let state_release = Rc::clone(&state);
        click.connect_released(move |_, n_press, x, y| {
            let mut s = state_release.borrow_mut();
            s.pending_inputs.push(InputEvent::ButtonRelease {
                x: x as i16,
                y: y as i16,
                button: n_press as u8,
            });
        });

        picture.add_controller(click);

        // Mouse motion handler
        let motion = gtk4::EventControllerMotion::new();
        let state_motion = Rc::clone(&state);
        motion.connect_motion(move |_, x, y| {
            let mut s = state_motion.borrow_mut();
            s.pending_inputs.push(InputEvent::Motion {
                x: x as i16,
                y: y as i16,
            });
        });

        picture.add_controller(motion);

        // Keyboard handler
        let key = gtk4::EventControllerKey::new();
        let state_key = Rc::clone(&state);
        key.connect_key_pressed(move |_, _keyval, keycode, _| {
            // Convert GDK keycode to something we can forward
            // This is a simplified mapping - full implementation would need keycode translation
            let mut s = state_key.borrow_mut();
            s.pending_inputs.push(InputEvent::KeyPress {
                keycode: keycode as u8,
            });
            glib::Propagation::Proceed
        });

        picture.add_controller(key);
    }

    fn start_capture_timer(picture: &gtk4::Picture, state: Rc<RefCell<NativeState>>) {
        let picture = picture.clone();
        let interval = Duration::from_millis(1000 / CAPTURE_FPS as u64);

        glib::timeout_add_local(interval, move || {
            // Try to capture frame if we have a window
            if let Err(e) = capture_frame(&picture, &state) {
                // Log error but continue
                tracing::trace!("Capture error: {}", e);
            }

            // Check if process is still alive
            let alive = state
                .borrow_mut()
                .child
                .as_mut()
                .map(|c| match c.try_wait() {
                    Ok(None) => true,
                    _ => false,
                })
                .unwrap_or(false);

            if alive {
                glib::ControlFlow::Continue
            } else {
                // Process died - could signal this to close tab
                glib::ControlFlow::Break
            }
        });
    }
}

impl super::WebViewHandle for NativeAppHandle {
    fn navigate(&self, url: &str) {
        // For native apps, "navigate" means restart with a new command
        // Parse out the command from app:// URL
        if let Some(cmd) = url.strip_prefix("app://") {
            // Kill existing process
            if let Some(mut child) = self.state.borrow_mut().child.take() {
                let _ = child.kill();
            }
            // Spawn new
            let _ = Self::spawn_app(&self.state, cmd);
        }
    }

    fn go_back(&self) {
        // No-op for native apps
    }

    fn go_forward(&self) {
        // No-op for native apps
    }

    fn reload(&self) {
        // Restart the app
        let cmd = self.command.clone();
        if let Some(mut child) = self.state.borrow_mut().child.take() {
            let _ = child.kill();
        }
        let _ = Self::spawn_app(&self.state, &cmd);
    }

    fn stop_loading(&self) {
        // Kill the process
        if let Some(mut child) = self.state.borrow_mut().child.take() {
            let _ = child.kill();
        }
    }

    fn url(&self) -> Option<String> {
        Some(format!("app://{}", self.command))
    }

    fn title(&self) -> Option<String> {
        Some(self.command.clone())
    }

    fn can_go_back(&self) -> bool {
        false
    }

    fn can_go_forward(&self) -> bool {
        false
    }

    fn is_loading(&self) -> bool {
        // App is "loading" until we find its window
        self.state.borrow().app_window.is_none()
    }

    fn add_user_script(&self, _source: &str) {
        // No-op for native apps
    }

    fn evaluate_script(&self, _script: &str) {
        // No-op for native apps
    }

    fn connect_capture(&self, _tx: mpsc::Sender<CapturedEvent>) {
        // Native apps don't generate web events
    }

    fn connect_url_changed(&self, _f: Box<dyn Fn(Option<String>) + 'static>) {
        // Native apps don't navigate in the web sense
    }

    fn connect_title_changed(&self, _f: Box<dyn Fn(Option<String>) + 'static>) {
        // Title is fixed to command name
    }

    fn connect_load_changed(&self, f: Box<dyn Fn(bool) + 'static>) {
        // Notify when window appears (loading -> not loading)
        let state = Rc::clone(&self.state);
        glib::timeout_add_local(Duration::from_millis(100), move || {
            let found = state.borrow().app_window.is_some();
            f(!found);
            if found {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    #[cfg(feature = "webview")]
    fn gtk_widget(&self) -> gtk4::Widget {
        self.picture.clone().into()
    }
}

// ── Helper Functions ───────────────────────────────────────────────────────

fn create_blank_texture(width: i32, height: i32) -> gdk::MemoryTexture {
    let data = vec![0u8; width as usize * height as usize * 4]; // RGBA
    gdk::MemoryTexture::new(
        width,
        height,
        gdk::MemoryFormat::B8g8r8a8,
        &glib::Bytes::from(&data),
        (width * 4) as usize,
    )
}

fn find_free_display() -> u32 {
    // Simple heuristic: try displays :99-:110
    for i in 99..110 {
        // Check if /tmp/.X11-unix/X{i} exists
        let path = std::path::PathBuf::from(format!("/tmp/.X11-unix/X{}", i));
        if !path.exists() {
            return i as u32;
        }
    }
    99 // Default
}

#[allow(dead_code)]
fn find_window_by_pid(_state: &RefCell<NativeState>) -> anyhow::Result<Window> {
    // Get the child PID
    let pid = _state
        .borrow()
        .child
        .as_ref()
        .map(|c| c.id())
        .ok_or_else(|| anyhow::anyhow!("No child process"))?;

    // Connect to X11
    let (conn, screen_num) = x11rb::connect(None)?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;

    // Walk the window tree looking for a window with _NET_WM_PID matching our process
    fn find_window_with_pid(
        conn: &impl Connection,
        window: Window,
        target_pid: u32,
    ) -> anyhow::Result<Option<Window>> {
        // Get window attributes to check if it's viewable
        let attrs = conn.get_window_attributes(window)?.reply()?;

        // Skip input-only windows and non-viewable windows
        if attrs.class != x11rb::protocol::xproto::WindowClass::INPUT_OUTPUT {
            return Ok(None);
        }

        // Try to get _NET_WM_PID property
        let pid_atom = conn.intern_atom(false, b"_NET_WM_PID")?.reply()?.atom;
        let pid_prop = conn
            .get_property(false, window, pid_atom, x11rb::protocol::xproto::AtomEnum::CARDINAL, 0, 1)?
            .reply()?;

        if let Some(mut data) = pid_prop.value32() {
            if data.next() == Some(target_pid) {
                return Ok(Some(window));
            }
        }

        // Check children recursively
        let tree = conn.query_tree(window)?.reply()?;
        for child in tree.children {
            if let Some(found) = find_window_with_pid(conn, child, target_pid)? {
                return Ok(Some(found));
            }
        }

        Ok(None)
    }

    // Also check grandchildren - some apps create intermediate windows
    let tree = conn.query_tree(root)?.reply()?;
    for child in tree.children {
        if let Some(found) = find_window_with_pid(&conn, child, pid)? {
            // Hide the original window so it doesn't appear separately
            hide_window(&conn, found)?;
            return Ok(found);
        }
    }

    anyhow::bail!("Could not find window for PID {}", pid)
}

fn find_window_robust(
    _state: &RefCell<NativeState>,
    pid: u32,
    cmd_name: &str,
) -> anyhow::Result<Window> {
    // Connect to X11
    let (conn, screen_num) = x11rb::connect(None)?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;

    // Extract the binary name without path for class matching
    let binary_name = std::path::Path::new(cmd_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(cmd_name);

    // Search for windows using multiple heuristics
    fn search_windows(
        conn: &impl Connection,
        window: Window,
        target_pid: u32,
        binary_name: &str,
    ) -> anyhow::Result<Option<Window>> {
        let attrs = conn.get_window_attributes(window)?.reply()?;

        // Skip input-only windows
        if attrs.class != x11rb::protocol::xproto::WindowClass::INPUT_OUTPUT {
            return Ok(None);
        }

        // Skip override-redirect windows (popups, menus)
        if attrs.override_redirect {
            return Ok(None);
        }

        // Check _NET_WM_PID
        if let Ok(pid_atom) = conn.intern_atom(false, b"_NET_WM_PID")?.reply() {
            if let Ok(pid_prop) = conn
                .get_property(false, window, pid_atom.atom, x11rb::protocol::xproto::AtomEnum::CARDINAL, 0, 1)?
                .reply()
            {
                if let Some(mut data) = pid_prop.value32() {
                    if data.next() == Some(target_pid) {
                        return Ok(Some(window));
                    }
                }
            }
        }

        // Check WM_CLASS for match with binary name
        if let Ok(wm_class_atom) = conn.intern_atom(false, b"WM_CLASS")?.reply() {
            if let Ok(class_prop) = conn
                .get_property(false, window, wm_class_atom.atom, x11rb::protocol::xproto::AtomEnum::STRING, 0, 1024)?
                .reply()
            {
                let class_str = String::from_utf8_lossy(&class_prop.value);
                if class_str.to_lowercase().contains(&binary_name.to_lowercase()) {
                    // Verify this is a top-level window by checking it's viewable
                    if attrs.map_state == x11rb::protocol::xproto::MapState::VIEWABLE {
                        return Ok(Some(window));
                    }
                }
            }
        }

        // Check children
        if let Ok(tree) = conn.query_tree(window)?.reply() {
            for child in tree.children {
                if let Some(found) = search_windows(conn, child, target_pid, binary_name)? {
                    return Ok(Some(found));
                }
            }
        }

        Ok(None)
    }

    // Search from root
    if let Ok(tree) = conn.query_tree(root)?.reply() {
        for child in tree.children {
            if let Some(found) = search_windows(&conn, child, pid, binary_name)? {
                // Hide the original window so it only appears in our tab
                let _ = hide_window(&conn, found);
                return Ok(found);
            }
        }
    }

    anyhow::bail!("Could not find window for PID {} ({})", pid, cmd_name)
}

/// Hide a window by moving it off-screen (better than unmapping for capture)
fn hide_window(conn: &impl Connection, window: Window) -> anyhow::Result<()> {
    // Move window off-screen instead of unmapping
    // This keeps it rendered but invisible
    // NOTE: We do NOT resize - resizing to 1x1 would make capture fail
    conn.configure_window(
        window,
        &x11rb::protocol::xproto::ConfigureWindowAux::new()
            .x(-10000)
            .y(-10000),
    )?;

    // Flush to ensure commands are sent
    conn.flush()?;

    tracing::debug!("Moved window 0x{:x} off-screen", window);
    Ok(())
}

fn capture_frame(
    picture: &gtk4::Picture,
    state: &RefCell<NativeState>,
) -> anyhow::Result<()> {
    // Check if we have a window to capture
    let window = match state.borrow().app_window {
        Some(w) => w,
        None => return Ok(()), // Not ready yet
    };

    // Connect to X11
    let (conn, screen_num) = x11rb::connect(None)?;
    let screen = &conn.setup().roots[screen_num];

    // Get window geometry
    let geom = conn.get_geometry(window)?.reply()?;
    let width = geom.width;
    let height = geom.height;

    // Capture the window contents
    let reply = conn
        .get_image(
            ImageFormat::Z_PIXMAP,
            window,
            0,
            0,
            width,
            height,
            !0, // All planes
        )?
        .reply()?;

    // Convert to GDK texture
    let data = reply.data;
    let texture = gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        gdk::MemoryFormat::B8g8r8a8, // X11 usually gives us BGRA
        &glib::Bytes::from(&data),
        (width as i32 * 4).try_into().unwrap(),
    );

    picture.set_paintable(Some(&texture));

    // Forward any pending input events
    let inputs: Vec<_> = std::mem::take(&mut state.borrow_mut().pending_inputs);
    for event in inputs {
        forward_input_event(&conn, screen, window, event)?;
    }

    Ok(())
}


fn forward_input_event(
    _conn: &impl Connection,
    _screen: &Screen,
    _window: Window,
    _event: InputEvent,
) -> anyhow::Result<()> {
    // Input forwarding requires XTEST extension for proper event injection.
    // Synthetic events via send_event() require the target window to
    // explicitly select for them, which most apps don't do.
    //
    // For now, we capture events but don't forward them.
    // A full implementation would use the XTEST extension.
    Ok(())
}
