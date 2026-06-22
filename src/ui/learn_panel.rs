//! Learn panel — a collapsible bottom drawer showing captured API endpoints.
//!
//! Built entirely from GTK4 widgets. Shown/hidden via a `gtk4::Revealer`
//! with a slide-up transition so it appears from the bottom edge.

use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, Label, ListBox, ListBoxRow, Orientation, Revealer,
    RevealerTransitionType, ScrolledWindow, Separator,
};

use crate::storage::models::{EndpointRow, WsEndpointRow};

// ── Replay callback type ──────────────────────────────────────────────────

/// Callback type for replay requests — wrapped in Rc for Clone compatibility.
pub type ReplayCallback = std::rc::Rc<dyn Fn(i64)>;

// ── Panel widget ───────────────────────────────────────────────────────────

/// Cloneable handle to the learn panel widgets.
///
/// All fields are GTK4 GObjects — clone just increments the refcount.
#[derive(Clone)]
pub struct LearnPanel {
    /// Wrap in a Revealer for animated show/hide from the bottom.
    pub revealer:         Revealer,
    list_box:             ListBox,
    ws_list_box:          ListBox,
    domain_label:         Label,
    count_label:          Label,
    ws_count_label:       Label,
    /// Optional callback for replay button clicks.
    replay_callback:      Option<ReplayCallback>,
}

