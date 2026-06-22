# Phase 1.5: Browser UX & Performance Overhaul

**Goal**: Transform The Browser from a functional prototype into a polished, Chrome-like experience with enterprise-grade performance and security. This phase bridges the gap between Phase 1 (foundation) and Phase 2 (learn mode analysis).

**Primary Focus Areas**:
1. **UX Parity with Chrome** - Full keyboard shortcuts, downloads, bookmarks, history
2. **Performance for Trading Sites** - Handle data-heavy financial platforms smoothly
3. **Memory Management** - Tab suspension, OOM prevention, stable 24/7 operation
4. **Security Hardening** - Proper WebKit sandboxing with multi-process isolation

**Success Criteria**: Browse any site including data-heavy trading platforms smoothly, with full Chrome-compatible keyboard shortcuts, proper memory management, and seamless UX. Renderer crashes don't kill the browser. 20+ tabs open without OOM. TradingView updates at 60fps without UI freezing.

---

## Quick Reference: Critical Requirements

Before starting Phase 1.5 implementation:

```bash
# REQUIRED for sandbox to work
sudo apt install uidmap

# Verify installation
newuidmap --help  # Should show help, not "command not found"
```

**Without uidmap**: WebKit either crashes immediately or runs completely unsandboxed (security risk).

---

---

## Part A: Core UX Foundation (Chrome-Compatible)

### 1. Keyboard Shortcuts System

Full Chrome-compatible shortcuts using `gtk4::ShortcutController` with proper focus handling:

| Shortcut | Action | Implementation Notes |
|----------|--------|---------------------|
| `Ctrl+T` | New tab | Focus handling: works from anywhere |
| `Ctrl+W` | Close tab | Works even when focus is in WebView |
| `Ctrl+Shift+T` | Reopen closed tab | Maintain closed tab stack (last 10) |
| `Ctrl+L` | Focus address bar | Select all text, ready for input |
| `Ctrl+K` | Focus search/address | Alternative to Ctrl+L |
| `F12` | Toggle DevTools | Integrate with existing inspector |
| `Ctrl++` / `Ctrl+-` | Zoom in/out | Per-tab zoom with persistence |
| `Ctrl+0` | Reset zoom | Back to 100% |
| `Ctrl+F` | Find in page | GTK search bar overlay |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next/previous tab | libadwaita tab switching |
| `Ctrl+1-8` | Jump to tab N | Direct tab navigation |
| `Ctrl+9` | Jump to last tab | Always goes to rightmost tab |
| `Alt+Left/Right` | Back/forward | Navigation history |
| `Ctrl+R` / `F5` | Reload | Standard reload |
| `Ctrl+Shift+R` | Hard reload | Clear cache for this page |
| `Ctrl+D` | Add bookmark | Star icon animation |
| `Ctrl+Shift+D` | Bookmark all tabs | Open bookmark folder dialog |
| `Ctrl+J` | Open downloads | Show download manager |
| `Ctrl+H` | Open history | Show history view |
| `Esc` | Stop loading | Also exit fullscreen |

