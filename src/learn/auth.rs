use std::collections::HashMap;

/// Detected authentication mechanism on a request.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AuthType {
    Bearer,
    Basic,
    Cookie,
    Csrf,
    ApiKey,
    None,
}

impl AuthType {
    pub fn as_str(&self) -> &'static str {
        match self {
            AuthType::Bearer => "bearer",
            AuthType::Basic  => "basic",
            AuthType::Cookie => "cookie",
            AuthType::Csrf   => "csrf",
            AuthType::ApiKey => "api_key",
            AuthType::None   => "none",
        }
    }
}

/// Detect all auth mechanisms present in a set of request headers.
/// Returns a comma-separated string suitable for storage (e.g. "bearer,csrf").
pub fn detect_auth(headers: &HashMap<String, String>) -> String {
    let mut found = Vec::new();

    // Normalise header names to lowercase for matching
    let lower: HashMap<String, &String> = headers
        .iter()
        .map(|(k, v)| (k.to_lowercase(), v))
        .collect();

    if let Some(auth) = lower.get("authorization") {
        let auth_lower = auth.to_lowercase();
        if auth_lower.starts_with("bearer ") {
            found.push(AuthType::Bearer);
        } else if auth_lower.starts_with("basic ") {
            found.push(AuthType::Basic);
        }
    }

    if lower.contains_key("cookie") {
        found.push(AuthType::Cookie);
    }

    if lower.contains_key("x-csrf-token")
        || lower.contains_key("x-xsrf-token")
        || lower.contains_key("csrf-token")
    {
        found.push(AuthType::Csrf);
    }

    if lower.contains_key("x-api-key")
        || lower.contains_key("api-key")
        || lower.contains_key("apikey")
    {
        found.push(AuthType::ApiKey);
    }

    if found.is_empty() {
        return AuthType::None.as_str().to_owned();
    }

    found.iter().map(|a| a.as_str()).collect::<Vec<_>>().join(",")
}

/// Returns true if the given auth string (from storage) contains the given type.
#[allow(dead_code)]
pub fn auth_contains(auth_str: &str, ty: &AuthType) -> bool {
    auth_str.split(',').any(|s| s == ty.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn bearer_detected() {
        let result = detect_auth(&h(&[("authorization", "Bearer tok123")]));
        assert!(auth_contains(&result, &AuthType::Bearer));
    }

    #[test]
    fn basic_detected() {
        let result = detect_auth(&h(&[("authorization", "Basic dXNlcjpwYXNz")]));
        assert!(auth_contains(&result, &AuthType::Basic));
    }

    #[test]
    fn cookie_detected() {
        let result = detect_auth(&h(&[("cookie", "session=abc; path=/")]));
        assert!(auth_contains(&result, &AuthType::Cookie));
    }

    #[test]
    fn csrf_detected() {
        let result = detect_auth(&h(&[("x-csrf-token", "tok123")]));
        assert!(auth_contains(&result, &AuthType::Csrf));
    }

    #[test]
    fn xsrf_variant_detected() {
        let result = detect_auth(&h(&[("x-xsrf-token", "tok123")]));
        assert!(auth_contains(&result, &AuthType::Csrf));
    }

    #[test]
    fn api_key_detected() {
        let result = detect_auth(&h(&[("x-api-key", "key_abc")]));
        assert!(auth_contains(&result, &AuthType::ApiKey));
    }

    #[test]
    fn no_auth_returns_none_string() {
        let result = detect_auth(&HashMap::new());
        assert_eq!(result, "none");
    }

    #[test]
    fn cookie_and_csrf_co_occur() {
        let result = detect_auth(&h(&[
            ("cookie",       "session=x"),
            ("x-csrf-token", "tok"),
        ]));
        assert!(auth_contains(&result, &AuthType::Cookie));
        assert!(auth_contains(&result, &AuthType::Csrf));
    }

    #[test]
    fn case_insensitive_authorization() {
        let result = detect_auth(&h(&[("Authorization", "Bearer tok")]));
        assert!(auth_contains(&result, &AuthType::Bearer));

        let result2 = detect_auth(&h(&[("AUTHORIZATION", "Bearer tok")]));
        assert!(auth_contains(&result2, &AuthType::Bearer));
    }
}
