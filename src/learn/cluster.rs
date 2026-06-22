use regex::Regex;
use std::sync::OnceLock;

static RE_NUMERIC: OnceLock<Regex> = OnceLock::new();
static RE_UUID:    OnceLock<Regex> = OnceLock::new();
static RE_HASH:    OnceLock<Regex> = OnceLock::new();

fn re_numeric() -> &'static Regex {
    RE_NUMERIC.get_or_init(|| Regex::new(r"^\d+$").unwrap())
}
fn re_uuid() -> &'static Regex {
    RE_UUID.get_or_init(|| {
        Regex::new(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$").unwrap()
    })
}
fn re_hash() -> &'static Regex {
    RE_HASH.get_or_init(|| Regex::new(r"^[0-9a-fA-F]{20,}$").unwrap())
}

/// Classification of a single URL path segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegmentKind {
    /// Literal path segment — kept as-is.
    Static,
    /// Pure numeric (e.g. `123`).
    Id,
    /// UUID v4 format.
    Uuid,
    /// Long hex string (commit hash, token, etc.).
    Hash,
}

/// Classify a single path segment.
pub fn classify_segment(s: &str) -> SegmentKind {
    if re_uuid().is_match(s) {
        return SegmentKind::Uuid;
    }
    if re_hash().is_match(s) {
        return SegmentKind::Hash;
    }
    if re_numeric().is_match(s) {
        return SegmentKind::Id;
    }
    SegmentKind::Static
}

/// Placeholder token for each dynamic segment kind.
fn placeholder(kind: &SegmentKind) -> &'static str {
    match kind {
        SegmentKind::Id     => "{id}",
        SegmentKind::Uuid   => "{uuid}",
        SegmentKind::Hash   => "{hash}",
        SegmentKind::Static => unreachable!(),
    }
}

/// Derive a URL pattern from a single URL.
/// Dynamic segments are replaced with their placeholder.
/// A single observation keeps literal segments — promotion happens in
/// `cluster_urls` when a second observation confirms the position is dynamic.
pub fn cluster_url(url: &str) -> String {
    let path = path_of(url);
    let segments: Vec<&str> = path.split('/').collect();

    let replaced: Vec<String> = segments
        .iter()
        .map(|seg| {
            let kind = classify_segment(seg);
            if kind == SegmentKind::Static {
                (*seg).to_owned()
            } else {
                placeholder(&kind).to_owned()
            }
        })
        .collect();

    replaced.join("/")
}

/// Derive a URL pattern from multiple URLs that share the same structural shape.
///
/// Segments are compared position-by-position. Segments that are dynamic in any
/// URL are replaced with their placeholder. Segments that are static in all URLs
/// and identical are kept. Segments that are static but differ → promoted to `{id}`
/// (rare; generally indicates a slug-like variable that didn't match known patterns).
///
/// Returns the pattern string, or the single-URL pattern if only one URL is provided.
#[allow(dead_code)]
pub fn cluster_urls(urls: &[&str]) -> String {
    if urls.is_empty() {
        return String::new();
    }
    if urls.len() == 1 {
        return cluster_url(urls[0]);
    }

    let paths: Vec<Vec<String>> = urls
        .iter()
        .map(|u| {
            let p = path_of(u);
            p.split('/').map(|s| s.to_owned()).collect()
        })
        .collect();

    // All paths must have the same segment count — if they differ this function
    // should not have been called. Use the first path's length as reference.
    let n = paths[0].len();

    let result: Vec<String> = (0..n)
        .map(|i| {
            let segs: Vec<&str> = paths
                .iter()
                .map(|p| p.get(i).map(|s| s.as_str()).unwrap_or(""))
                .collect();
            merge_segment_column(&segs)
        })
        .collect();

    result.join("/")
}

/// Merge a column of segments (same position, multiple observations) into one token.
#[allow(dead_code)]
fn merge_segment_column(segs: &[&str]) -> String {
    // If any segment is dynamically classified, use its placeholder.
    for seg in segs {
        let kind = classify_segment(seg);
        if kind != SegmentKind::Static {
            return placeholder(&kind).to_owned();
        }
    }
    // All are static. If they're all identical, keep the value.
    let first = segs[0];
    if segs.iter().all(|s| *s == first) {
        return first.to_owned();
    }
    // Static but varying across observations → treat as a generic variable.
    "{var}".to_owned()
}

