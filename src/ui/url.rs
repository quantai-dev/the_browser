//! URL normalisation for the address bar.

/// Normalise user input from the address bar into a navigable URL.
///
/// Decision order:
///   1. Already has a scheme            → return as-is
///   2. Contains spaces                 → search
///   3. Host is a local address         → `http://` (no TLS on loopback/LAN)
///   4. Host contains a dot             → `https://`
///   5. Anything else                   → search
pub fn normalise(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    // Already has a scheme — pass through untouched.
    for scheme in &["http://", "https://", "file://", "ftp://", "data:", "app://"] {
        if trimmed.starts_with(scheme) {
            return trimmed.to_owned();
        }
    }

    // Spaces → search query.
    if trimmed.contains(' ') {
        return search(trimmed);
    }

    // Extract the host portion: drop path and query, then strip the port.
    let without_path = trimmed.split('/').next().unwrap_or(trimmed);
    let host = without_path.split(':').next().unwrap_or(without_path);

    if is_local_host(host) {
        // Local addresses rarely run TLS — default to http.
        return format!("http://{}", trimmed);
    }

    if host.contains('.') {
        return format!("https://{}", trimmed);
    }

    // No dot, not a recognised local host → search.
    search(trimmed)
}

/// Returns true for hostnames that should be reached with `http://` by default.
/// Covers localhost, all IPv4 addresses, and the IPv6 loopback.
fn is_local_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();

    // Named loopback / common dev aliases
    if matches!(
        lower.as_str(),
        "localhost" | "localhostname" | "broadcasthost"
    ) {
        return true;
    }

    // IPv6 loopback written without brackets (rare in practice, handle anyway)
    if lower == "::1" {
        return true;
    }

    // IPv4: four dot-separated octets — covers 127.x, 192.168.x, 10.x, etc.
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() == 4 && parts.iter().all(|p| p.parse::<u8>().is_ok()) {
        return true;
    }

    false
}

fn search(query: &str) -> String {
    format!("https://google.com/search?q={}", percent_encode(query))
}

fn percent_encode(s: &str) -> String {
    s.chars()
        .flat_map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => {
                vec![c.to_string()]
            }
            ' ' => vec!["+".to_string()],
            other => vec![format!("%{:02X}", other as u32)],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_domain() {
        assert_eq!(normalise("github.com"), "https://github.com");
    }

    #[test]
    fn preserves_https() {
        assert_eq!(normalise("https://github.com/foo"), "https://github.com/foo");
    }

    #[test]
    fn preserves_http() {
        assert_eq!(normalise("http://localhost:3000"), "http://localhost:3000");
    }

    #[test]
    fn preserves_file() {
        assert_eq!(normalise("file:///home/user/index.html"), "file:///home/user/index.html");
    }

    #[test]
    fn localhost_bare() {
        assert_eq!(normalise("localhost"), "http://localhost");
    }

    #[test]
    fn localhost_with_port() {
        assert_eq!(normalise("localhost:3000"), "http://localhost:3000");
    }

    #[test]
    fn localhost_with_port_and_path() {
        assert_eq!(normalise("localhost:8080/api/v1"), "http://localhost:8080/api/v1");
    }

    #[test]
    fn loopback_ip() {
        assert_eq!(normalise("127.0.0.1"), "http://127.0.0.1");
    }

    #[test]
    fn loopback_ip_with_port() {
        assert_eq!(normalise("127.0.0.1:8080"), "http://127.0.0.1:8080");
    }

    #[test]
    fn lan_ip() {
        assert_eq!(normalise("192.168.1.100:3000"), "http://192.168.1.100:3000");
    }

    #[test]
    fn any_ipv4() {
        assert_eq!(normalise("0.0.0.0:5000"), "http://0.0.0.0:5000");
    }

    #[test]
    fn search_query() {
        let result = normalise("rust async programming");
        assert!(result.starts_with("https://google.com/search?q="));
    }

    #[test]
    fn no_dot_is_search() {
        let result = normalise("github");
        assert!(result.starts_with("https://google.com/search?q="));
    }

    #[test]
    fn empty_is_empty() {
        assert_eq!(normalise(""), "");
    }

    #[test]
    fn preserves_app_scheme() {
        assert_eq!(normalise("app://xclock"), "app://xclock");
    }

    #[test]
    fn preserves_app_with_args() {
        assert_eq!(normalise("app://alacritty -e vim"), "app://alacritty -e vim");
    }
}
