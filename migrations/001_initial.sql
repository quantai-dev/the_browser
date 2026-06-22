CREATE TABLE IF NOT EXISTS sites (
    id          INTEGER PRIMARY KEY,
    domain      TEXT UNIQUE NOT NULL,
    last_seen   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS endpoints (
    id          INTEGER PRIMARY KEY,
    site_id     INTEGER NOT NULL REFERENCES sites(id),
    method      TEXT NOT NULL,
    pattern     TEXT NOT NULL,
    auth_type   TEXT NOT NULL DEFAULT 'none',
    first_seen  INTEGER NOT NULL,
    last_seen   INTEGER NOT NULL,
    obs_count   INTEGER NOT NULL DEFAULT 0,
    UNIQUE(site_id, method, pattern)
);

CREATE TABLE IF NOT EXISTS observations (
    id              INTEGER PRIMARY KEY,
    endpoint_id     INTEGER NOT NULL REFERENCES endpoints(id),
    captured_at     INTEGER NOT NULL,
    req_schema      TEXT,
    res_schema      TEXT,
    status_code     INTEGER
);

CREATE TABLE IF NOT EXISTS raw_urls (
    id          INTEGER PRIMARY KEY,
    endpoint_id INTEGER NOT NULL REFERENCES endpoints(id),
    url         TEXT NOT NULL,
    captured_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ws_endpoints (
    id          INTEGER PRIMARY KEY,
    site_id     INTEGER NOT NULL REFERENCES sites(id),
    url         TEXT NOT NULL,
    msg_type    TEXT,
    direction   TEXT NOT NULL,
    first_seen  INTEGER NOT NULL,
    last_seen   INTEGER NOT NULL,
    schema      TEXT,
    UNIQUE(site_id, url, msg_type, direction)
);

CREATE INDEX IF NOT EXISTS idx_endpoints_site     ON endpoints(site_id);
CREATE INDEX IF NOT EXISTS idx_observations_ep    ON observations(endpoint_id);
CREATE INDEX IF NOT EXISTS idx_raw_urls_ep        ON raw_urls(endpoint_id);
CREATE INDEX IF NOT EXISTS idx_ws_endpoints_site  ON ws_endpoints(site_id);
