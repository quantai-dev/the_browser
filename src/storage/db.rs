use anyhow::Result;
use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};
use crate::storage::models::EndpointRow;

/// Database handle — cheap to clone (backed by a connection pool).
#[derive(Clone, Debug)]
pub struct Db {
    pool: SqlitePool,
}

impl Db {
    /// Open the database at `path`, running migrations automatically.
    /// Pass `":memory:"` for an in-memory database (tests).
    pub async fn open(path: &str) -> Result<Self> {
        let url = if path == ":memory:" {
            "sqlite::memory:".to_owned()
        } else {
            format!("sqlite://{}?mode=rwc", path)
        };

        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect(&url)
            .await?;

        // Enable WAL mode for better write concurrency
        sqlx::query("PRAGMA journal_mode=WAL;")
            .execute(&pool)
            .await?;

        sqlx::migrate!("./migrations").run(&pool).await?;

        Ok(Self { pool })
    }

    // ── Sites ──────────────────────────────────────────────────────────

    pub async fn upsert_site(&self, domain: &str, now: u64) -> Result<i64> {
        let now = now as i64;
        let id = sqlx::query_scalar!(
            r#"
            INSERT INTO sites (domain, last_seen)
            VALUES (?, ?)
            ON CONFLICT(domain) DO UPDATE SET last_seen = excluded.last_seen
            RETURNING id
            "#,
            domain, now
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(id)
    }

    // ── Endpoints ──────────────────────────────────────────────────────

    pub async fn upsert_endpoint(
        &self,
        site_id:   i64,
        method:    &str,
        pattern:   &str,
        auth_type: &str,
        now:       u64,
    ) -> Result<i64> {
        let now = now as i64;
        let id = sqlx::query_scalar!(
            r#"
            INSERT INTO endpoints (site_id, method, pattern, auth_type, first_seen, last_seen, obs_count)
            VALUES (?, ?, ?, ?, ?, ?, 1)
            ON CONFLICT(site_id, method, pattern) DO UPDATE SET
                last_seen  = excluded.last_seen,
                auth_type  = excluded.auth_type,
                obs_count  = obs_count + 1
            RETURNING id
            "#,
            site_id, method, pattern, auth_type, now, now
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(id)
    }

    pub async fn query_endpoints(&self, domain: &str) -> Result<Vec<EndpointRow>> {
        // Use type overrides (`as "id: i64"`) because SQLite + sqlx infers
        // joined primary key columns as nullable even in an INNER JOIN.
        let rows = sqlx::query_as!(
            EndpointRow,
            r#"
            SELECT e.id as "id!: i64", e.method, e.pattern, e.auth_type,
                   e.obs_count as "obs_count!: i64"
            FROM endpoints e
            JOIN sites s ON s.id = e.site_id
            WHERE s.domain = ?
            ORDER BY e.last_seen DESC
            "#,
            domain
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Returns a JSON array string for the learn panel UI update.
    pub async fn query_endpoints_json(&self, domain: &str) -> Result<String> {
        let rows = self.query_endpoints(domain).await?;
        Ok(serde_json::to_string(&rows)?)
    }

    // ── Observations ───────────────────────────────────────────────────

    pub async fn insert_observation(
        &self,
        endpoint_id: i64,
        captured_at: u64,
        req_schema:  Option<&str>,
        res_schema:  Option<&str>,
        status_code: u32,
    ) -> Result<i64> {
        let captured_at = captured_at as i64;
        let status      = status_code as i64;
        // `RETURNING id` from an INSERT returns Option<i64> in sqlx/SQLite.
        let id: Option<i64> = sqlx::query_scalar!(
            r#"
            INSERT INTO observations (endpoint_id, captured_at, req_schema, res_schema, status_code)
            VALUES (?, ?, ?, ?, ?)
            RETURNING id
            "#,
            endpoint_id, captured_at, req_schema, res_schema, status
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(id.unwrap_or(0))
    }

    // ── Session ────────────────────────────────────────────────────────

    /// Persist the current tab URLs, replacing any previous session.
    pub async fn save_session(&self, urls: &[String]) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!("DELETE FROM session_tabs")
            .execute(&mut *tx)
            .await?;
        for (i, url) in urls.iter().enumerate() {
            let pos = i as i64;
            sqlx::query!(
                "INSERT INTO session_tabs (position, url) VALUES (?, ?)",
                pos,
                url
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Return the URLs from the last saved session, in tab order.
    pub async fn load_session(&self) -> Result<Vec<String>> {
        let rows = sqlx::query!("SELECT url FROM session_tabs ORDER BY position")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(|r| r.url).collect())
    }

    // ── Window geometry ────────────────────────────────────────────────

    pub async fn save_window_geometry(&self, width: i32, height: i32) -> Result<()> {
        let w = width as i64;
        let h = height as i64;
        let mut tx = self.pool.begin().await?;
        sqlx::query!("DELETE FROM session_window")
            .execute(&mut *tx)
            .await?;
        sqlx::query!(
            "INSERT INTO session_window (width, height) VALUES (?, ?)",
            w,
            h
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn load_window_geometry(&self) -> Result<Option<(i32, i32)>> {
        let row = sqlx::query!("SELECT width, height FROM session_window LIMIT 1")
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| (r.width as i32, r.height as i32)))
    }

    // ── Raw URLs ───────────────────────────────────────────────────────

    pub async fn insert_raw_url(&self, endpoint_id: i64, url: &str, captured_at: u64) -> Result<()> {
        let captured_at = captured_at as i64;
        sqlx::query!(
            "INSERT OR IGNORE INTO raw_urls (endpoint_id, url, captured_at) VALUES (?, ?, ?)",
            endpoint_id, url, captured_at
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // ── WebSocket Endpoints ────────────────────────────────────────────

    pub async fn upsert_ws_endpoint(
        &self,
        site_id:   i64,
        url:       &str,
        msg_type:  Option<&str>,
        direction: &str,
        schema:    Option<&str>,
        now:       u64,
    ) -> Result<i64> {
        let now = now as i64;
        let id = sqlx::query_scalar!(
            r#"
            INSERT INTO ws_endpoints (site_id, url, msg_type, direction, first_seen, last_seen, schema)
            VALUES (?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(site_id, url, msg_type, direction) DO UPDATE SET
                last_seen = excluded.last_seen,
                schema = COALESCE(excluded.schema, ws_endpoints.schema)
            RETURNING id
            "#,
            site_id, url, msg_type, direction, now, now, schema
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(id)
    }

    pub async fn query_ws_endpoints(&self, domain: &str) -> Result<Vec<crate::storage::models::WsEndpointRow>> {
        let rows = sqlx::query_as!(
            crate::storage::models::WsEndpointRow,
            r#"
            SELECT
                w.id as "id!: i64",
                w.url,
                w.msg_type,
                w.direction,
                w.schema
            FROM ws_endpoints w
            JOIN sites s ON s.id = w.site_id
            WHERE s.domain = ?
            ORDER BY w.last_seen DESC
            "#,
            domain
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Returns WebSocket endpoints as JSON for the learn panel.
    pub async fn query_ws_endpoints_json(&self, domain: &str) -> Result<String> {
        let rows = self.query_ws_endpoints(domain).await?;
        Ok(serde_json::to_string(&rows)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn test_db() -> Db {
        Db::open(":memory:").await.expect("in-memory db failed")
    }

    #[tokio::test]
    async fn upsert_site_returns_stable_id() {
        let db = test_db().await;
        let id1 = db.upsert_site("example.com", 1000).await.unwrap();
        let id2 = db.upsert_site("example.com", 2000).await.unwrap();
        assert_eq!(id1, id2);
    }

    #[tokio::test]
    async fn upsert_endpoint_increments_obs_count() {
        let db      = test_db().await;
        let site_id = db.upsert_site("example.com", 1000).await.unwrap();
        db.upsert_endpoint(site_id, "GET", "/users/{id}", "bearer", 1000).await.unwrap();
        db.upsert_endpoint(site_id, "GET", "/users/{id}", "bearer", 2000).await.unwrap();
        let rows = db.query_endpoints("example.com").await.unwrap();
        assert_eq!(rows[0].obs_count, 2);
    }

    #[tokio::test]
    async fn query_endpoints_returns_correct_domain() {
        let db      = test_db().await;
        let site_id = db.upsert_site("api.github.com", 1000).await.unwrap();
        db.upsert_endpoint(site_id, "GET", "/repos/{owner}/{repo}", "bearer", 1000).await.unwrap();
        let rows = db.query_endpoints("api.github.com").await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].pattern, "/repos/{owner}/{repo}");
    }

    #[tokio::test]
    async fn endpoints_from_different_domain_not_returned() {
        let db       = test_db().await;
        let site_a   = db.upsert_site("a.com", 1000).await.unwrap();
        let _site_b  = db.upsert_site("b.com", 1000).await.unwrap();
        db.upsert_endpoint(site_a, "GET", "/items", "none", 1000).await.unwrap();
        let rows = db.query_endpoints("b.com").await.unwrap();
        assert!(rows.is_empty());
    }
}