/// Extract the path component from a URL string.
/// Falls back to the raw string if it isn't a valid absolute URL.
pub fn path_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .map(|u| u.path().to_owned())
        .unwrap_or_else(|| url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── classify_segment ───────────────────────────────────────────────

    #[test]
    fn numeric_is_id() {
        assert_eq!(classify_segment("123"), SegmentKind::Id);
        assert_eq!(classify_segment("0"),   SegmentKind::Id);
        assert_eq!(classify_segment("99999999"), SegmentKind::Id);
    }

    #[test]
    fn uuid_classified() {
        assert_eq!(
            classify_segment("550e8400-e29b-41d4-a716-446655440000"),
            SegmentKind::Uuid
        );
    }

    #[test]
    fn hash_classified() {
        // 40-char hex (git SHA1)
        assert_eq!(
            classify_segment("a94a8fe5ccb19ba61c4c0873d391e987982fbbd3"),
            SegmentKind::Hash
        );
        // 32-char hex (MD5)
        assert_eq!(
            classify_segment("d41d8cd98f00b204e9800998ecf8427e"),
            SegmentKind::Hash
        );
    }

    #[test]
    fn short_hex_not_hash() {
        // Only 8 hex chars — not long enough for hash classification
        assert_eq!(classify_segment("deadbeef"), SegmentKind::Static);
    }

    #[test]
    fn static_words() {
        assert_eq!(classify_segment("users"), SegmentKind::Static);
        assert_eq!(classify_segment("api"),   SegmentKind::Static);
        assert_eq!(classify_segment("v1"),    SegmentKind::Static);
        assert_eq!(classify_segment(""),      SegmentKind::Static);
    }

    // ── cluster_url (single) ───────────────────────────────────────────

    #[test]
    fn single_url_numeric_promoted() {
        assert_eq!(
            cluster_url("https://api.example.com/users/123"),
            "/users/{id}"
        );
    }

    #[test]
    fn single_url_uuid_promoted() {
        assert_eq!(
            cluster_url("https://api.example.com/items/550e8400-e29b-41d4-a716-446655440000"),
            "/items/{uuid}"
        );
    }

    #[test]
    fn single_url_static_kept() {
        assert_eq!(
            cluster_url("https://api.example.com/users"),
            "/users"
        );
    }

    // ── cluster_urls (multiple) ────────────────────────────────────────

    #[test]
    fn two_urls_numeric_merged() {
        assert_eq!(
            cluster_urls(&[
                "https://api.example.com/users/123",
                "https://api.example.com/users/456",
            ]),
            "/users/{id}"
        );
    }

    #[test]
    fn nested_dynamic_segments() {
        assert_eq!(
            cluster_urls(&[
                "https://api.example.com/users/1/posts/10",
                "https://api.example.com/users/2/posts/20",
            ]),
            "/users/{id}/posts/{id}"
        );
    }

    #[test]
    fn identical_static_segments_preserved() {
        assert_eq!(
            cluster_urls(&[
                "https://api.example.com/api/v1/health",
                "https://api.example.com/api/v1/health",
            ]),
            "/api/v1/health"
        );
    }

    #[test]
    fn static_varying_segments_become_var() {
        let result = cluster_urls(&[
            "https://example.com/orgs/acme/repos",
            "https://example.com/orgs/widgets/repos",
        ]);
        assert_eq!(result, "/orgs/{var}/repos");
    }

    #[test]
    fn single_url_passthrough() {
        let url = "https://api.example.com/users/123";
        assert_eq!(cluster_urls(&[url]), cluster_url(url));
    }

    #[test]
    fn empty_slice_returns_empty() {
        assert_eq!(cluster_urls(&[]), "");
    }

    // ── idempotency ────────────────────────────────────────────────────

    #[test]
    fn clustering_is_idempotent() {
        let url = "https://api.example.com/users/123";
        let once  = cluster_urls(&[url]);
        let twice = cluster_urls(&[url, url]);
        assert_eq!(once, twice);
    }

    // ── segment count preservation ─────────────────────────────────────

    #[test]
    fn cluster_url_preserves_segment_count() {
        let url = "https://api.example.com/a/b/c/123";
        let pattern = cluster_url(url);
        let input_count  = "/a/b/c/123".split('/').count();
        let output_count = pattern.split('/').count();
        assert_eq!(input_count, output_count);
    }
}
