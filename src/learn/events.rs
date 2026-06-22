use std::collections::HashMap;
use serde::{Deserialize, Serialize};

/// Every network event the capture layer can produce.
#[derive(Debug, Clone)]
pub enum CapturedEvent {
    Http(RawHttpRequest),
    Ws(WsFrame),
}

/// A single HTTP request/response pair captured from a WebView.
/// All headers are normalised to lowercase keys.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawHttpRequest {
    pub url:         String,
    pub method:      String,
    /// Request headers (lowercase keys)
    pub req_headers: HashMap<String, String>,
    pub status:      u32,
    /// Response headers (lowercase keys)
    pub res_headers: HashMap<String, String>,
    /// Response body, UTF-8 best-effort
    pub body:        String,
    /// Content-Type of the response (extracted for easy filtering)
    pub content_type: String,
}

impl RawHttpRequest {
    /// Returns true if this request looks like an API call worth processing.
    /// Filters out static assets: CSS, JS, images, fonts, HTML page loads.
    pub fn is_api_candidate(&self) -> bool {
        let ct = self.content_type.to_lowercase();
        if ct.contains("text/css")
            || ct.contains("text/javascript")
            || ct.contains("application/javascript")
            || ct.contains("image/")
            || ct.contains("font/")
            || ct.contains("text/html")
            || ct.contains("application/wasm")
        {
            return false;
        }
        // Only process if the URL path looks like an API endpoint
        // (contains at least one path segment that isn't a file extension)
        let url_lower = self.url.to_lowercase();
        if url_lower.ends_with(".js")
            || url_lower.ends_with(".css")
            || url_lower.ends_with(".png")
            || url_lower.ends_with(".jpg")
            || url_lower.ends_with(".woff2")
            || url_lower.ends_with(".woff")
            || url_lower.ends_with(".ttf")
            || url_lower.ends_with(".svg")
            || url_lower.ends_with(".ico")
            || url_lower.ends_with(".map")
        {
            return false;
        }
        true
    }

    /// Extract domain from the URL.
    pub fn domain(&self) -> Option<String> {
        url::Url::parse(&self.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
    }

    /// Extract the path component from the URL.
    pub fn path(&self) -> String {
        url::Url::parse(&self.url)
            .ok()
            .map(|u| u.path().to_owned())
            .unwrap_or_default()
    }
}

/// A single WebSocket frame, captured from the JS patch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WsFrame {
    pub url:       String,
    pub direction: WsDirection,
    /// None for binary frames (only URL and direction are captured).
    pub data:      Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WsDirection {
    Incoming,
    Outgoing,
}

/// Routing information for UI updates from the Tokio pipeline back to main thread.
#[derive(Debug, Clone)]
pub struct UiUpdate {
    #[allow(dead_code)]
    pub window_id: u32,
    #[allow(dead_code)]
    pub tab_id:    u32,
    /// Pre-serialised JSON payload for the learn panel.
    pub json:      String,
}

/// Parse a JSON string from the WebSocket IPC handler into a CapturedEvent.
pub fn parse_ws_ipc(msg: &str) -> anyhow::Result<CapturedEvent> {
    #[derive(Deserialize)]
    struct WsMsg {
        direction: WsDirection,
        url:       String,
        data:      Option<String>,
    }
    let m: WsMsg = serde_json::from_str(msg)?;
    Ok(CapturedEvent::Ws(WsFrame {
        url:       m.url,
        direction: m.direction,
        data:      m.data,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_req(content_type: &str, url: &str) -> RawHttpRequest {
        RawHttpRequest {
            url:         url.into(),
            method:      "GET".into(),
            req_headers: HashMap::new(),
            status:      200,
            res_headers: HashMap::new(),
            body:        "{}".into(),
            content_type: content_type.into(),
        }
    }

    #[test]
    fn filters_css() {
        assert!(!make_req("text/css", "https://example.com/styles.css").is_api_candidate());
    }

    #[test]
    fn filters_javascript() {
        assert!(!make_req("application/javascript", "https://example.com/app.js").is_api_candidate());
    }

    #[test]
    fn filters_image() {
        assert!(!make_req("image/png", "https://example.com/logo.png").is_api_candidate());
    }

    #[test]
    fn passes_json() {
        assert!(make_req("application/json", "https://api.example.com/users").is_api_candidate());
    }

    #[test]
    fn passes_plain_text_api() {
        assert!(make_req("text/plain", "https://api.example.com/status").is_api_candidate());
    }

    #[test]
    fn domain_extracted() {
        let req = make_req("application/json", "https://api.github.com/users/123");
        assert_eq!(req.domain(), Some("api.github.com".into()));
    }

    #[test]
    fn path_extracted() {
        let req = make_req("application/json", "https://api.github.com/users/123");
        assert_eq!(req.path(), "/users/123");
    }

    #[test]
    fn ws_ipc_parse_valid() {
        let msg = r#"{"direction":"incoming","url":"wss://x.com/ws","data":"{\"type\":\"pong\"}"}"#;
        let ev = parse_ws_ipc(msg).unwrap();
        assert!(matches!(ev, CapturedEvent::Ws(_)));
    }

    #[test]
    fn ws_ipc_parse_invalid_json() {
        assert!(parse_ws_ipc("not json").is_err());
    }
}
