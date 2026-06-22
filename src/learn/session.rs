use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};
use anyhow::Result;
use tracing::debug;

use crate::learn::cluster::cluster_url;
use crate::learn::schema::SchemaAccumulator;
use crate::learn::auth::detect_auth;
use crate::learn::events::{RawHttpRequest, WsFrame, WsDirection};
use crate::storage::db::Db;

/// 30-minute inactivity gap before a new session begins.
const SESSION_GAP_SECS: u64 = 30 * 60;

/// In-memory state for a single domain's active session.
struct DomainSession {
    site_id:          i64,
    last_activity:    u64,
    /// endpoint pattern → (endpoint_id, SchemaAccumulator for req, SchemaAccumulator for res)
    endpoints: HashMap<String, EndpointAccum>,
    /// WebSocket URL → WebSocket session
    ws_sockets:       HashMap<String, WsSession>,
}

struct EndpointAccum {
    endpoint_id: i64,
    #[allow(dead_code)]
    req_schema:  SchemaAccumulator,
    res_schema:  SchemaAccumulator,
    /// Raw URLs seen, for re-clustering
    raw_urls:    Vec<String>,
}

/// In-memory state for a WebSocket connection.
struct WsSession {
    /// WebSocket URL pattern (clustered)
    url_pattern:    String,
    /// Message type (extracted from data) → accumulator
    msg_types:      HashMap<Option<String>, WsMsgAccum>,
}

struct WsMsgAccum {
    incoming:       SchemaAccumulator,
    outgoing:       SchemaAccumulator,
    /// Raw messages for re-analysis
    raw_incoming:   Vec<String>,
    raw_outgoing:   Vec<String>,
}

/// Manages active sessions across all domains.
pub struct SessionManager {
    sessions: HashMap<String, DomainSession>,
}

impl SessionManager {
    pub fn new() -> Self {
        Self { sessions: HashMap::new() }
    }

    /// Process a single HTTP request through the pipeline and persist to DB.
    pub async fn process_http(&mut self,
        req: &RawHttpRequest,
        db: &Db
    ) -> Result<Option<String>> {
        let domain = match req.domain() {
            Some(d) => d,
            None    => return Ok(None),
        };

        let now = unix_now();

        // Flush session if the gap has been exceeded
        if let Some(sess) = self.sessions.get(&domain) {
            if now.saturating_sub(sess.last_activity) > SESSION_GAP_SECS {
                self.flush_domain(&domain, db).await?;
                self.sessions.remove(&domain);
            }
        }

        // Ensure site record exists
        if !self.sessions.contains_key(&domain) {
            let site_id = db.upsert_site(&domain, now).await?;
            self.sessions.insert(domain.clone(), DomainSession {
                site_id,
                last_activity: now,
                endpoints:     HashMap::new(),
                ws_sockets:    HashMap::new(),
            });
        }

        let session = self.sessions.get_mut(&domain).unwrap();
        session.last_activity = now;

        let path    = req.path();
        let pattern = derive_pattern(&path, session);
        let auth    = detect_auth(&req.req_headers);
        let method  = req.method.to_uppercase();
        let key     = format!("{} {}", method, pattern);

        // Ensure endpoint record exists
        if !session.endpoints.contains_key(&key) {
            let endpoint_id = db.upsert_endpoint(
                session.site_id, &method, &pattern, &auth, now
            ).await?;
            session.endpoints.insert(key.clone(), EndpointAccum {
                endpoint_id,
                req_schema:  SchemaAccumulator::new(),
                res_schema:  SchemaAccumulator::new(),
                raw_urls:    Vec::new(),
            });
        }

        let accum = session.endpoints.get_mut(&key).unwrap();

        // Accumulate schemas
        if let Ok(body_json) = serde_json::from_str::<serde_json::Value>(&req.body) {
            accum.res_schema.observe(&body_json);
        }
        accum.raw_urls.push(req.url.clone());

        // Write observation to DB
        let res_schema_json = serde_json::to_string(&accum.res_schema).ok();
        db.insert_observation(accum.endpoint_id, now, None, res_schema_json.as_deref(), req.status)
            .await?;

        debug!("captured {} {} → {}", method, path, pattern);
        Ok(Some(domain))
    }