**Focus Handling Strategy**:
- Global shortcuts (Ctrl+T, Ctrl+W) registered at window level via `gtk4::ShortcutController`
- WebView content shortcuts intercepted via WebKit and forwarded to chrome when needed
- Careful handling of text input focus (don't steal from address bar when typing)

### 2. Download Manager

Native download UI with WebKit integration:

**Features**:
- Intercept downloads via `WebContext::download_started` signal
- Progress tracking with `Download::received-data` signal
- Pause/resume capability (HTTP range requests)
- Speed display with moving average
- Open containing folder button
- "Always open files of this type" checkbox
- Download history persistence (SQLite)
- Speed throttling option (for bandwidth management)

**UI Components**:
- Download progress bar in bottom toolbar (Chrome-style)
- Dedicated download manager window (Ctrl+J)
- Download item context menu: Pause, Cancel, Show in folder, Copy link

**Database Schema**:
```sql
CREATE TABLE downloads (
    id INTEGER PRIMARY KEY,
    url TEXT NOT NULL,
    filename TEXT NOT NULL,
    path TEXT NOT NULL,
    total_size INTEGER,
    received_size INTEGER,
    status TEXT NOT NULL, -- pending, downloading, paused, completed, failed, cancelled
    start_time INTEGER NOT NULL,
    end_time INTEGER,
    mime_type TEXT
);
```

### 3. Bookmarks System

Star-in-address-bar Chrome-style bookmarks:

**Features**:
- Quick bookmark: Click star in address bar (toggle filled/unfilled)
- Bookmark folders with drag-and-drop reordering
- Import/export (Netscape HTML format compatibility)
- Favicon display in bookmark list
- Smart folders (recent, most visited)
- Bookmark bar (optional, toggleable)

**UI Components**:
- Star button in address bar (updates based on current URL)
- Bookmark manager window (Ctrl+Shift+O)
- "Add bookmark" dialog (Ctrl+D) with folder selection
- Bookmark bar below address bar (if enabled)

**Database Schema**:
```sql
CREATE TABLE bookmarks (
    id INTEGER PRIMARY KEY,
    url TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    folder_id INTEGER REFERENCES bookmark_folders(id),
    position INTEGER NOT NULL, -- for ordering within folder
    date_added INTEGER NOT NULL,
    favicon_url TEXT
);

CREATE TABLE bookmark_folders (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    parent_id INTEGER REFERENCES bookmark_folders(id), -- for nested folders
    position INTEGER NOT NULL,
    date_added INTEGER NOT NULL
);
```

### 4. History Management

Full browser history with search:

**Features**:
- Complete visit history with timestamps
- Search history by URL or title
- Clear browsing data by time range (last hour, day, week, all)
- History suggestions in address bar (typeahead)
- Recently closed tabs list (persisted for session restore)

**UI Components**:
- History page (Ctrl+H) with date-grouped list
- Address bar dropdown with history suggestions
- "Clear browsing data" dialog with selective clearing

**Database Schema**:
```sql
CREATE TABLE history (
    id INTEGER PRIMARY KEY,
    url TEXT NOT NULL,
    title TEXT,
    visit_time INTEGER NOT NULL,
    visit_count INTEGER DEFAULT 1,
    -- For calculating typed/bookmark/link transitions
    transition_type TEXT
);

CREATE INDEX idx_history_time ON history(visit_time);
CREATE INDEX idx_history_url ON history(url);
```

### 5. Context Menu

Right-click context menus for different content types:

**Link Context Menu**:
- Open link in new tab
- Open link in new window
- Copy link address
- Save link as...
- Inspect element

**Image Context Menu**:
- Open image in new tab
- Save image as...
- Copy image
- Copy image address
- Inspect element

**Text Selection Context Menu**:
- Copy
- Search with [default search engine]
- Inspect element

**Page Context Menu**:
- Back
- Forward
- Reload
- Save as...
- Print...
- Inspect

**Implementation**: WebKit's `context-menu` signal with custom `ContextMenuItem` injection.

---

## Part B: Performance Optimization

### 1. WebKit Process Model Configuration

**Critical for stability and security**:

```rust
// WebKitContext::new() - enhanced configuration
pub fn new() -> anyhow::Result<Self> {
    // REQUIREMENT: Install uidmap for sandbox to work
    // sudo apt install uidmap
    // Without this, web process crashes immediately

    // Enable multi-process mode
    // Each tab gets its own process (isolation)
    std::env::set_var("WEBKIT_FORCE_SANDBOX", "1");

    let inner = WkContext::default()
        .ok_or_else(|| anyhow::anyhow!("failed to create WebKitGTK WebContext"))?;

    // Multi-process model: Each tab in separate process
    inner.set_process_model(webkit6::ProcessModel::MultipleSecondaryWebProcesses);

    // Limit total web processes to prevent memory explosion
    // Trading sites with many tabs can overwhelm without this
    inner.set_max_web_process_count(4);

    // Process swap on cross-site navigation (security + memory)
    inner.set_process_swap_on_cross_site_navigation_enabled(true);

    // Web process termination monitoring
    inner.connect_web_process_terminated(|_, reason| {
        match reason {
            webkit6::WebProcessTerminationReason::ExceededMemoryLimit => {
                tracing::error!("Web process OOM - consider throttling or increasing limits");
            }
            webkit6::WebProcessTerminationReason::Crashed => {
                tracing::error!("Web process crashed - auto-reload recommended");
            }
            _ => {}
        }
    });

    Ok(Self { inner, ... })
}
```

### 2. Cache & Network Optimization

```rust
// Network session configuration
if let Some(ns) = webkit6::NetworkSession::default() {
    // Disk cache location
    let cache_dir = dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("the_browser/webkit-cache");
    ns.set_cache_directory(Some(&cache_dir));

    // 512MB HTTP cache - critical for trading API responses
    ns.set_http_cache_size(512 * 1024 * 1024);

    // HTTP/2 and connection pooling
    ns.set_http_cache_mode(webkit6::CacheModel::WebBrowser);

    // ITLS - certificate handling
    if let Some(tls) = ns.tls_errors_policy() {
        // Production: Use strict policy
        // Dev: May need permissive for self-signed certs
    }

    // Website data management
    if let Some(wdm) = ns.website_data_manager() {
        wdm.set_favicons_enabled(true);

        // IndexedDB for offline apps
        wdm.set_indexeddb_directory(Some(&cache_dir.join("indexeddb")));

        // LocalStorage
        wdm.set_local_storage_directory(Some(&cache_dir.join("local-storage")));
    }
}

// Web context cache model
inner.set_cache_model(webkit6::CacheModel::WebBrowser);
```

### 3. Memory Pressure Management

**Tab Suspension System**:

```rust
pub struct MemoryManager {
    suspended_tabs: HashMap<TabId, SuspendedTabState>,
    memory_threshold_critical: usize, // 500MB available
    memory_threshold_moderate: usize, // 1GB available
    last_check: Instant,
    check_interval: Duration, // 30 seconds
}

pub struct SuspendedTabState {
    url: String,
    scroll_position: (f64, f64),
    timestamp: Instant,
    favicon: Option<gdk::Texture>,
    thumbnail: Option<gdk::Texture>, // Visual preview while suspended
}

impl MemoryManager {
    pub fn check_memory_pressure(&self) -> MemoryPressure {
        // Read /proc/meminfo on Linux
        if let Ok(mem_info) = sys_info::mem_info() {
            let available_mb = (mem_info.avail * 1024) / (1024 * 1024);

            if available_mb < 500 {
                MemoryPressure::Critical
            } else if available_mb < 1024 {
                MemoryPressure::Moderate
            } else {
                MemoryPressure::Normal
            }
        } else {
            MemoryPressure::Unknown
        }
    }

    pub fn suspend_inactive_tabs(&mut self, tab_view: &adw::TabView) {
        // Suspend tabs not viewed in > 5 minutes
        let now = Instant::now();
        let threshold = Duration::from_secs(300);

        for tab in self.tabs.iter() {
            if now.duration_since(tab.last_active) > threshold {
                self.suspend_tab(tab.id);
            }
        }
    }

    fn suspend_tab(&mut self, tab_id: TabId) {
        // WebKit suspension strategy:
        // 1. Stop all JS execution (window.stop())
        // 2. Release memory pressure via WebKit API if available
        // 3. Unmap WebView widget (reduces GPU memory)
        // 4. Keep tab in memory but "frozen"

        if let Some(tab) = self.tabs.get(&tab_id) {
            // Execute window.stop() to halt JS
            tab.webview.evaluate_javascript(
                "window.stop(); document.freeze && document.freeze();",
                None, None, None::<&gio::Cancellable>,
                |_| {}
            );

            // Store state for restoration
            self.suspended_tabs.insert(tab_id, SuspendedTabState {
                url: tab.url.clone(),
                scroll_position: tab.scroll_position,
                timestamp: Instant::now(),
                favicon: tab.favicon.clone(),
                thumbnail: self.capture_thumbnail(tab),
            });

            // Unmap to reduce GPU memory
            tab.webview.set_visible(false);
        }
    }

    pub fn resume_tab(&mut self, tab_id: TabId) {
        if let Some(state) = self.suspended_tabs.remove(&tab_id) {
            if let Some(tab) = self.tabs.get(&tab_id) {
                tab.webview.set_visible(true);
                tab.webview.load_uri(&state.url);
                // Restore scroll position after load completes
            }
        }
    }
}
```

### 4. Trading Site Optimizations

**Specific optimizations for data-heavy trading platforms**:

```rust
// Trading site detection
fn is_trading_site(url: &str) -> bool {
    let trading_domains = [
        "tradingview.com",
        "bloomberg.com",
        "thinkorswim.com",
        "tdameritrade.com",
        "interactivebrokers.com",
        "schwab.com",
        "etrade.com",
        "robinhood.com",
        "coinbase.com",
        "binance.com",
        "ftx.com",
        "kucoin.com",
    ];

    trading_domains.iter().any(|d| url.contains(d))
}

// Performance-focused user scripts for trading sites
fn inject_trading_optimizations(webview: &WebView) {
    // Throttle chart updates to 60fps max
    let throttle_script = r#"
        (function() {
            'use strict';

            // Throttle requestAnimationFrame for chart libraries
            if (window.TradingView || window.tvWidget || window.Chart) {
                const originalRAF = window.requestAnimationFrame;
                let lastTime = 0;
                const minInterval = 16; // ~60fps max

                window.requestAnimationFrame = function(callback) {
                    const now = performance.now();
                    const delta = now - lastTime;

                    if (delta < minInterval) {
                        // Delay to next frame
                        return setTimeout(() => {
                            lastTime = performance.now();
                            callback(lastTime);
                        }, minInterval - delta);
                    }

                    lastTime = now;
                    return originalRAF(callback);
                };
            }

            // Disable CSS animations for data tables
            if (document.querySelector('.data-table, .ag-root-wrapper, .react-grid-Container')) {
                const style = document.createElement('style');
                style.textContent = `
                    *, *::before, *::after {
                        animation-duration: 0s !important;
                        animation-delay: 0s !important;
                        transition-duration: 0s !important;
                    }
                `;
                document.head.appendChild(style);
            }

            // Intercept heavy WebSocket message handlers
            const OriginalWebSocket = window.WebSocket;
            window.WebSocket = function(...args) {
                const ws = new OriginalWebSocket(...args);

                // Batch message processing
                let messageBuffer = [];
                let processingScheduled = false;

                const originalOnMessage = ws.onmessage;
                ws.onmessage = function(event) {
                    messageBuffer.push(event.data);

                    if (!processingScheduled) {
                        processingScheduled = true;
                        requestAnimationFrame(() => {
                            const messages = messageBuffer.splice(0);
                            processingScheduled = false;

                            // Process batch
                            messages.forEach(msg => {
                                if (originalOnMessage) {
                                    originalOnMessage.call(ws, {data: msg});
                                }
                            });
                        });
                    }
                };

                return ws;
            };
        })();
    "#;

    webview.add_user_script(
        throttle_script,
        UserContentInjectedFrames::TopFrame,
        UserScriptInjectionTime::Start,
        &[],
        &[]
    );
}
```

**WebView Settings for Trading Sites**:

```rust
// In WebKitHandle::new() - after creating webview
if let Some(settings) = WebViewExt::settings(&webview) {
    // Already enabled but ensure WebGL for charts
    settings.set_enable_webgl(true);

    // Enable smooth scrolling (user experience)
    settings.set_enable_smooth_scrolling(true);

    // Page cache keeps rendered pages in memory
    // Makes back/forward instant
    settings.set_enable_page_cache(true);

    // JavaScript is required for all trading sites
    settings.set_enable_javascript(true);

    // Disable Java applets (deprecated, security risk)
    settings.set_enable_java(false);

    // Media settings for news/earnings calls
    settings.set_enable_media_stream(true);
    settings.set_enable_mediasource(true);

    // Site-specific quirks (needed for some brokerages)
    settings.set_enable_site_specific_quirks(true);
}

// Inject trading optimizations for relevant sites
webview.connect_load_changed(move |wv, event| {
    if let LoadEvent::Committed = event {
        if let Some(uri) = wv.uri() {
            if is_trading_site(&uri) {
                inject_trading_optimizations(wv);
            }
        }
    }
});
```

### 5. WebSocket Frame Batching

High-frequency trading data optimization:

```rust
pub struct WsFrameBuffer {
    frames: Vec<WsFrame>,
    last_flush: Instant,
    buffer_duration: Duration, // 50ms batch window
    max_buffer_size: usize,    // 100 frames max
}

impl WsFrameBuffer {
    pub fn new() -> Self {
        Self {
            frames: Vec::with_capacity(100),
            last_flush: Instant::now(),
            buffer_duration: Duration::from_millis(50),
            max_buffer_size: 100,
        }
    }

    pub fn push(&mut self, frame: WsFrame) -> Option<Vec<WsFrame>> {
        self.frames.push(frame);

        let should_flush = self.last_flush.elapsed() > self.buffer_duration
            || self.frames.len() >= self.max_buffer_size;

        if should_flush {
            let batch = std::mem::take(&mut self.frames);
            self.frames.reserve(self.max_buffer_size);
            self.last_flush = Instant::now();
            Some(batch)
        } else {
            None
        }
    }
}

// In pipeline_loop
CapturedEvent::Ws(frame) => {
    if let Some(batch) = ws_buffer.push(frame) {
        // Process batch together (better cache locality)
        for frame in batch {
            session_mgr.process_ws(&frame, &db).await?;
        }
    }
}
```

**Benefits for Trading Sites**:
- TradingView, Bloomberg Terminal send 60+ updates/second during market hours
- Batching reduces database writes from 60/sec to 20/sec
- Improves GTK main thread responsiveness
- Better SQLite WAL performance with fewer transactions

### 6. Hardware Acceleration Tuning

```rust
// Already enabled, but add monitoring
settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Always);

// Check for GPU process crashes
context.connect_web_process_terminated(|context, reason| {
    if reason == webkit6::WebProcessTerminationReason::Crashed {
        tracing::warn!("GPU/web process crashed - checking if GPU-related");

        // Optionally disable hardware acceleration for this site
        // and reload
    }
});

// Environment variables for GPU debugging (if needed)
// WEBKIT_DISABLE_DMABUF_RENDERER=1 - if Wayland issues
// WEBKIT_FORCE_COMPOSITING_MODE=opengl - Force OpenGL backend
```

**GPU Memory Management**:
- WebKit's GPU process handles all WebGL and accelerated 2D canvas
- Heavy trading charts (TradingView, ChartIQ) allocate significant GPU memory
- Monitor GPU memory with `nvidia-smi` (NVIDIA) or `radeontop` (AMD)
- Consider GPU process restart if memory > 1GB

**Troubleshooting GPU Issues**:
```bash
# Force software rendering (fallback if GPU crashes)
export WEBKIT_DISABLE_DMABUF_RENDERER=1
export WEBKIT_FORCE_COMPOSITING_MODE=software

# Enable WebKit debug logging
export WEBKIT_DEBUG=all
```

**DMA-Buf Issues on Wayland**:
- Some NVIDIA drivers have issues with DMA-Buf
- Symptom: Black window or GPU process crash
- Fix: Set `WEBKIT_DISABLE_DMABUF_RENDERER=1` before launch

### 7. Sandboxing (Security Critical)

**Requirement**: Install `uidmap` package for proper sandboxing:

```bash
# Ubuntu/Debian
sudo apt install uidmap

# Verify
newuidmap --help
newgidmap --help
```

**WebKit Sandbox**:
- Uses bubblewrap (bwrap) for process isolation
- Renderer processes cannot access filesystem directly
- Network access goes through WebKit network process
- GPU process is isolated

**Current Issue**: The env var `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS` is set as fallback. **This must be removed** for production after uidmap is installed.

**Sandbox Configuration**:

```rust
// In WebKitContext::new() - proper sandbox setup
pub fn new() -> anyhow::Result<Self> {
    // CRITICAL: uidmap must be installed or web process crashes
    // sudo apt install uidmap

    // Only disable if uidmap is NOT installed (fallback)
    if std::env::var("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS").is_err() {
        // Check if newuidmap/newgidmap exist
        let has_uidmap = std::process::Command::new("which")
            .arg("newuidmap")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);

        if !has_uidmap {
            tracing::warn!("uidmap not installed - disabling WebKit sandbox");
            std::env::set_var("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS", "1");
        }
    }

    let inner = WkContext::default()
        .ok_or_else(|| anyhow::anyhow!("failed to create WebKitGTK WebContext"))?;

    // Multi-process model for isolation
    inner.set_process_model(webkit6::ProcessModel::MultipleSecondaryWebProcesses);

    // Limit web processes (each tab can spawn a process)
    // Trading sites with many tabs need this limit
    inner.set_max_web_process_count(4);

    // Process swap on cross-site navigation (security + memory)
    inner.set_process_swap_on_cross_site_navigation_enabled(true);

    // Monitor process termination
    inner.connect_web_process_terminated(|_ctx, reason| {
        match reason {
            webkit6::WebProcessTerminationReason::ExceededMemoryLimit => {
                tracing::error!("Web process OOM - consider throttling or increasing limits");
            }
            webkit6::WebProcessTerminationReason::Crashed => {
                tracing::error!("Web process crashed - auto-reload recommended");
            }
            _ => {}
        }
    });

    Ok(Self { inner, ... })
}
```

**Process Isolation Benefits**:
- Renderer crash doesn't bring down entire browser
- XSS in one tab cannot access another tab's data
- Memory leak in one process doesn't affect others
- GPU crashes are isolated

**Trade-offs**:
- Higher memory usage (each process has overhead)
- More complex debugging
- Requires inter-process communication for shared state

---

## Implementation Order

### Week 1: Stability Foundation (Critical)
1. **Verify uidmap installed and re-enable sandbox**
   - Check `newuidmap` binary exists
   - Remove `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS` fallback
   - Test with `ps aux | grep bwrap` to verify sandbox active

2. **Implement multi-process configuration** (`MultipleSecondaryWebProcesses`)
   - Set max web processes to 4
   - Enable process swap on cross-site navigation
   - Add crash monitoring signal handler

3. **Add web process crash monitoring** (auto-reload crashed tabs)
   - Listen to `web-process-terminated` signal
   - Implement auto-reload with backoff
   - Show crash indicator in tab

4. **Tune cache sizes** to 512MB+
   - Configure HTTP cache directory
   - Set cache size based on available disk
   - Enable favicons and IndexedDB

**Deliverable**: Browser runs with full sandbox, survives renderer crashes, trading sites load without freezing

### Week 2: Keyboard & Basic UX
5. **Global keyboard shortcuts** (Ctrl+T, Ctrl+W, Ctrl+Tab, etc.)
6. **Address bar focus management** (Ctrl+L, search suggestions)
7. **Zoom controls** (Ctrl++, Ctrl+-, Ctrl+0) with persistence
8. **Find in page** (Ctrl+F) with GTK search overlay

### Week 3: Memory Management
9. **Implement tab suspension** after 5min inactivity
10. **Add memory pressure monitoring** (`/proc/meminfo`)
11. **Create trading site detection** and throttling injection
12. **WebSocket frame batching** for high-frequency updates

### Week 4: Downloads & Bookmarks
13. **Download interception** and progress UI
14. **Bookmark star button** in address bar
15. **Basic bookmark manager** (add, delete, folders)
16. **Download manager window** (Ctrl+J)

### Week 5: History & Polish
17. **History tracking** and search
18. **Context menus** (link, image, text, page)
19. **History manager** (Ctrl+H)
20. **Clear browsing data** dialog

### Week 6: Performance Hardening
21. **Network request prioritization** (API calls over images)
22. **Process memory limits** enforcement
23. **Graceful OOM handling** (tab killing priority)
24. **Performance regression testing** on trading sites

---

## Testing Checklist

**Performance**:
- [ ] TradingView loads without UI freezing
- [ ] Bloomberg terminal responsive during market hours
- [ ] Interactive Brokers WebTrader charts update smoothly
- [ ] 20+ tabs open without OOM
- [ ] Tab switch < 100ms
- [ ] Page load time within 20% of Chrome
- [ ] WebSocket frame batching reduces CPU usage (check `top`)
- [ ] Chart animations throttled to 60fps (DevTools Performance tab)

**Memory**:
- [ ] Memory usage stable over 24 hours
- [ ] Inactive tabs suspended after 5 minutes
- [ ] OOM triggers tab suspension not crash
- [ ] GPU memory released on tab close
- [ ] `/proc/[pid]/smaps_rollup` shows reasonable WebKit process sizes (<500MB each)
- [ ] Memory pressure detection works (test with `stress` tool)

**UX**:
- [ ] All Chrome shortcuts work as expected
- [ ] Download progress visible and accurate
- [ ] Bookmarks sync to disk immediately
- [ ] History searchable
- [ ] Context menus appear and function correctly
- [ ] Zoom level persists per site
- [ ] Find in page highlights all matches
- [ ] Address bar suggestions work

**Security**:
- [ ] Sandbox active (check `ps aux | grep bwrap`)
- [ ] Renderer crash doesn't kill browser
- [ ] File access restricted to user data dir
- [ ] Process isolation verified (each tab has different PID)
- [ ] GPU process runs as separate user (check `ps aux` output)

**Trading Sites**:
- [ ] TradingView: Chart pans and zooms smoothly
- [ ] TradingView: DOM updates don't freeze UI
- [ ] Bloomberg: Terminal loads without errors
- [ ] Interactive Brokers: Order entry forms responsive
- [ ] WebSocket connections remain stable (>1 hour)
- [ ] Real-time data updates don't lag >500ms

---

## Notes

- **uidmap is critical** - Without it, WebKit either crashes or runs unsandboxed
- **Multi-process trades memory for stability** - Each tab uses more RAM but isolated crashes
- **Trading sites need special handling** - Their JS is extremely aggressive
- **Monitor `/proc/[pid]/status`** for WebKit process memory during development
- **Use `RUST_LOG=trace`** to see WebKit network debug output

## Monitoring Tools

**Process Monitoring**:
```bash
# Watch WebKit processes
watch -n 1 'ps aux | grep -E "(WebKit|bwrap)" | grep -v grep'

# Memory per process
for pid in $(pgrep -f WebKit); do echo "PID $pid:"; cat /proc/$pid/status | grep -E "VmRSS|VmSize"; done
```

**GPU Monitoring**:
```bash
# NVIDIA
watch -n 1 nvidia-smi

# AMD
sudo radeontop -d - | grep "memory"

# Intel
sudo intel_gpu_top
```

**Network Monitoring**:
```bash
# See WebKit network connections
ss -tunap | grep WebKit

# Monitor WebSocket traffic (requires tcpdump)
sudo tcpdump -i lo port 8080 -A | grep -E "(WebSocket|trading)"
```

**Performance Profiling**:
```bash
# Profile GTK main thread
perf top -p $(pgrep -f the_browser)

# Check for main thread stalls
RUST_LOG=trace cargo run 2>&1 | grep -E "(stall|slow)"
```

---

## Debugging & Monitoring Tools

### Real-time Process Monitoring

```bash
# Watch WebKit processes
watch -n 1 'ps aux | grep -E "(WebKit|bwrap)" | grep -v grep'

# Monitor memory per process
ps -o pid,rss,comm -p $(pgrep -f WebKit)

# Check GPU process memory (NVIDIA)
nvidia-smi pmon -s um -o T
```

### Memory Pressure Testing

```bash
# Simulate low memory condition
stress-ng --vm 4 --vm-bytes 80% --timeout 60s

# Check if tab suspension triggers
grep -i "suspend\|oom" ~/.local/share/the_browser/logs/
```

### WebKit Debug Output

```bash
# Enable WebKit network logging
export WEBKIT_DEBUG="Network,ResourceLoad"

# Full WebKit debug (very verbose)
export WEBKIT_DEBUG="all"

# GTK debug for focus issues
export GTK_DEBUG=interactive
```

### Performance Profiling

```bash
# Profile with perf
perf record -g ./target/release/the_browser
perf report

# Memory profiling with heaptrack
heaptrack ./target/release/the_browser

# GTK inspector (like Chrome DevTools for GTK)
GTK_DEBUG=interactive-inspector ./target/release/the_browser
```

### Trading Site Specific Tests

```bash
# Load TradingView with CPU profiling
# Open: https://www.tradingview.com/chart/
# Expected: < 30% CPU, < 500MB RAM per tab

# Test Bloomberg Terminal
# Open: https://www.bloomberg.com/professional/terminal/
# Expected: WebSocket connections stable, no frame drops
```

## Known Issues & Workarounds

| Issue | Symptoms | Workaround |
|-------|----------|------------|
| **uidmap missing** | Web process crashes immediately | `sudo apt install uidmap` |
| **DMA-Buf on NVIDIA** | Black window on Wayland | `WEBKIT_DISABLE_DMABUF_RENDERER=1` |
| **GPU process OOM** | Tabs show "Aw snap" error | Reduce max_web_process_count |
| **Trading site lag** | Charts freeze during high activity | Enable frame batching, throttle RAF |
| **Memory leak** | RAM grows indefinitely | Enable tab suspension, check for JS leaks |

---

## Resources

- **WebKitGTK Docs**: https://webkitgtk.org/reference/webkit2gtk/stable/
- **GTK4 Shortcuts**: https://docs.gtk.org/gtk4/class.ShortcutController.html
- **bubblewrap sandbox**: https://github.com/containers/bubblewrap
- **Memory pressure**: https://www.kernel.org/doc/html/latest/filesystems/proc.html

---

*Document Version: 1.1*
*Last Updated: 2026-03-30*
