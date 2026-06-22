use serde::{Deserialize, Serialize};

#[allow(dead_code)]
#[derive(Debug, Clone, sqlx::FromRow, Serialize, Deserialize)]
pub struct Site {
    pub id:        i64,
    pub domain:    String,
    pub last_seen: i64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, sqlx::FromRow, Serialize, Deserialize)]
pub struct Endpoint {
    pub id:         i64,
    pub site_id:    i64,
    pub method:     String,
    pub pattern:    String,
    pub auth_type:  String,
    pub first_seen: i64,
    pub last_seen:  i64,
    pub obs_count:  i64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, sqlx::FromRow, Serialize, Deserialize)]
pub struct Observation {
    pub id:          i64,
    pub endpoint_id: i64,
    pub captured_at: i64,
    pub req_schema:  Option<String>,
    pub res_schema:  Option<String>,
    pub status_code: Option<i64>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, sqlx::FromRow, Serialize, Deserialize)]
pub struct RawUrl {
    pub id:          i64,
    pub endpoint_id: i64,
    pub url:         String,
    pub captured_at: i64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, sqlx::FromRow, Serialize, Deserialize)]
pub struct WsEndpoint {
    pub id:         i64,
    pub site_id:    i64,
    pub url:        String,
    pub msg_type:   Option<String>,
    pub direction:  String,
    pub first_seen: i64,
    pub last_seen:  i64,
    pub schema:     Option<String>,
}

/// Lightweight struct for the learn panel display.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointRow {
    pub id:        i64,
    pub method:    String,
    pub pattern:   String,
    pub auth_type: String,
    pub obs_count: i64,
}

/// WebSocket endpoint row for the learn panel display.
#[derive(Debug, Clone, sqlx::FromRow, Serialize, Deserialize)]
pub struct WsEndpointRow {
    pub id:        i64,
    pub url:       String,
    pub msg_type:  Option<String>,
    pub direction: String,
    pub schema:    Option<String>,
}