    /// Process a WebSocket frame through the pipeline.
    pub async fn process_ws(&mut self,
        frame: &WsFrame,
        db: &Db
    ) -> Result<Option<String>> {
        // Extract domain from WebSocket URL
        let domain = match url::Url::parse(&frame.url) {
            Ok(u) => u.host_str().map(str::to_owned),
            Err(_) => None,
        };
        let domain = match domain {
            Some(d) => d,
            None => return Ok(None),
        };

        let now = unix_now();

        // Ensure site record exists
        if !self.sessions.contains_key(&domain) {
            let site_id = db.upsert_site(&domain, now).await?;
            self.sessions.insert(domain.clone(), DomainSession {
                site_id,
                last_activity: now,
                endpoints:     HashMap::new(),
                ws_sockets:    HashMap::new(),
            });
        }

        let session = self.sessions.get_mut(&domain).unwrap();
        session.last_activity = now;

        // Cluster the WebSocket URL
        let url_pattern = cluster_url(&frame.url);

        // Get or create WebSocket session
        let ws_session = session.ws_sockets.entry(url_pattern.clone()).or_insert_with(|| WsSession {
            url_pattern: url_pattern.clone(),
            msg_types:   HashMap::new(),
        });

        // Extract message type from JSON data if available
        let msg_type = frame.data.as_ref().and_then(|d| {
            serde_json::from_str::<serde_json::Value>(d).ok()
                .and_then(|v| {
                    let t = v.get("type").or_else(|| v.get("action"))?;
                    t.as_str().map(String::from)
                })
        });

        // Get or create message type accumulator
        let msg_accum = ws_session.msg_types.entry(msg_type.clone()).or_insert_with(|| WsMsgAccum {
            incoming:     SchemaAccumulator::new(),
            outgoing:     SchemaAccumulator::new(),
            raw_incoming: Vec::new(),
            raw_outgoing: Vec::new(),
        });

        // Accumulate schema based on direction
        let direction_str = match frame.direction {
            WsDirection::Incoming => "incoming",
            WsDirection::Outgoing => "outgoing",
        };

        if let Some(ref data) = frame.data {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(data) {
                match frame.direction {
                    WsDirection::Incoming => {
                        msg_accum.incoming.observe(&json);
                        msg_accum.raw_incoming.push(data.clone());
                    }
                    WsDirection::Outgoing => {
                        msg_accum.outgoing.observe(&json);
                        msg_accum.raw_outgoing.push(data.clone());
                    }
                }
            }
        }

        // Persist to database
        let schema = match frame.direction {
            WsDirection::Incoming => serde_json::to_string(&msg_accum.incoming).ok(),
            WsDirection::Outgoing => serde_json::to_string(&msg_accum.outgoing).ok(),
        };

        let msg_type_str = msg_type.as_deref();
        db.upsert_ws_endpoint(
            session.site_id,
            &url_pattern,
            msg_type_str,
            direction_str,
            schema.as_deref(),
            now,
        ).await?;

        debug!("captured WS {} frame on {} (type: {:?})",
            direction_str, url_pattern, msg_type);

        Ok(Some(domain))
    }

    /// Flush all active sessions to DB.
    pub async fn flush_all(&mut self, db: &Db
    ) -> Result<()> {
        let domains: Vec<String> = self.sessions.keys().cloned().collect();
        for domain in domains {
            self.flush_domain(&domain, db).await?;
        }
        Ok(())
    }

    async fn flush_domain(&mut self, domain: &str, db: &Db
    ) -> Result<()> {
        let Some(session) = self.sessions.get(domain) else { return Ok(()) };
        // Persist raw URLs for later re-clustering
        let now = unix_now();
        for accum in session.endpoints.values() {
            for url in &accum.raw_urls {
                db.insert_raw_url(accum.endpoint_id, url, now).await?;
            }
        }
        Ok(())
    }
}

impl Default for SessionManager {
    fn default() -> Self { Self::new() }
}

/// Derive a URL pattern for a path within the context of a session.
/// On first observation: use single-URL clustering (dynamic segments promoted).
/// On subsequent observations: compare against existing patterns.
fn derive_pattern(path: &str, session: &DomainSession) -> String {
    // Check if the path matches any existing pattern
    for key in session.endpoints.keys() {
        let pattern = key.splitn(2, ' ').nth(1).unwrap_or(key);
        if path_matches_pattern(path, pattern) {
            return pattern.to_owned();
        }
    }
    // New pattern from this single URL
    cluster_url(&format!("https://x{}", path))
}

/// Check if a URL path matches a pattern (e.g. "/users/123" matches "/users/{id}").
fn path_matches_pattern(path: &str, pattern: &str) -> bool {
    let path_segs:    Vec<&str> = path.split('/').collect();
    let pattern_segs: Vec<&str> = pattern.split('/').collect();
    if path_segs.len() != pattern_segs.len() {
        return false;
    }
    path_segs.iter().zip(pattern_segs.iter()).all(|(p, pat)| {
        pat.starts_with('{') || p == pat
    })
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}