impl LearnPanel {
    pub fn new() -> Self {
        // ── Inner container ──────────────────────────────────────────────
        let container = GtkBox::new(Orientation::Vertical, 0);
        // Use CSS min-height instead of set_height_request so the Revealer can
        // collapse the container to zero height when the panel is hidden.
        container.add_css_class("learn-panel-container");

        // Header row
        let header = GtkBox::new(Orientation::Horizontal, 8);
        header.set_margin_start(12);
        header.set_margin_end(12);
        header.set_margin_top(8);
        header.set_margin_bottom(4);

        let title = Label::new(None);
        title.set_markup("<span foreground='#50A0FF' weight='bold'>◉ Learn Mode</span>");

        let domain_label = Label::new(None);
        domain_label.set_halign(gtk4::Align::Start);
        domain_label.set_hexpand(true);

        let count_label = Label::new(None);
        count_label.set_halign(gtk4::Align::End);

        header.append(&title);
        header.append(&domain_label);
        header.append(&count_label);

        let sep = Separator::new(Orientation::Horizontal);

        // Scrollable endpoint list
        let list_box = ListBox::new();
        list_box.set_selection_mode(gtk4::SelectionMode::None);
        list_box.add_css_class("learn-list");

        let scroll = ScrolledWindow::new();
        scroll.set_vexpand(true);
        scroll.set_child(Some(&list_box));

        // WebSocket section header
        let ws_header = GtkBox::new(Orientation::Horizontal, 8);
        ws_header.set_margin_start(12);
        ws_header.set_margin_end(12);
        ws_header.set_margin_top(8);
        ws_header.set_margin_bottom(4);

        let ws_title = Label::new(None);
        ws_title.set_markup("<span foreground='#9CDCFE' weight='bold'>WebSocket</span>");

        let ws_count_label = Label::new(None);
        ws_count_label.set_halign(gtk4::Align::End);
        ws_count_label.set_hexpand(true);

        ws_header.append(&ws_title);
        ws_header.append(&ws_count_label);

        let ws_sep = Separator::new(Orientation::Horizontal);

        // WebSocket list
        let ws_list_box = ListBox::new();
        ws_list_box.set_selection_mode(gtk4::SelectionMode::None);
        ws_list_box.add_css_class("learn-list");

        let ws_scroll = ScrolledWindow::new();
        ws_scroll.set_vexpand(false);
        ws_scroll.set_max_content_height(120);
        ws_scroll.set_child(Some(&ws_list_box));

        container.append(&header);
        container.append(&sep);
        container.append(&scroll);
        container.append(&ws_header);
        container.append(&ws_sep);
        container.append(&ws_scroll);

        // Add a subtle background via CSS
        let css = gtk4::CssProvider::new();
        css.load_from_string(
            "box.learn-panel { background-color: #121212; } \
             .learn-panel-container { min-height: 280px; } \
             .learn-list { background-color: #121212; } \
             .learn-list row { background-color: transparent; padding: 2px 8px; }",
        );
        gtk4::style_context_add_provider_for_display(
            &gtk4::gdk::Display::default().expect("no display"),
            &css,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        container.add_css_class("learn-panel");

        // ── Revealer ─────────────────────────────────────────────────────
        let revealer = Revealer::new();
        revealer.set_transition_type(RevealerTransitionType::SlideUp);
        revealer.set_transition_duration(180);
        revealer.set_reveal_child(false);
        revealer.set_child(Some(&container));

        Self { revealer, list_box, ws_list_box, domain_label, count_label, ws_count_label, replay_callback: None }
    }

    /// Rebuild the endpoint list from a JSON update sent by the pipeline.
    pub fn update_from_json(&self, json: &str, domain: &str) {
        match serde_json::from_str::<Vec<EndpointRow>>(json) {
            Ok(rows) => self.update(&rows, domain),
            Err(e) => tracing::warn!("learn panel json parse error: {}", e),
        }
    }

    fn update(&self, endpoints: &[EndpointRow], domain: &str) {
        let t0 = std::time::Instant::now();
        let n  = endpoints.len();

        // Update header labels
        if domain.is_empty() {
            self.domain_label.set_text("");
        } else {
            self.domain_label.set_markup(&format!(
                "<span foreground='#888888'>— {}</span>",
                glib::markup_escape_text(domain),
            ));
        }
        self.count_label.set_markup(&format!(
            "<span foreground='#666666' size='small'>{} HTTP endpoints</span>",
            endpoints.len(),
        ));

        // Rebuild list
        while let Some(child) = self.list_box.first_child() {
            self.list_box.remove(&child);
        }

        if endpoints.is_empty() {
            let placeholder = Label::new(Some(
                "No endpoints captured yet. Browse a site to start learning.",
            ));
            placeholder.set_halign(gtk4::Align::Start);
            placeholder.set_margin_start(4);
            placeholder.set_margin_top(8);
            placeholder.add_css_class("dim-label");
            self.list_box.append(&placeholder);
            return;
        }

        for ep in endpoints {
            let row = make_endpoint_row(ep, self.replay_callback.as_ref());
            self.list_box.append(&row);
        }

        let elapsed = t0.elapsed();
        if elapsed.as_millis() > 16 {
            tracing::warn!("learn panel rebuild took {elapsed:?} for {n} rows — main thread stall");
        } else {
            tracing::debug!("learn panel rebuild: {n} rows in {elapsed:?}");
        }
    }

    /// Rebuild the WebSocket endpoint list from a JSON update.
    pub fn update_ws_from_json(&self, json: &str) {
        match serde_json::from_str::<Vec<WsEndpointRow>>(json) {
            Ok(rows) => self.update_ws(&rows),
            Err(e) => tracing::warn!("learn panel ws json parse error: {}", e),
        }
    }

    fn update_ws(&self, endpoints: &[WsEndpointRow]) {
        if endpoints.is_empty() {
            return;
        }

        // Add a separator and WebSocket section header
        let sep = Separator::new(Orientation::Horizontal);
        self.list_box.append(&sep);

        let ws_header = Label::new(None);
        ws_header.set_markup(&format!(
            "<span foreground='#50E3C2' weight='bold'>WebSocket Endpoints ({}):</span>",
            endpoints.len()
        ));
        ws_header.set_halign(gtk4::Align::Start);
        ws_header.set_margin_start(4);
        ws_header.set_margin_top(8);
        ws_header.set_margin_bottom(4);
        self.list_box.append(&ws_header);

        for ep in endpoints {
            let row = make_ws_endpoint_row(ep);
            self.list_box.append(&row);
        }
    }
}

impl LearnPanel {
    /// Set the callback for replay button clicks.
    pub fn set_replay_callback(&mut self, callback: ReplayCallback) {
        self.replay_callback = Some(callback);
    }
}

impl Default for LearnPanel {
    fn default() -> Self {
        Self::new()
    }
}

// ── Row builder ────────────────────────────────────────────────────────────

fn make_endpoint_row(ep: &EndpointRow, replay_cb: Option<&ReplayCallback>) -> ListBoxRow {
    let row_box = GtkBox::new(Orientation::Horizontal, 6);
    row_box.set_margin_top(2);
    row_box.set_margin_bottom(2);

    // Method badge
    let method_color = method_color_hex(&ep.method);
    let method_label = Label::new(None);
    method_label.set_markup(&format!(
        "<span foreground='{}' font_family='monospace' size='small' weight='bold'>{}</span>",
        method_color,
        glib::markup_escape_text(&ep.method),
    ));
    method_label.set_width_chars(7);
    method_label.set_xalign(0.5);
    row_box.append(&method_label);

    // Auth badge (optional)
    if let Some((label, color)) = auth_badge(&ep.auth_type) {
        let auth_label = Label::new(None);
        auth_label.set_markup(&format!(
            "<span foreground='{}' size='x-small'>{}</span>",
            color, label,
        ));
        row_box.append(&auth_label);
    }

    // Pattern (expands)
    let pattern_label = Label::new(None);
    pattern_label.set_markup(&format!(
        "<span foreground='#DDDDDD' font_family='monospace' size='small'>{}</span>",
        glib::markup_escape_text(&ep.pattern),
    ));
    pattern_label.set_halign(gtk4::Align::Start);
    pattern_label.set_hexpand(true);
    pattern_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row_box.append(&pattern_label);

    // Observation count (right-aligned)
    let count_label = Label::new(None);
    count_label.set_markup(&format!(
        "<span foreground='#555555' size='small'>×{}</span>",
        ep.obs_count,
    ));
    count_label.set_halign(gtk4::Align::End);
    row_box.append(&count_label);

    // Replay button (if callback provided)
    if let Some(callback) = replay_cb {
        let replay_btn = Button::new();
        replay_btn.set_icon_name("media-playback-start-symbolic");
        replay_btn.set_tooltip_text(Some("Replay this request"));
        replay_btn.add_css_class("flat");
        replay_btn.set_has_frame(false);

        let endpoint_id = ep.id;
        let cb = callback.clone();
        replay_btn.connect_clicked(move |_btn| {
            cb(endpoint_id);
        });

        row_box.append(&replay_btn);
    }

    let list_row = ListBoxRow::new();
    list_row.set_child(Some(&row_box));
    list_row.set_activatable(false);
    list_row
}

fn method_color_hex(method: &str) -> &'static str {
    match method {
        "GET"    => "#61AFEF",
        "POST"   => "#49CC90",
        "PUT"    => "#FCA130",
        "PATCH"  => "#50E3C2",
        "DELETE" => "#F93E3E",
        _        => "#AAAAAA",
    }
}

