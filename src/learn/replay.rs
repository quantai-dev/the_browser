//! API Replay functionality — fire reconstructed API calls and display results.
//!
//! Uses reqwest to replay captured HTTP requests with cookies from WebKit's
//! CookieManager for authenticated requests.

use std::collections::HashMap;
use anyhow::Result;
use reqwest::Client;

use crate::storage::models::EndpointRow;

/// Replay result containing response data.
#[derive(Debug, Clone)]
pub struct ReplayResult {
    pub status:      u16,
    pub headers:     HashMap<String, String>,
    pub body:        String,
    pub latency_ms:  u64,
    pub success:     bool,
}

/// Replay error types.
#[derive(Debug, Clone)]
pub enum ReplayError {
    Network(String),
    Timeout,
    InvalidUrl(String),
    NoCookies,
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReplayError::Network(e) => write!(f, "Network error: {}", e),
            ReplayError::Timeout => write!(f, "Request timeout"),
            ReplayError::InvalidUrl(u) => write!(f, "Invalid URL: {}", u),
            ReplayError::NoCookies => write!(f, "No cookies available"),
        }
    }
}

impl std::error::Error for ReplayError {}

/// Construct a full URL from an endpoint pattern and the current domain.
pub fn build_url(domain: &str, pattern: &str) -> String {
    // Replace template parameters with example values
    let path = pattern
        .replace("{id}", "1")
        .replace("{uuid}", "550e8400-e29b-41d4-a716-446655440000")
        .replace("{hash}", "a94a8fe5ccb19ba61c4c0873d391e987982fbbd3")
        .replace("{var}", "example");

    format!("https://{}{}", domain, path)
}

/// Replay an HTTP request for the given endpoint.
pub async fn replay_endpoint(
    endpoint: &EndpointRow,
    domain:   &str,
    cookies:  Option<&str>,
) -> Result<ReplayResult, ReplayError> {
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| ReplayError::Network(e.to_string()))?;

    let url = build_url(domain, &endpoint.pattern);

    let t0 = std::time::Instant::now();

    // Build request based on method
    let result = match endpoint.method.as_str() {
        "GET" => {
            let mut req = client.get(&url);
            if let Some(c) = cookies {
                req = req.header("Cookie", c);
            }
            req.send().await
        }
        "POST" => {
            let mut req = client.post(&url);
            if let Some(c) = cookies {
                req = req.header("Cookie", c);
            }
            // Add empty JSON body for POST
            req = req.header("Content-Type", "application/json")
                .body("{}");
            req.send().await
        }
        "PUT" => {
            let mut req = client.put(&url);
            if let Some(c) = cookies {
                req = req.header("Cookie", c);
            }
            req = req.header("Content-Type", "application/json")
                .body("{}");
            req.send().await
        }
        "PATCH" => {
            let mut req = client.patch(&url);
            if let Some(c) = cookies {
                req = req.header("Cookie", c);
            }
            req = req.header("Content-Type", "application/json")
                .body("{}");
            req.send().await
        }
        "DELETE" => {
            let mut req = client.delete(&url);
            if let Some(c) = cookies {
                req = req.header("Cookie", c);
            }
            req.send().await
        }
        _ => {
            return Err(ReplayError::Network(
                format!("Unsupported method: {}", endpoint.method)
            ));
        }
    };

    let response = match result {
        Ok(r) => r,
        Err(e) if e.is_timeout() => return Err(ReplayError::Timeout),
        Err(e) => return Err(ReplayError::Network(e.to_string())),
    };

    let status = response.status().as_u16();
    let headers: HashMap<String, String> = response
        .headers()
        .iter()
        .filter_map(|(k, v)| {
            v.to_str().ok().map(|s| (k.to_string(), s.to_string()))
        })
        .collect();

    let body = response.text().await
        .unwrap_or_else(|_| "[binary body]".to_string());

    let latency_ms = t0.elapsed().as_millis() as u64;

    Ok(ReplayResult {
        status,
        headers,
        body,
        latency_ms,
        success: status >= 200 && status < 300,
    })
}

/// Format a replay result for display.
pub fn format_result(result: &ReplayResult) -> String {
    let status_color = if result.success { "#49CC90" } else { "#F93E3E" };
    let body_preview = if result.body.len() > 500 {
        format!("{}... ({} chars)", &result.body[..500], result.body.len())
    } else {
        result.body.clone()
    };

    format!(
        "Status: <span foreground='{}'>{} {} {}</span>\n\
         Latency: {}ms\n\
         \n\
         Response:\n{}",
        status_color,
        result.status,
        if result.success { "✓" } else { "✗" },
        if result.success { "OK" } else { "Failed" },
        result.latency_ms,
        body_preview
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_url_replaces_templates() {
        assert_eq!(
            build_url("api.example.com", "/users/{id}"),
            "https://api.example.com/users/1"
        );
        assert_eq!(
            build_url("api.example.com", "/items/{uuid}"),
            "https://api.example.com/items/550e8400-e29b-41d4-a716-446655440000"
        );
    }

    #[test]
    fn build_url_preserves_static_paths() {
        assert_eq!(
            build_url("api.example.com", "/api/v1/users"),
            "https://api.example.com/api/v1/users"
        );
    }
}