fn auth_badge(auth: &str) -> Option<(&'static str, &'static str)> {
    if auth.contains("bearer")  { Some(("JWT",     "#BE8CFF")) }
    else if auth.contains("cookie")  { Some(("Cookie",  "#FFC864")) }
    else if auth.contains("api_key") { Some(("API Key", "#64DCA0")) }
    else if auth == "none"           { None }
    else                             { Some(("Auth",    "#AAAAAA")) }
}

fn make_ws_endpoint_row(ep: &WsEndpointRow) -> ListBoxRow {
    let row_box = GtkBox::new(Orientation::Horizontal, 6);
    row_box.set_margin_top(2);
    row_box.set_margin_bottom(2);

    // Direction badge
    let direction_color = if ep.direction == "incoming" { "#50E3C2" } else { "#FCA130" };
    let direction_label = Label::new(None);
    direction_label.set_markup(&format!(
        "<span foreground='{}' font_family='monospace' size='small' weight='bold'>{:7}</span>",
        direction_color,
        ep.direction.to_uppercase(),
    ));
    direction_label.set_width_chars(8);
    direction_label.set_xalign(0.5);
    row_box.append(&direction_label);

    // Message type badge (if present)
    if let Some(ref msg_type) = ep.msg_type {
        let type_label = Label::new(None);
        type_label.set_markup(&format!(
            "<span foreground='#9CDCFE' size='x-small'>{}</span>",
            glib::markup_escape_text(msg_type),
        ));
        row_box.append(&type_label);
    }

    // URL pattern (expands)
    let url_label = Label::new(None);
    url_label.set_markup(&format!(
        "<span foreground='#DDDDDD' font_family='monospace' size='small'>{}</span>",
        glib::markup_escape_text(&ep.url),
    ));
    url_label.set_halign(gtk4::Align::Start);
    url_label.set_hexpand(true);
    url_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row_box.append(&url_label);

    let list_row = ListBoxRow::new();
    list_row.set_child(Some(&row_box));
    list_row.set_activatable(false);
    list_row
}
