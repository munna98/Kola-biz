use libsql::Builder;
use serde::Serialize;
use sqlx::SqlitePool;
use sqlx::{Row, ValueRef};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock};
use tauri::Emitter;
use tokio::time::{sleep, timeout, Duration};

use crate::company_db::DbRegistry;
use crate::voucher_seq::{format_voucher_no, target_table_and_col, VoucherSeqRow};

#[derive(Debug, Clone)]
pub struct ActiveCloudConfig {
    pub company_id: String,
    pub url: String,
    pub token: String,
}

static ACTIVE_CLOUD_CONFIG: OnceLock<RwLock<Option<ActiveCloudConfig>>> = OnceLock::new();
static SYNC_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
static REMOTE_STATE_CACHE: OnceLock<RwLock<HashMap<String, CachedRemoteState>>> = OnceLock::new();

#[derive(Debug, Clone, Default)]
struct CachedRemoteState {
    sync_log_ensured: bool,
    indexes_ensured: bool,
    remote_schema: Option<HashMap<String, Vec<String>>>,
}

fn get_cached_remote_state(key: &str) -> CachedRemoteState {
    if key.is_empty() {
        return CachedRemoteState::default();
    }
    let cache = REMOTE_STATE_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    cache
        .read()
        .ok()
        .and_then(|g| g.get(key).cloned())
        .unwrap_or_default()
}

fn update_cached_remote_state<F: FnOnce(&mut CachedRemoteState)>(key: &str, f: F) {
    if key.is_empty() {
        return;
    }
    let cache = REMOTE_STATE_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(mut g) = cache.write() {
        let entry = g.entry(key.to_string()).or_default();
        f(entry);
    }
}

/// Invalidate cached remote schema/state for a given cloud URL (e.g. after schema reset).
#[allow(dead_code)]
pub fn invalidate_remote_cache(url: &str) {
    let cache = REMOTE_STATE_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(mut g) = cache.write() {
        g.remove(url.trim());
    }
}

fn sync_mutex() -> &'static tokio::sync::Mutex<()> {
    SYNC_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

pub fn set_active_cloud_config(config: Option<ActiveCloudConfig>) {
    let lock = ACTIVE_CLOUD_CONFIG.get_or_init(|| RwLock::new(None));
    if let Ok(mut guard) = lock.write() {
        *guard = config;
    }
}

pub fn get_active_cloud_config() -> Option<ActiveCloudConfig> {
    let lock = ACTIVE_CLOUD_CONFIG.get_or_init(|| RwLock::new(None));
    lock.read().ok().and_then(|g| g.clone())
}

fn val_to_string(v: Result<libsql::Value, libsql::Error>) -> String {
    match v {
        Ok(libsql::Value::Text(s)) => s,
        Ok(libsql::Value::Integer(n)) => n.to_string(),
        Ok(libsql::Value::Real(f)) => f.to_string(),
        _ => String::new(),
    }
}

fn val_to_i64(v: Result<libsql::Value, libsql::Error>) -> i64 {
    match v {
        Ok(libsql::Value::Integer(n)) => n,
        Ok(libsql::Value::Text(s)) => s.parse::<i64>().unwrap_or(0),
        Ok(libsql::Value::Real(f)) => f as i64,
        _ => 0,
    }
}

async fn ensure_local_sql_state_table(pool: &SqlitePool) -> Result<i64, String> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS _local_cloud_sql_state (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            last_sql_seq INTEGER NOT NULL DEFAULT 0
        )",
    )
    .execute(pool)
    .await
    .map_err(|e| format!("Failed to ensure _local_cloud_sql_state: {}", e))?;

    sqlx::query("INSERT OR IGNORE INTO _local_cloud_sql_state (id, last_sql_seq) VALUES (1, 0)")
        .execute(pool)
        .await
        .map_err(|e| format!("Failed to initialize _local_cloud_sql_state: {}", e))?;

    let seq: i64 = sqlx::query_scalar("SELECT last_sql_seq FROM _local_cloud_sql_state WHERE id = 1")
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    Ok(seq)
}

async fn set_local_sql_state_seq(pool: &SqlitePool, seq: i64) {
    let _ = sqlx::query(
        "UPDATE _local_cloud_sql_state SET last_sql_seq = MAX(last_sql_seq, ?) WHERE id = 1",
    )
    .bind(seq)
    .execute(pool)
    .await;
}

async fn ensure_remote_sql_log_table(conn: &libsql::Connection) -> Result<(), String> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS _cloud_sync_sql_log (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            sql_text TEXT NOT NULL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP
        )",
        (),
    )
    .await
    .map_err(|e| format!("Failed to ensure remote _cloud_sync_sql_log: {}", e))?;
    Ok(())
}

/// Execute a mutating raw SQL script on Turso, log it to `_cloud_sync_sql_log` and `_cloud_sync_log`
/// so all other synced clients replay it before pushing, then execute it on the local SQLite pool.
pub async fn execute_and_broadcast_cloud_sql(
    pool: &SqlitePool,
    url: &str,
    token: &str,
    sql: &str,
) -> Result<u64, String> {
    let conn = connect_remote(url, token).await?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS _cloud_sync_log (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            table_name TEXT NOT NULL,
            row_pk TEXT NOT NULL
        )",
        (),
    )
    .await
    .map_err(|e| format!("Failed to ensure remote _cloud_sync_log: {}", e))?;
    ensure_remote_sql_log_table(&conn).await?;

    // 1. Execute on Turso first so syntax/connection errors fail before touching local state
    conn.execute_batch(sql)
        .await
        .map_err(|e| format!("Cloud SQL execution failed: {}", e))?;

    // 2. Record the SQL statement in _cloud_sync_sql_log and wake other clients via _cloud_sync_log
    conn.execute(
        "INSERT INTO _cloud_sync_sql_log (sql_text) VALUES (?)",
        vec![libsql::Value::Text(sql.to_string())],
    )
    .await
    .map_err(|e| format!("Failed to log cloud SQL statement: {}", e))?;

    let mut sql_seq: i64 = 0;
    if let Ok(mut rows) = conn
        .query("SELECT COALESCE(MAX(seq), 0) FROM _cloud_sync_sql_log", ())
        .await
    {
        if let Ok(Some(r)) = rows.next().await {
            sql_seq = val_to_i64(r.get_value(0));
        }
    }

    let _ = conn
        .execute(
            "INSERT INTO _cloud_sync_log (table_name, row_pk) VALUES ('_sql_log', ?)",
            vec![libsql::Value::Text(sql_seq.to_string())],
        )
        .await;

    // 3. Execute on local SQLite and advance local SQL cursor so this client won't replay its own SQL
    let _ = ensure_local_sql_state_table(pool).await?;
    let res = sqlx::raw_sql(sql)
        .execute(pool)
        .await
        .map_err(|e| format!("Cloud SQL succeeded, but local SQL execution failed: {}", e))?;
    if sql_seq > 0 {
        set_local_sql_state_seq(pool, sql_seq).await;
    }

    Ok(res.rows_affected())
}

fn split_sql_statements(sql: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut chars = sql.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;

    while let Some(c) = chars.next() {
        if in_line_comment {
            current.push(c);
            if c == '\n' {
                in_line_comment = false;
            }
            continue;
        }
        if in_block_comment {
            current.push(c);
            if c == '*' && chars.peek() == Some(&'/') {
                current.push(chars.next().unwrap());
                in_block_comment = false;
            }
            continue;
        }
        if in_single {
            current.push(c);
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    current.push(chars.next().unwrap());
                } else {
                    in_single = false;
                }
            }
            continue;
        }
        if in_double {
            current.push(c);
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    current.push(chars.next().unwrap());
                } else {
                    in_double = false;
                }
            }
            continue;
        }

        if c == '-' && chars.peek() == Some(&'-') {
            current.push(c);
            current.push(chars.next().unwrap());
            in_line_comment = true;
            continue;
        }
        if c == '/' && chars.peek() == Some(&'*') {
            current.push(c);
            current.push(chars.next().unwrap());
            in_block_comment = true;
            continue;
        }
        if c == '\'' {
            in_single = true;
            current.push(c);
            continue;
        }
        if c == '"' {
            in_double = true;
            current.push(c);
            continue;
        }
        if c == ';' {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                statements.push(trimmed.to_string());
            }
            current.clear();
            continue;
        }
        current.push(c);
    }

    let trimmed = current.trim();
    if !trimmed.is_empty() {
        statements.push(trimmed.to_string());
    }
    statements
}

async fn apply_pending_remote_sql_log(
    conn: &libsql::Connection,
    local_conn: &mut sqlx::SqliteConnection,
    is_initial_sync: bool,
) -> Result<usize, String> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS _local_cloud_sql_state (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            last_sql_seq INTEGER NOT NULL DEFAULT 0
        )",
    )
    .execute(&mut *local_conn)
    .await
    .map_err(|e| format!("Failed to ensure _local_cloud_sql_state: {}", e))?;

    sqlx::query("INSERT OR IGNORE INTO _local_cloud_sql_state (id, last_sql_seq) VALUES (1, 0)")
        .execute(&mut *local_conn)
        .await
        .map_err(|e| format!("Failed to initialize _local_cloud_sql_state: {}", e))?;

    let local_sql_seq: i64 =
        sqlx::query_scalar("SELECT last_sql_seq FROM _local_cloud_sql_state WHERE id = 1")
            .fetch_one(&mut *local_conn)
            .await
            .unwrap_or(0);

    let mut pending: Vec<(i64, String)> = Vec::new();
    {
        let mut rows = match conn
            .query(
                "SELECT seq, sql_text FROM _cloud_sync_sql_log WHERE seq > ? ORDER BY seq ASC",
                vec![libsql::Value::Integer(local_sql_seq)],
            )
            .await
        {
            Ok(r) => r,
            Err(_) => {
                // Table may not exist yet on remote if no raw SQL was ever broadcast
                return Ok(0);
            }
        };

        while let Ok(Some(r)) = rows.next().await {
            let seq = val_to_i64(r.get_value(0));
            let sql_text = val_to_string(r.get_value(1));
            pending.push((seq, sql_text));
        }
    }

    let mut applied = 0usize;
    let mut max_seen_seq = local_sql_seq;
    for (seq, sql_text) in pending {
        if seq > max_seen_seq {
            max_seen_seq = seq;
        }
        if !is_initial_sync && !sql_text.trim().is_empty() {
            for stmt in split_sql_statements(&sql_text) {
                sqlx::query(&stmt)
                    .execute(&mut *local_conn)
                    .await
                    .map_err(|e| format!("Failed to apply remote SQL #{} locally: {}", seq, e))?;
            }
            applied += 1;
        }
    }

    if max_seen_seq > local_sql_seq {
        let _ = sqlx::query(
            "UPDATE _local_cloud_sql_state SET last_sql_seq = MAX(last_sql_seq, ?) WHERE id = 1",
        )
        .bind(max_seen_seq)
        .execute(&mut *local_conn)
        .await;
    }

    Ok(applied)
}

async fn connect_remote(url: &str, token: &str) -> Result<libsql::Connection, String> {
    let clean_url = url.trim();
    let clean_token = token.trim();
    if clean_url.is_empty() || clean_token.is_empty() {
        return Err("Database URL and Auth Token are required.".to_string());
    }
    let db = Builder::new_remote(clean_url.to_string(), clean_token.to_string())
        .build()
        .await
        .map_err(|e| format!("Failed to initialize cloud client: {}", e))?;
    db.connect().map_err(|e| format!("Connection error: {}", e))
}

/// Atomically allocate the next sequential number on Turso for a given voucher_type.
pub async fn reserve_next_cloud_number_conn(
    conn: &libsql::Connection,
    seed: &VoucherSeqRow,
    voucher_type: &str,
) -> Result<(i64, String), String> {
    // Ensure the sequence row exists on Turso before updating
    conn.execute(
        "INSERT OR IGNORE INTO voucher_sequences
         (id, voucher_type, prefix, suffix, separator, next_number, padding, include_financial_year, reset_yearly)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        vec![
            libsql::Value::Text(seed.id.clone()),
            libsql::Value::Text(voucher_type.to_string()),
            libsql::Value::Text(seed.prefix.clone()),
            libsql::Value::Text(seed.suffix.clone()),
            libsql::Value::Text(seed.separator.clone()),
            libsql::Value::Integer(seed.next_number),
            libsql::Value::Integer(seed.padding),
            libsql::Value::Integer(if seed.include_financial_year { 1 } else { 0 }),
            libsql::Value::Integer(if seed.reset_yearly { 1 } else { 0 }),
        ],
    )
    .await
    .map_err(|e| format!("Failed to ensure cloud sequence row: {}", e))?;

    let (table, col) = target_table_and_col(voucher_type);

    for _ in 0..500 {
        let mut rows = conn
            .query(
                "UPDATE voucher_sequences
                 SET next_number = next_number + 1
                 WHERE voucher_type = ?
                 RETURNING prefix, COALESCE(suffix, ''), COALESCE(separator, '-'),
                           next_number - 1, padding, COALESCE(include_financial_year, 0)",
                vec![libsql::Value::Text(voucher_type.to_string())],
            )
            .await
            .map_err(|e| format!("Failed to increment cloud sequence: {}", e))?;

        let row = rows
            .next()
            .await
            .map_err(|e| format!("Failed to read cloud sequence response: {}", e))?
            .ok_or_else(|| format!("Cloud voucher sequence missing for '{}'", voucher_type))?;

        let prefix = val_to_string(row.get_value(0));
        let suffix = val_to_string(row.get_value(1));
        let separator = {
            let s = val_to_string(row.get_value(2));
            if s.is_empty() { "-".to_string() } else { s }
        };
        let allocated_num = val_to_i64(row.get_value(3));
        let padding = val_to_i64(row.get_value(4));
        let include_fy = val_to_i64(row.get_value(5)) != 0;

        let candidate = format_voucher_no(
            &prefix,
            &suffix,
            &separator,
            padding,
            include_fy,
            allocated_num,
            None,
        );

        let check_sql = format!("SELECT EXISTS(SELECT 1 FROM {} WHERE {} = ?)", table, col);
        let exists_remote = match conn
            .query(&check_sql, vec![libsql::Value::Text(candidate.clone())])
            .await
        {
            Ok(mut check_rows) => match check_rows.next().await {
                Ok(Some(r)) => val_to_i64(r.get_value(0)) != 0,
                _ => false,
            },
            // Target table might not exist on Turso yet (e.g., custom_orders); treat as free
            Err(_) => false,
        };

        if !exists_remote {
            return Ok((allocated_num, candidate));
        }
    }

    Err(format!(
        "Exhausted cloud sequence retries finding unused number for '{}'",
        voucher_type
    ))
}

/// Fast timeout-bounded atomic reservation on Turso for interactive voucher saving.
pub async fn reserve_next_cloud_number(
    url: &str,
    token: &str,
    seed: &VoucherSeqRow,
    voucher_type: &str,
) -> Result<(i64, String), String> {
    timeout(Duration::from_secs(3), async {
        let conn = connect_remote(url, token).await?;
        reserve_next_cloud_number_conn(&conn, seed, voucher_type).await
    })
    .await
    .map_err(|_| "Cloud sequence request timed out".to_string())?
}

/// Non-mutating peek at the next cloud voucher number for preview badges.
pub async fn peek_next_cloud_number(
    url: &str,
    token: &str,
    voucher_type: &str,
) -> Result<Option<String>, String> {
    timeout(Duration::from_millis(1500), async {
        let conn = connect_remote(url, token).await?;
        let mut rows = conn
            .query(
                "SELECT prefix, COALESCE(suffix, ''), COALESCE(separator, '-'),
                        next_number, padding, COALESCE(include_financial_year, 0)
                 FROM voucher_sequences WHERE voucher_type = ?",
                vec![libsql::Value::Text(voucher_type.to_string())],
            )
            .await
            .map_err(|e| format!("Cloud peek failed: {}", e))?;

        let Some(row) = rows
            .next()
            .await
            .map_err(|e| format!("Cloud peek read failed: {}", e))?
        else {
            return Ok(None);
        };

        let prefix = val_to_string(row.get_value(0));
        let suffix = val_to_string(row.get_value(1));
        let separator = {
            let s = val_to_string(row.get_value(2));
            if s.is_empty() { "-".to_string() } else { s }
        };
        let mut next_num = val_to_i64(row.get_value(3));
        let padding = val_to_i64(row.get_value(4));
        let include_fy = val_to_i64(row.get_value(5)) != 0;

        let (table, col) = target_table_and_col(voucher_type);
        let check_sql = format!("SELECT EXISTS(SELECT 1 FROM {} WHERE {} = ?)", table, col);
        for _ in 0..20 {
            let candidate = format_voucher_no(
                &prefix,
                &suffix,
                &separator,
                padding,
                include_fy,
                next_num,
                None,
            );
            let exists_remote = match conn
                .query(&check_sql, vec![libsql::Value::Text(candidate.clone())])
                .await
            {
                Ok(mut r_rows) => match r_rows.next().await {
                    Ok(Some(r)) => val_to_i64(r.get_value(0)) != 0,
                    _ => false,
                },
                Err(_) => false,
            };
            if !exists_remote {
                return Ok(Some(candidate));
            }
            next_num += 1;
        }

        Ok(Some(format_voucher_no(
            &prefix,
            &suffix,
            &separator,
            padding,
            include_fy,
            next_num,
            None,
        )))
    })
    .await
    .map_err(|_| "Cloud sequence peek timed out".to_string())?
}

/// Push updated voucher sequence formatting/counter settings to Turso when in Cloud Online mode.
pub async fn push_voucher_sequence_update(pool: &SqlitePool, id: &str) {
    let Some(cfg) = get_active_cloud_config() else {
        return;
    };
    let row = sqlx::query(
        "SELECT id, voucher_type, prefix, COALESCE(suffix, '') as suffix, COALESCE(separator, '-') as separator,
                next_number, padding, COALESCE(include_financial_year, 0) as include_financial_year,
                COALESCE(reset_yearly, 0) as reset_yearly
         FROM voucher_sequences WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    let Some(r) = row else { return };
    let seq_id: String = r.get("id");
    let vtype: String = r.get("voucher_type");
    let prefix: String = r.get("prefix");
    let suffix: String = r.get("suffix");
    let separator: String = r.get("separator");
    let next_number: i64 = r.get("next_number");
    let padding: i64 = r.get("padding");
    let include_fy: i64 = r.get("include_financial_year");
    let reset_yearly: i64 = r.get("reset_yearly");

    let _ = timeout(Duration::from_secs(3), async {
        if let Ok(conn) = connect_remote(&cfg.url, &cfg.token).await {
            let _ = conn
                .execute(
                    "INSERT INTO voucher_sequences
                     (id, voucher_type, prefix, suffix, separator, next_number, padding, include_financial_year, reset_yearly)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                     ON CONFLICT(voucher_type) DO UPDATE SET
                       prefix = excluded.prefix,
                       suffix = excluded.suffix,
                       separator = excluded.separator,
                       next_number = excluded.next_number,
                       padding = excluded.padding,
                       include_financial_year = excluded.include_financial_year,
                       reset_yearly = excluded.reset_yearly",
                    vec![
                        libsql::Value::Text(seq_id),
                        libsql::Value::Text(vtype),
                        libsql::Value::Text(prefix),
                        libsql::Value::Text(suffix),
                        libsql::Value::Text(separator),
                        libsql::Value::Integer(next_number),
                        libsql::Value::Integer(padding),
                        libsql::Value::Integer(include_fy),
                        libsql::Value::Integer(reset_yearly),
                    ],
                )
                .await;
        }
    })
    .await;
}

#[derive(Debug, Serialize)]
pub struct SyncReport {
    pub success: bool,
    pub pushed_count: usize,
    pub pulled_count: usize,
    pub message: String,
    pub timestamp: String,
    #[serde(skip)]
    pub remote_seq: i64,
}

fn table_pk_col(table: &str) -> &'static str {
    match table {
        "voucher_settings" => "voucher_type",
        "user_permissions" => "user_id",
        _ => "id",
    }
}

/// Returns `true` for parent tables that own child rows with `ON DELETE CASCADE`.
/// We must NEVER run `INSERT OR REPLACE` on these tables because SQLite implements
/// `REPLACE` as `DELETE` + `INSERT`, which cascade-wipes child rows whenever
/// `PRAGMA foreign_keys = ON` is active on a connection.
fn has_cascade_children(table: &str) -> bool {
    matches!(
        table,
        "vouchers"
            | "products"
            | "users"
            | "price_categories"
            | "custom_orders"
            | "service_orders"
    )
}

/// Builds an in-place UPSERT statement (`INSERT ... ON CONFLICT(pk) DO UPDATE SET ...`)
/// so updating existing records never deletes parent rows or fires `ON DELETE CASCADE`.
fn build_upsert_sql(table: &str, col_names: &[String], pk_col: &str) -> String {
    let cols_joined = col_names.join(", ");
    let placeholders = vec!["?"; col_names.len()].join(", ");
    if col_names.iter().any(|c| c == pk_col) {
        let update_cols: Vec<String> = col_names
            .iter()
            .filter(|c| c.as_str() != pk_col)
            .map(|c| format!("{} = excluded.{}", c, c))
            .collect();
        if update_cols.is_empty() {
            format!(
                "INSERT INTO {} ({}) VALUES ({}) ON CONFLICT({}) DO NOTHING",
                table, cols_joined, placeholders, pk_col
            )
        } else {
            format!(
                "INSERT INTO {} ({}) VALUES ({}) ON CONFLICT({}) DO UPDATE SET {}",
                table,
                cols_joined,
                placeholders,
                pk_col,
                update_cols.join(", ")
            )
        }
    } else {
        format!(
            "INSERT OR REPLACE INTO {} ({}) VALUES ({})",
            table, cols_joined, placeholders
        )
    }
}

fn libsql_val_as_pk(val: &libsql::Value) -> Option<String> {
    match val {
        libsql::Value::Text(s) if !s.is_empty() => Some(s.clone()),
        libsql::Value::Integer(n) => Some(n.to_string()),
        _ => None,
    }
}

fn libsql_val_matches_sqlx(
    rem: &libsql::Value,
    loc: &sqlx::sqlite::SqliteRow,
    idx: usize,
) -> bool {
    let Ok(raw) = loc.try_get_raw(idx) else {
        return false;
    };
    let is_null = raw.is_null();
    match rem {
        libsql::Value::Null => is_null,
        libsql::Value::Integer(n) => {
            if is_null {
                return false;
            }
            if let Ok(v) = loc.try_get::<i64, _>(idx) {
                v == *n
            } else if let Ok(v) = loc.try_get::<f64, _>(idx) {
                (v - *n as f64).abs() < 1e-9
            } else if let Ok(v) = loc.try_get::<String, _>(idx) {
                v == n.to_string()
            } else {
                false
            }
        }
        libsql::Value::Real(f) => {
            if is_null {
                return false;
            }
            if let Ok(v) = loc.try_get::<f64, _>(idx) {
                (v - *f).abs() < 1e-9
            } else if let Ok(v) = loc.try_get::<i64, _>(idx) {
                (*f - v as f64).abs() < 1e-9
            } else {
                false
            }
        }
        libsql::Value::Text(s) => {
            if is_null {
                return false;
            }
            if let Ok(v) = loc.try_get::<String, _>(idx) {
                v == *s
            } else if let Ok(v) = loc.try_get::<i64, _>(idx) {
                v.to_string() == *s
            } else {
                false
            }
        }
        libsql::Value::Blob(b) => {
            if is_null {
                return false;
            }
            loc.try_get::<Vec<u8>, _>(idx)
                .map(|v| v == *b)
                .unwrap_or(false)
        }
    }
}

async fn local_row_matches_remote(
    table: &str,
    col_names: &[String],
    pk_col: &str,
    pk_str: &str,
    row_vals: &[libsql::Value],
    local_conn: &mut sqlx::SqliteConnection,
) -> bool {
    let sql = format!(
        "SELECT {} FROM {} WHERE CAST({} AS TEXT) = ? LIMIT 1",
        col_names.join(", "),
        table,
        pk_col
    );
    let Ok(Some(loc_row)) = sqlx::query(&sql)
        .bind(pk_str)
        .fetch_optional(&mut *local_conn)
        .await
    else {
        return false;
    };
    for (i, val) in row_vals.iter().enumerate() {
        if !libsql_val_matches_sqlx(val, &loc_row, i) {
            return false;
        }
    }
    true
}

fn quote_sql_list(items: &[String]) -> String {
    items
        .iter()
        .map(|s| format!("'{}'", s.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Format PK values for `IN (...)` without wrapping the column in `CAST(... AS TEXT)`,
/// allowing SQLite/Turso to use the PRIMARY KEY index directly for both TEXT and INTEGER PKs.
fn quote_sql_list_pk(items: &[String]) -> String {
    let mut parts = Vec::with_capacity(items.len());
    for s in items {
        let escaped = format!("'{}'", s.replace('\'', "''"));
        if let Ok(n) = s.parse::<i64>() {
            parts.push(n.to_string());
        }
        parts.push(escaped);
    }
    parts.join(", ")
}

/// Fetch local table -> column list in a single query.
async fn fetch_local_schema(
    local_conn: &mut sqlx::SqliteConnection,
) -> Result<HashMap<String, Vec<String>>, String> {
    let mut local_schema: HashMap<String, Vec<String>> = HashMap::new();
    let local_schema_rows = sqlx::query(
        "SELECT m.name as tname, p.name as cname
         FROM sqlite_master m
         JOIN pragma_table_info(m.name) p
         WHERE m.type = 'table'
         ORDER BY m.name, p.cid",
    )
    .fetch_all(&mut *local_conn)
    .await
    .map_err(|e| format!("Failed to inspect local SQLite schema: {}", e))?;
    for r in local_schema_rows {
        let t: String = r.get("tname");
        let c: String = r.get("cname");
        local_schema.entry(t).or_default().push(c);
    }
    Ok(local_schema)
}

/// Fast local-only check (0 Turso reads) to see if any provisional `TMP-` rows or
/// recently modified rows exist since `last_sync`.
async fn has_local_dirty_rows(
    local_conn: &mut sqlx::SqliteConnection,
    local_schema: &HashMap<String, Vec<String>>,
    last_sync: &str,
) -> bool {
    let mut checks: Vec<String> = Vec::new();
    if local_schema.contains_key("vouchers") {
        checks.push("SELECT 1 FROM vouchers WHERE voucher_no LIKE 'TMP-%'".to_string());
    }
    if local_schema.contains_key("custom_orders") {
        checks.push("SELECT 1 FROM custom_orders WHERE order_no LIKE 'TMP-%'".to_string());
    }
    if local_schema.contains_key("service_orders") {
        checks.push("SELECT 1 FROM service_orders WHERE order_no LIKE 'TMP-%'".to_string());
    }

    for table in SYNC_TABLES {
        if *table == "voucher_sequences" || *table == "countries" || *table == "currencies" {
            continue;
        }
        let Some(cols) = local_schema.get(*table) else {
            continue;
        };
        if cols.iter().any(|c| c == "updated_at") {
            let expr = if cols.iter().any(|c| c == "created_at") {
                "COALESCE(updated_at, created_at)"
            } else {
                "updated_at"
            };
            checks.push(format!(
                "SELECT 1 FROM {} WHERE {} >= datetime('{}', '-120 seconds')",
                table, expr, last_sync
            ));
        } else if cols.iter().any(|c| c == "created_at") {
            checks.push(format!(
                "SELECT 1 FROM {} WHERE created_at >= datetime('{}', '-120 seconds')",
                table, last_sync
            ));
        } else if cols.iter().any(|c| c == "changed_at") {
            checks.push(format!(
                "SELECT 1 FROM {} WHERE changed_at >= datetime('{}', '-120 seconds')",
                table, last_sync
            ));
        }
    }

    if checks.is_empty() {
        return true;
    }

    let sql = format!("SELECT EXISTS({})", checks.join(" UNION ALL "));
    sqlx::query_scalar::<_, i64>(&sql)
        .fetch_one(&mut *local_conn)
        .await
        .map(|v| v != 0)
        .unwrap_or(true)
}

/// Ensure indexes exist on Turso for timestamp, foreign-key, and number-lookup columns
/// so incremental pulls and collision checks avoid full-table scans.
async fn ensure_remote_indexes(
    conn: &libsql::Connection,
    remote_schema: &HashMap<String, Vec<String>>,
) {
    let mut stmts: Vec<String> = Vec::new();

    for table in SYNC_TABLES {
        let Some(cols) = remote_schema.get(*table) else {
            continue;
        };
        for ts_col in ["updated_at", "created_at", "changed_at"] {
            if cols.iter().any(|c| c == ts_col) {
                stmts.push(format!(
                    "CREATE INDEX IF NOT EXISTS idx_{}_{} ON {}({})",
                    table, ts_col, table, ts_col
                ));
            }
        }
    }

    let extra_indexes: &[(&str, &str)] = &[
        ("vouchers", "voucher_no"),
        ("voucher_items", "voucher_id"),
        ("journal_entries", "voucher_id"),
        ("stock_movements", "voucher_id"),
        ("payment_allocations", "payment_voucher_id"),
        ("payment_allocations", "invoice_voucher_id"),
        ("custom_orders", "order_no"),
        ("custom_order_materials", "order_id"),
        ("custom_order_purchases", "order_id"),
        ("custom_order_services", "order_id"),
        ("service_orders", "order_no"),
        ("service_order_parts", "order_id"),
        ("service_order_labour", "order_id"),
        ("service_order_status_log", "order_id"),
        ("product_unit_conversions", "product_id"),
    ];

    for (table, col) in extra_indexes {
        if let Some(cols) = remote_schema.get(*table) {
            if cols.iter().any(|c| c == col) {
                stmts.push(format!(
                    "CREATE INDEX IF NOT EXISTS idx_{}_{} ON {}({})",
                    table, col, table, col
                ));
            }
        }
    }

    for sql in stmts {
        let _ = conn.execute(&sql, ()).await;
    }
}

async fn cleanup_local_duplicate_child_records(conn: &mut sqlx::SqliteConnection) {
    let _ = sqlx::query("DELETE FROM voucher_items WHERE voucher_id NOT IN (SELECT id FROM vouchers)").execute(&mut *conn).await;
    let _ = sqlx::query("DELETE FROM stock_movements WHERE voucher_id NOT IN (SELECT id FROM vouchers)").execute(&mut *conn).await;
    let _ = sqlx::query("DELETE FROM journal_entries WHERE voucher_id NOT IN (SELECT id FROM vouchers)").execute(&mut *conn).await;
    let _ = sqlx::query("DELETE FROM payment_allocations WHERE payment_voucher_id NOT IN (SELECT id FROM vouchers) AND invoice_voucher_id NOT IN (SELECT id FROM vouchers)").execute(&mut *conn).await;

    let _ = sqlx::query("DELETE FROM voucher_items WHERE voucher_id IN (SELECT id FROM vouchers WHERE deleted_at IS NOT NULL)").execute(&mut *conn).await;
    let _ = sqlx::query("DELETE FROM stock_movements WHERE voucher_id IN (SELECT id FROM vouchers WHERE deleted_at IS NOT NULL)").execute(&mut *conn).await;
    let _ = sqlx::query("DELETE FROM journal_entries WHERE voucher_id IN (SELECT id FROM vouchers WHERE deleted_at IS NOT NULL)").execute(&mut *conn).await;
    let _ = sqlx::query("DELETE FROM payment_allocations WHERE payment_voucher_id IN (SELECT id FROM vouchers WHERE deleted_at IS NOT NULL) OR invoice_voucher_id IN (SELECT id FROM vouchers WHERE deleted_at IS NOT NULL)").execute(&mut *conn).await;

    // Custom order children cleanup
    let _ = sqlx::query("DELETE FROM custom_order_materials WHERE order_id NOT IN (SELECT id FROM custom_orders) OR order_id IN (SELECT id FROM custom_orders WHERE deleted_at IS NOT NULL)").execute(&mut *conn).await;
    let _ = sqlx::query("DELETE FROM custom_order_purchases WHERE order_id NOT IN (SELECT id FROM custom_orders) OR order_id IN (SELECT id FROM custom_orders WHERE deleted_at IS NOT NULL)").execute(&mut *conn).await;
    let _ = sqlx::query("DELETE FROM custom_order_services WHERE order_id NOT IN (SELECT id FROM custom_orders) OR order_id IN (SELECT id FROM custom_orders WHERE deleted_at IS NOT NULL)").execute(&mut *conn).await;

    // Service order children cleanup
    let _ = sqlx::query("DELETE FROM service_order_parts WHERE order_id NOT IN (SELECT id FROM service_orders) OR order_id IN (SELECT id FROM service_orders WHERE deleted_at IS NOT NULL)").execute(&mut *conn).await;
    let _ = sqlx::query("DELETE FROM service_order_labour WHERE order_id NOT IN (SELECT id FROM service_orders) OR order_id IN (SELECT id FROM service_orders WHERE deleted_at IS NOT NULL)").execute(&mut *conn).await;
    let _ = sqlx::query("DELETE FROM service_order_status_log WHERE order_id NOT IN (SELECT id FROM service_orders) OR order_id IN (SELECT id FROM service_orders WHERE deleted_at IS NOT NULL)").execute(&mut *conn).await;

    // Product unit conversions cleanup
    let _ = sqlx::query("DELETE FROM product_unit_conversions WHERE product_id NOT IN (SELECT id FROM products) OR product_id IN (SELECT id FROM products WHERE deleted_at IS NOT NULL)").execute(&mut *conn).await;

    let _ = sqlx::query(
        "DELETE FROM voucher_items WHERE id IN (SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY voucher_id, COALESCE(product_id, ''), COALESCE(service_id, ''), COALESCE(description, ''), rate, final_quantity, amount ORDER BY id DESC) as rn FROM voucher_items) WHERE rn > 1)"
    ).execute(&mut *conn).await;
    let _ = sqlx::query(
        "DELETE FROM stock_movements WHERE id IN (SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY voucher_id, product_id, movement_type, quantity, rate, amount ORDER BY id DESC) as rn FROM stock_movements) WHERE rn > 1)"
    ).execute(&mut *conn).await;
    let _ = sqlx::query(
        "DELETE FROM journal_entries WHERE id IN (SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY voucher_id, account_id, debit, credit, COALESCE(narration, '') ORDER BY id DESC) as rn FROM journal_entries) WHERE rn > 1)"
    ).execute(&mut *conn).await;
    let _ = sqlx::query(
        "DELETE FROM product_unit_conversions WHERE id IN (SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY product_id, unit_id ORDER BY id DESC) as rn FROM product_unit_conversions) WHERE rn > 1)"
    ).execute(&mut *conn).await;
}

#[allow(dead_code)]
async fn cleanup_remote_duplicate_child_records(conn: &libsql::Connection) {
    let cleanups = [
        "DELETE FROM voucher_items WHERE voucher_id NOT IN (SELECT id FROM vouchers)",
        "DELETE FROM stock_movements WHERE voucher_id NOT IN (SELECT id FROM vouchers)",
        "DELETE FROM journal_entries WHERE voucher_id NOT IN (SELECT id FROM vouchers)",
        "DELETE FROM payment_allocations WHERE payment_voucher_id NOT IN (SELECT id FROM vouchers) AND invoice_voucher_id NOT IN (SELECT id FROM vouchers)",
        "DELETE FROM voucher_items WHERE voucher_id IN (SELECT id FROM vouchers WHERE deleted_at IS NOT NULL)",
        "DELETE FROM stock_movements WHERE voucher_id IN (SELECT id FROM vouchers WHERE deleted_at IS NOT NULL)",
        "DELETE FROM journal_entries WHERE voucher_id IN (SELECT id FROM vouchers WHERE deleted_at IS NOT NULL)",
        "DELETE FROM payment_allocations WHERE payment_voucher_id IN (SELECT id FROM vouchers WHERE deleted_at IS NOT NULL) OR invoice_voucher_id IN (SELECT id FROM vouchers WHERE deleted_at IS NOT NULL)",
        "DELETE FROM custom_order_materials WHERE order_id NOT IN (SELECT id FROM custom_orders) OR order_id IN (SELECT id FROM custom_orders WHERE deleted_at IS NOT NULL)",
        "DELETE FROM custom_order_purchases WHERE order_id NOT IN (SELECT id FROM custom_orders) OR order_id IN (SELECT id FROM custom_orders WHERE deleted_at IS NOT NULL)",
        "DELETE FROM custom_order_services WHERE order_id NOT IN (SELECT id FROM custom_orders) OR order_id IN (SELECT id FROM custom_orders WHERE deleted_at IS NOT NULL)",
        "DELETE FROM service_order_parts WHERE order_id NOT IN (SELECT id FROM service_orders) OR order_id IN (SELECT id FROM service_orders WHERE deleted_at IS NOT NULL)",
        "DELETE FROM service_order_labour WHERE order_id NOT IN (SELECT id FROM service_orders) OR order_id IN (SELECT id FROM service_orders WHERE deleted_at IS NOT NULL)",
        "DELETE FROM service_order_status_log WHERE order_id NOT IN (SELECT id FROM service_orders) OR order_id IN (SELECT id FROM service_orders WHERE deleted_at IS NOT NULL)",
        "DELETE FROM product_unit_conversions WHERE product_id NOT IN (SELECT id FROM products) OR product_id IN (SELECT id FROM products WHERE deleted_at IS NOT NULL)",
        "DELETE FROM voucher_items WHERE id IN (SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY voucher_id, COALESCE(product_id, ''), COALESCE(service_id, ''), COALESCE(description, ''), rate, final_quantity, amount ORDER BY id DESC) as rn FROM voucher_items) WHERE rn > 1)",
        "DELETE FROM stock_movements WHERE id IN (SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY voucher_id, product_id, movement_type, quantity, rate, amount ORDER BY id DESC) as rn FROM stock_movements) WHERE rn > 1)",
        "DELETE FROM journal_entries WHERE id IN (SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY voucher_id, account_id, debit, credit, COALESCE(narration, '') ORDER BY id DESC) as rn FROM journal_entries) WHERE rn > 1)",
        "DELETE FROM product_unit_conversions WHERE id IN (SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY product_id, unit_id ORDER BY id DESC) as rn FROM product_unit_conversions) WHERE rn > 1)",
    ];
    for sql in cleanups {
        if let Err(e) = conn.execute(sql, ()).await {
            eprintln!("[CloudSync] Remote cleanup warning ({}): {}", sql, e);
        }
    }
}

fn child_parent_col_indices(table: &str, col_names: &[String]) -> Vec<usize> {
    let target_cols: &[&str] = if table == "payment_allocations" {
        &["payment_voucher_id", "invoice_voucher_id"]
    } else if matches!(
        table,
        "custom_order_materials"
            | "custom_order_purchases"
            | "custom_order_services"
            | "service_order_parts"
            | "service_order_labour"
            | "service_order_status_log"
    ) {
        &["order_id"]
    } else if table == "product_unit_conversions" {
        &["product_id"]
    } else if matches!(table, "voucher_items" | "journal_entries" | "stock_movements") {
        &["voucher_id"]
    } else {
        &[]
    };
    target_cols
        .iter()
        .filter_map(|target| col_names.iter().position(|c| c == target))
        .collect()
}

fn child_parent_where_clause(table: &str, chunk_list: &str) -> String {
    if table == "payment_allocations" {
        format!(
            "payment_voucher_id IN ({0}) OR invoice_voucher_id IN ({0})",
            chunk_list
        )
    } else if matches!(
        table,
        "custom_order_materials"
            | "custom_order_purchases"
            | "custom_order_services"
            | "service_order_parts"
            | "service_order_labour"
            | "service_order_status_log"
    ) {
        format!("order_id IN ({})", chunk_list)
    } else if table == "product_unit_conversions" {
        format!("product_id IN ({})", chunk_list)
    } else {
        format!("voucher_id IN ({})", chunk_list)
    }
}

async fn fetch_remote_child_pks_for_parents(
    table: &str,
    parent_ids: &[String],
    conn: &libsql::Connection,
) -> Result<HashSet<String>, String> {
    let mut pks = HashSet::new();
    for chunk in parent_ids.chunks(40) {
        let chunk_list = quote_sql_list(chunk);
        let where_clause = child_parent_where_clause(table, &chunk_list);
        let sql = format!("SELECT CAST(id AS TEXT) FROM {} WHERE {}", table, where_clause);
        let mut rows = conn
            .query(&sql, ())
            .await
            .map_err(|e| format!("Failed querying remote child PKs on {}: {}", table, e))?;
        loop {
            match rows.next().await {
                Ok(Some(r)) => {
                    let pk = val_to_string(r.get_value(0));
                    if !pk.is_empty() {
                        pks.insert(pk);
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    return Err(format!(
                        "Stream error querying remote child PKs on {}: {}",
                        table, e
                    ));
                }
            }
        }
    }
    Ok(pks)
}

async fn filter_parents_not_edited_since(
    table: &str,
    parent_ids: &[String],
    sync_started_at: &str,
    local_conn: &mut sqlx::SqliteConnection,
) -> Vec<String> {
    if parent_ids.is_empty() {
        return Vec::new();
    }
    let parent_table = if matches!(
        table,
        "custom_order_materials" | "custom_order_purchases" | "custom_order_services"
    ) {
        "custom_orders"
    } else if matches!(
        table,
        "service_order_parts" | "service_order_labour" | "service_order_status_log"
    ) {
        "service_orders"
    } else if table == "product_unit_conversions" {
        "products"
    } else {
        "vouchers"
    };

    let mut concurrent_parents: HashSet<String> = HashSet::new();
    for chunk in parent_ids.chunks(40) {
        let sql = format!(
            "SELECT id FROM {} WHERE id IN ({}) AND updated_at >= ?",
            parent_table,
            quote_sql_list(chunk)
        );
        if let Ok(ids) = sqlx::query_scalar::<_, String>(&sql)
            .bind(sync_started_at)
            .fetch_all(&mut *local_conn)
            .await
        {
            concurrent_parents.extend(ids);
        }
    }

    parent_ids
        .iter()
        .filter(|id| !concurrent_parents.contains(*id))
        .cloned()
        .collect()
}

async fn prune_remote_child_rows(
    table: &str,
    pushed_parent_ids: &[String],
    local_conn: &mut sqlx::SqliteConnection,
    conn: &libsql::Connection,
) -> Result<(), String> {
    if pushed_parent_ids.is_empty() {
        return Ok(());
    }

    for chunk in pushed_parent_ids.chunks(40) {
        let chunk_list = quote_sql_list(chunk);
        let where_clause = child_parent_where_clause(table, &chunk_list);
        let local_pks: HashSet<String> = sqlx::query_scalar::<_, String>(&format!(
            "SELECT id FROM {} WHERE {}",
            table, where_clause
        ))
        .fetch_all(&mut *local_conn)
        .await
        .map_err(|e| format!("Failed reading local child PKs for {}: {}", table, e))?
        .into_iter()
        .collect();

        let del_sql = if local_pks.is_empty() {
            format!("DELETE FROM {} WHERE {}", table, where_clause)
        } else {
            format!(
                "DELETE FROM {} WHERE ({}) AND id NOT IN ({})",
                table,
                where_clause,
                quote_sql_list(&local_pks.into_iter().collect::<Vec<_>>())
            )
        };
        conn.execute(&del_sql, ())
            .await
            .map_err(|e| format!("Failed pruning remote child rows on {}: {}", table, e))?;
    }
    Ok(())
}

async fn prune_local_child_rows(
    table: &str,
    pulled_parent_ids: &[String],
    pulled_child_pks: &HashSet<String>,
    local_conn: &mut sqlx::SqliteConnection,
) -> Result<usize, String> {
    if pulled_parent_ids.is_empty() {
        return Ok(0);
    }

    let kept_pks_list = if pulled_child_pks.is_empty() {
        None
    } else {
        Some(quote_sql_list(
            &pulled_child_pks.iter().cloned().collect::<Vec<_>>(),
        ))
    };

    let mut deleted: usize = 0;
    for chunk in pulled_parent_ids.chunks(40) {
        let chunk_list = quote_sql_list(chunk);
        let where_clause = child_parent_where_clause(table, &chunk_list);
        let del_sql = match &kept_pks_list {
            None => format!("DELETE FROM {} WHERE {}", table, where_clause),
            Some(kept) => format!(
                "DELETE FROM {} WHERE ({}) AND id NOT IN ({})",
                table, where_clause, kept
            ),
        };
        let res = sqlx::query(&del_sql)
            .execute(&mut *local_conn)
            .await
            .map_err(|e| format!("Failed pruning local child rows on {}: {}", table, e))?;
        deleted += res.rows_affected() as usize;
    }
    Ok(deleted)
}

fn get_child_parent_ids<'a>(
    table: &str,
    vids: &'a [String],
    co_ids: &'a [String],
    so_ids: &'a [String],
    p_ids: &'a [String],
) -> &'a [String] {
    if table == "voucher_items"
        || table == "journal_entries"
        || table == "stock_movements"
        || table == "payment_allocations"
    {
        vids
    } else if table == "custom_order_materials"
        || table == "custom_order_purchases"
        || table == "custom_order_services"
    {
        co_ids
    } else if table == "service_order_parts"
        || table == "service_order_labour"
        || table == "service_order_status_log"
    {
        so_ids
    } else if table == "product_unit_conversions" {
        p_ids
    } else {
        &[]
    }
}

pub const SYNC_TABLES: &[&str] = &[
    "company_profile",
    "users",
    "user_roles",
    "user_permissions",
    "countries",
    "currencies",
    "units",
    "price_categories",
    "product_price_list",
    "gst_tax_slabs",
    "product_groups",
    "product_brands",
    "product_colors",
    "products",
    "product_images",
    "services",
    "account_groups",
    "chart_of_accounts",
    "customers",
    "suppliers",
    "routes",
    "opening_balances",
    "vouchers",
    "voucher_items",
    "product_unit_conversions",
    "journal_entries",
    "stock_movements",
    "payment_allocations",
    "voucher_sequences",
    "voucher_settings",
    "app_settings",
    "invoice_templates",
    "employees",
    "custom_orders",
    "custom_order_materials",
    "custom_order_purchases",
    "custom_order_services",
    "service_orders",
    "service_order_parts",
    "service_order_labour",
    "service_order_status_log",
];

/// Test connection to a remote Turso/libSQL database.
pub async fn test_cloud_connection(url: &str, token: &str) -> Result<String, String> {
    let clean_url = url.trim();
    let clean_token = token.trim();

    if clean_url.is_empty() || clean_token.is_empty() {
        return Err("Database URL and Auth Token are required.".to_string());
    }

    let db = Builder::new_remote(clean_url.to_string(), clean_token.to_string())
        .build()
        .await
        .map_err(|e| format!("Failed to initialize cloud client: {}", e))?;

    let conn = db.connect().map_err(|e| format!("Connection error: {}", e))?;

    let mut rows = conn
        .query("SELECT 1", ())
        .await
        .map_err(|e| format!("Query failed: {}", e))?;

    if rows.next().await.map_err(|e| format!("Row read error: {}", e))?.is_some() {
        Ok("Connected to Turso Cloud database successfully!".to_string())
    } else {
        Err("No response received from remote database.".to_string())
    }
}

/// Initialize the cloud database schema so that all tables exist in Turso Cloud.
pub async fn bootstrap_cloud_schema(url: &str, token: &str) -> Result<String, String> {
    let clean_url = url.trim();
    let clean_token = token.trim();

    let db = Builder::new_remote(clean_url.to_string(), clean_token.to_string())
        .build()
        .await
        .map_err(|e| format!("Failed to connect to cloud database: {}", e))?;

    let conn = db.connect().map_err(|e| format!("Connection error: {}", e))?;

    let schema_statements: &[&str] = &[
        r#"CREATE TABLE IF NOT EXISTS company_profile (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            company_name TEXT NOT NULL,
            business_type TEXT,
            address_line1 TEXT,
            address_line2 TEXT,
            address_line3 TEXT,
            city TEXT,
            state TEXT,
            pincode TEXT,
            country TEXT,
            phone TEXT,
            email TEXT,
            website TEXT,
            gstin TEXT,
            pan TEXT,
            cin TEXT,
            logo_data TEXT,
            bank_name TEXT,
            bank_account_no TEXT,
            bank_ifsc TEXT,
            bank_branch TEXT,
            terms_and_conditions TEXT,
            base_currency TEXT DEFAULT 'INR',
            currency_display TEXT DEFAULT 'symbol',
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
        , lut_no TEXT)"#,
        r#"CREATE TABLE IF NOT EXISTS users (
            id TEXT PRIMARY KEY,
            username TEXT UNIQUE NOT NULL,
            password_hash TEXT NOT NULL,
            full_name TEXT,
            role TEXT DEFAULT 'user',
            is_active INTEGER DEFAULT 1,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            last_login DATETIME
        )"#,
        r#"CREATE TABLE IF NOT EXISTS countries (
            id TEXT PRIMARY KEY,
            name TEXT UNIQUE NOT NULL,
            code TEXT UNIQUE NOT NULL
        )"#,
        r#"CREATE TABLE IF NOT EXISTS currencies (
            id TEXT PRIMARY KEY,
            code TEXT UNIQUE NOT NULL,
            name TEXT NOT NULL,
            symbol TEXT,
            country TEXT
        )"#,
        r#"CREATE TABLE IF NOT EXISTS units (
            id TEXT PRIMARY KEY,
            name TEXT UNIQUE NOT NULL,
            symbol TEXT NOT NULL,
            is_default INTEGER DEFAULT 0,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
        )"#,
        r#"CREATE TABLE IF NOT EXISTS price_categories (
            id          TEXT PRIMARY KEY,
            name        TEXT UNIQUE NOT NULL,
            description TEXT,
            is_default  INTEGER DEFAULT 0,
            is_active   INTEGER DEFAULT 1,
            sort_order  INTEGER DEFAULT 0,
            created_at  DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at  DATETIME DEFAULT CURRENT_TIMESTAMP
        )"#,
        r#"CREATE TABLE IF NOT EXISTS product_price_list (
            id                TEXT PRIMARY KEY,
            price_category_id TEXT NOT NULL,
            product_id        TEXT NOT NULL,
            unit_id           TEXT NOT NULL,
            sales_rate        REAL NOT NULL DEFAULT 0,
            is_active         INTEGER DEFAULT 1,
            updated_at        DATETIME DEFAULT CURRENT_TIMESTAMP,
            UNIQUE (price_category_id, product_id, unit_id),
            FOREIGN KEY (price_category_id) REFERENCES price_categories(id) ON DELETE CASCADE,
            FOREIGN KEY (product_id) REFERENCES products(id) ON DELETE CASCADE,
            FOREIGN KEY (unit_id) REFERENCES units(id)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS gst_tax_slabs (
            id            TEXT PRIMARY KEY,
            name          TEXT NOT NULL,
            is_dynamic    INTEGER DEFAULT 0,
            fixed_rate    REAL DEFAULT 0,
            threshold     REAL DEFAULT 0,
            below_rate    REAL DEFAULT 0,
            above_rate    REAL DEFAULT 0,
            is_active     INTEGER DEFAULT 1,
            created_at    DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at    DATETIME DEFAULT CURRENT_TIMESTAMP
        )"#,
        r#"CREATE TABLE IF NOT EXISTS product_groups (
            id TEXT PRIMARY KEY,
            name TEXT UNIQUE NOT NULL,
            description TEXT,
            is_active INTEGER DEFAULT 1,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            deleted_at DATETIME
        )"#,
        r#"CREATE TABLE IF NOT EXISTS product_brands (
            id TEXT PRIMARY KEY,
            name TEXT UNIQUE NOT NULL,
            description TEXT,
            is_active INTEGER DEFAULT 1,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            deleted_at DATETIME
        )"#,
        r#"CREATE TABLE IF NOT EXISTS product_colors (
            id TEXT PRIMARY KEY,
            name TEXT UNIQUE NOT NULL,
            hex_code TEXT,
            description TEXT,
            is_active INTEGER DEFAULT 1,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            deleted_at DATETIME
        )"#,
        r#"CREATE TABLE IF NOT EXISTS products (
            id TEXT PRIMARY KEY,
            code TEXT UNIQUE NOT NULL,
            name TEXT NOT NULL,
            group_id TEXT,
            unit_id TEXT NOT NULL,
            purchase_rate REAL NOT NULL,
            sales_rate REAL NOT NULL,
            mrp REAL NOT NULL,
            barcode TEXT,
            brand_id TEXT REFERENCES product_brands(id),
            part_number TEXT,
            supplier_id TEXT REFERENCES chart_of_accounts(id),
            is_master INTEGER NOT NULL DEFAULT 0,
            parent_product_id TEXT REFERENCES products(id),
            vehicle_make TEXT,
            vehicle_odometer REAL,
            vehicle_fuel_type TEXT,
            vehicle_transmission TEXT,
            vehicle_owner TEXT,
            vehicle_color TEXT,
            vehicle_manufacturer TEXT,
            vehicle_model TEXT,
            vehicle_year INTEGER,
            cost REAL,
            is_margin_scheme_default INTEGER DEFAULT 0,
            is_active INTEGER DEFAULT 1,
            deleted_at DATETIME,
            deleted_by TEXT,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP, hsn_sac_code TEXT, gst_slab_id TEXT REFERENCES gst_tax_slabs(id), purchase_deduction REAL DEFAULT 0, sales_deduction REAL DEFAULT 0, color_id TEXT REFERENCES product_colors(id), serial_number TEXT, imei TEXT, warranty_months INTEGER, battery_health TEXT,
            FOREIGN KEY (group_id) REFERENCES product_groups(id),
            FOREIGN KEY (unit_id) REFERENCES units(id)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS services (
            id            TEXT PRIMARY KEY,
            code          TEXT UNIQUE NOT NULL,
            name          TEXT NOT NULL,
            description   TEXT,
            unit_id       TEXT,
            hsn_sac_code  TEXT,
            gst_slab_id   TEXT,
            sales_rate    REAL DEFAULT 0,
            purchase_rate REAL DEFAULT 0,
            is_active     INTEGER DEFAULT 1,
            created_at    DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at    DATETIME DEFAULT CURRENT_TIMESTAMP,
            deleted_at    DATETIME,
            FOREIGN KEY (unit_id) REFERENCES units(id)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS account_groups (
            id TEXT PRIMARY KEY,
            name TEXT UNIQUE NOT NULL,
            account_type TEXT NOT NULL,
            parent_group_id TEXT REFERENCES account_groups(id),
            is_system INTEGER DEFAULT 0,
            base_type TEXT,
            is_active INTEGER DEFAULT 1,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
        )"#,
        r#"CREATE TABLE IF NOT EXISTS chart_of_accounts (
            id TEXT PRIMARY KEY,
            account_code TEXT UNIQUE NOT NULL,
            account_name TEXT NOT NULL,
            account_type TEXT NOT NULL,
            account_group TEXT NOT NULL,
            description TEXT,
            opening_balance REAL DEFAULT 0.0,
            opening_balance_type TEXT DEFAULT 'Dr',
            party_id TEXT,
            party_type TEXT,
            gstin TEXT,
            address_line_1 TEXT,
            address_line_2 TEXT,
            state TEXT,
            city TEXT,
            postal_code TEXT,
            price_category_id TEXT REFERENCES price_categories(id),
            is_active INTEGER DEFAULT 1,
            is_system INTEGER DEFAULT 0,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            deleted_at DATETIME
        , phone TEXT, country TEXT)"#,
        r#"CREATE TABLE IF NOT EXISTS customers (
            id TEXT PRIMARY KEY,
            code TEXT,
            name TEXT NOT NULL,
            email TEXT,
            phone TEXT,
            is_active INTEGER DEFAULT 1,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            deleted_at DATETIME,
            currency TEXT
        , gstin TEXT, address_line_1 TEXT, address_line_2 TEXT, address_line_3 TEXT, state TEXT, city TEXT, postal_code TEXT, country TEXT, route_id TEXT REFERENCES routes(id))"#,
        r#"CREATE TABLE IF NOT EXISTS suppliers (
            id TEXT PRIMARY KEY,
            code TEXT,
            name TEXT NOT NULL,
            email TEXT,
            phone TEXT,
            is_active INTEGER DEFAULT 1,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            deleted_at DATETIME,
            currency TEXT
        , gstin TEXT, address_line_1 TEXT, address_line_2 TEXT, address_line_3 TEXT, state TEXT, city TEXT, postal_code TEXT, country TEXT, route_id TEXT REFERENCES routes(id))"#,
        r#"CREATE TABLE IF NOT EXISTS routes (
            id          TEXT PRIMARY KEY,
            name        TEXT NOT NULL UNIQUE,
            description TEXT,
            is_active   INTEGER DEFAULT 1,
            created_at  DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at  DATETIME DEFAULT CURRENT_TIMESTAMP
        )"#,
        r#"CREATE TABLE IF NOT EXISTS vouchers (
            id TEXT PRIMARY KEY,
            voucher_no TEXT UNIQUE NOT NULL,
            voucher_type TEXT NOT NULL,
            voucher_date DATE NOT NULL,
            reference TEXT,
            party_id TEXT,
            party_type TEXT,
            salesperson_id TEXT,
            account_id TEXT,
            subtotal REAL DEFAULT 0,
            discount_rate REAL DEFAULT 0,
            discount_amount REAL DEFAULT 0,
            tax_amount REAL DEFAULT 0,
            total_amount REAL DEFAULT 0,
            cgst_amount REAL DEFAULT 0,
            sgst_amount REAL DEFAULT 0,
            igst_amount REAL DEFAULT 0,
            grand_total REAL DEFAULT 0,
            tax_inclusive INTEGER NOT NULL DEFAULT 0,
            gst_disabled INTEGER DEFAULT 0,
            narration TEXT,
            status TEXT DEFAULT 'posted',
            payment_status TEXT DEFAULT 'unpaid',
            created_from_invoice_id TEXT,
            linked_return_id TEXT,
            irn TEXT,
            ack_no TEXT,
            ack_date DATE,
            is_margin_scheme_invoice INTEGER DEFAULT 0,
            currency_id TEXT REFERENCES currencies(id),
            exchange_rate REAL DEFAULT 1.0,
            foreign_total REAL DEFAULT 0,
            price_category_id TEXT REFERENCES price_categories(id),
            metadata TEXT,
            created_by TEXT,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            deleted_at DATETIME
        , freight_charge REAL DEFAULT 0.0, round_off REAL DEFAULT 0.0)"#,
        r#"CREATE TABLE IF NOT EXISTS voucher_items (
            id TEXT PRIMARY KEY,
            voucher_id TEXT NOT NULL,
            product_id TEXT,
            service_id TEXT,
            ledger_id TEXT,
            item_type TEXT DEFAULT 'product',
            description TEXT,
            initial_quantity REAL NOT NULL,
            count INTEGER NOT NULL,
            deduction_per_unit REAL DEFAULT 0,
            final_quantity REAL,
            unit_id TEXT,
            base_quantity REAL,
            rate REAL NOT NULL,
            amount REAL NOT NULL,
            net_amount REAL DEFAULT 0,
            original_amount REAL DEFAULT 0,
            discount_percent REAL DEFAULT 0,
            discount_amount REAL DEFAULT 0,
            invoice_discount_amount REAL DEFAULT 0,
            tax_rate REAL DEFAULT 0,
            tax_amount REAL DEFAULT 0,
            cgst_rate REAL DEFAULT 0,
            sgst_rate REAL DEFAULT 0,
            igst_rate REAL DEFAULT 0,
            cgst_amount REAL DEFAULT 0,
            sgst_amount REAL DEFAULT 0,
            igst_amount REAL DEFAULT 0,
            hsn_sac_code TEXT,
            gst_slab_id TEXT,
            resolved_gst_rate REAL DEFAULT 0,
            is_margin_scheme INTEGER DEFAULT 0,
            purchase_cost REAL DEFAULT 0,
            margin_amount REAL DEFAULT 0,
            remarks TEXT,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (voucher_id) REFERENCES vouchers(id) ON DELETE CASCADE,
            FOREIGN KEY (product_id) REFERENCES products(id),
            FOREIGN KEY (service_id) REFERENCES services(id)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS product_unit_conversions (
            id TEXT PRIMARY KEY,
            product_id TEXT NOT NULL,
            unit_id TEXT NOT NULL,
            factor_to_base REAL NOT NULL,
            purchase_rate REAL NOT NULL DEFAULT 0,
            sales_rate REAL NOT NULL DEFAULT 0,
            is_default_sale INTEGER DEFAULT 0,
            is_default_purchase INTEGER DEFAULT 0,
            is_default_report INTEGER DEFAULT 0,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(product_id, unit_id),
            FOREIGN KEY (product_id) REFERENCES products(id) ON DELETE CASCADE,
            FOREIGN KEY (unit_id) REFERENCES units(id)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS journal_entries (
            id TEXT PRIMARY KEY,
            voucher_id TEXT NOT NULL,
            account_id TEXT NOT NULL,
            debit REAL DEFAULT 0,
            credit REAL DEFAULT 0,
            foreign_debit REAL DEFAULT 0,
            foreign_credit REAL DEFAULT 0,
            currency_id TEXT,
            exchange_rate REAL DEFAULT 1.0,
            is_manual INTEGER DEFAULT 0,
            narration TEXT,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (voucher_id) REFERENCES vouchers(id) ON DELETE CASCADE,
            FOREIGN KEY (account_id) REFERENCES chart_of_accounts(id)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS stock_movements (
            id TEXT PRIMARY KEY,
            voucher_id TEXT NOT NULL,
            product_id TEXT NOT NULL,
            movement_type TEXT NOT NULL,
            quantity REAL NOT NULL,
            count INTEGER DEFAULT 0,
            rate REAL NOT NULL,
            amount REAL NOT NULL,
            cost_rate REAL DEFAULT 0,
            cost_amount REAL DEFAULT 0,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (voucher_id) REFERENCES vouchers(id) ON DELETE CASCADE,
            FOREIGN KEY (product_id) REFERENCES products(id)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS payment_allocations (
            id TEXT PRIMARY KEY,
            payment_voucher_id TEXT NOT NULL,
            invoice_voucher_id TEXT NOT NULL,
            allocated_amount REAL NOT NULL,
            allocation_date DATE NOT NULL DEFAULT CURRENT_DATE,
            remarks TEXT,
            party_id TEXT,
            party_type TEXT,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP, exchange_rate REAL DEFAULT 1.0, forex_difference REAL DEFAULT 0,
            FOREIGN KEY (payment_voucher_id) REFERENCES vouchers(id) ON DELETE CASCADE,
            FOREIGN KEY (invoice_voucher_id) REFERENCES vouchers(id) ON DELETE CASCADE
        )"#,
        r#"CREATE TABLE IF NOT EXISTS voucher_sequences (
            id TEXT PRIMARY KEY,
            voucher_type TEXT UNIQUE NOT NULL,
            prefix TEXT NOT NULL DEFAULT '',
            suffix TEXT NOT NULL DEFAULT '',
            separator TEXT NOT NULL DEFAULT '-',
            next_number INTEGER DEFAULT 1,
            padding INTEGER DEFAULT 4,
            include_financial_year INTEGER DEFAULT 0,
            reset_yearly INTEGER DEFAULT 0
        )"#,
        r#"CREATE TABLE IF NOT EXISTS employees (
            id TEXT PRIMARY KEY,
            user_id TEXT,
            account_id TEXT,
            code TEXT UNIQUE,
            name TEXT NOT NULL,
            designation TEXT,
            phone TEXT,
            email TEXT,
            address TEXT,
            joining_date DATE,
            status TEXT DEFAULT 'active',
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            deleted_at DATETIME, account_group TEXT,
            FOREIGN KEY (user_id) REFERENCES users(id),
            FOREIGN KEY (account_id) REFERENCES chart_of_accounts(id)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS user_roles (
            id TEXT PRIMARY KEY,
            name TEXT UNIQUE NOT NULL,
            is_builtin INTEGER DEFAULT 0,
            permissions TEXT NOT NULL DEFAULT '{}',
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
        )"#,
        r#"CREATE TABLE IF NOT EXISTS user_permissions (
            user_id TEXT PRIMARY KEY,
            role_id TEXT NOT NULL DEFAULT 'user',
            overrides TEXT NOT NULL DEFAULT '{}',
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
        )"#,
        r#"CREATE TABLE IF NOT EXISTS voucher_settings (
            voucher_type TEXT PRIMARY KEY,
            settings TEXT NOT NULL,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
        )"#,
        r#"CREATE TABLE IF NOT EXISTS app_settings (
            id TEXT PRIMARY KEY,
            setting_key TEXT UNIQUE NOT NULL,
            setting_value TEXT,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
        )"#,
        r#"CREATE TABLE IF NOT EXISTS opening_balances (
            id TEXT PRIMARY KEY,
            account_id TEXT NOT NULL,
            opening_debit REAL DEFAULT 0,
            opening_credit REAL DEFAULT 0,
            financial_year TEXT NOT NULL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(account_id, financial_year),
            FOREIGN KEY (account_id) REFERENCES chart_of_accounts(id)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS product_images (
            id TEXT PRIMARY KEY,
            product_id TEXT NOT NULL,
            image_path TEXT NOT NULL,
            display_order INTEGER NOT NULL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (product_id) REFERENCES products(id) ON DELETE CASCADE
        )"#,
        r#"CREATE TABLE IF NOT EXISTS invoice_templates (
            id TEXT PRIMARY KEY,
            template_number TEXT UNIQUE NOT NULL,
            name TEXT NOT NULL,
            description TEXT,
            voucher_type TEXT NOT NULL,
            template_format TEXT NOT NULL,
            design_mode TEXT NOT NULL,
            layout_config TEXT,
            header_html TEXT,
            body_html TEXT,
            footer_html TEXT,
            styles_css TEXT,
            show_logo INTEGER DEFAULT 1,
            show_company_address INTEGER DEFAULT 1,
            show_party_name INTEGER DEFAULT 1,
            show_party_address INTEGER DEFAULT 1,
            table_row_padding INTEGER DEFAULT 8,
            show_bank_details INTEGER DEFAULT 1,
            show_gstin INTEGER DEFAULT 1,
            show_item_images INTEGER DEFAULT 0,
            show_item_hsn INTEGER DEFAULT 0,
            show_qr_code INTEGER DEFAULT 0,
            show_signature INTEGER DEFAULT 1,
            show_terms INTEGER DEFAULT 1,
            show_less_column INTEGER DEFAULT 1,
            show_discount_column INTEGER DEFAULT 0,
            show_amount_column INTEGER DEFAULT 1,
            show_balance_section INTEGER DEFAULT 1,
            show_freight_charge INTEGER DEFAULT 1,
            auto_print INTEGER DEFAULT 0,
            copies INTEGER DEFAULT 1,
            is_default INTEGER DEFAULT 0,
            is_active INTEGER DEFAULT 1,
            letterhead_data TEXT,
            use_letterhead INTEGER DEFAULT 0,
            letterhead_margin_top REAL DEFAULT 45.0,
            letterhead_margin_bottom REAL DEFAULT 25.0,
            header_title TEXT,
            bill_note TEXT,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
        )"#,
        r#"CREATE TABLE IF NOT EXISTS custom_orders (
            id                  TEXT PRIMARY KEY,
            order_no            TEXT UNIQUE NOT NULL,
            order_date          DATE NOT NULL,
            delivery_date       DATE,
            customer_id         TEXT NOT NULL,
            status              TEXT DEFAULT 'pending',
            finished_item_name  TEXT NOT NULL,
            finished_item_qty   REAL DEFAULT 1,
            finished_item_unit  TEXT,
            sale_price          REAL DEFAULT 0,
            advance_amount      REAL DEFAULT 0,
            advance_voucher_id  TEXT,
            total_material_cost REAL DEFAULT 0,
            total_purchase_cost REAL DEFAULT 0,
            total_service_cost  REAL DEFAULT 0,
            total_job_cost      REAL DEFAULT 0,
            final_invoice_id    TEXT,
            reference           TEXT,
            narration           TEXT,
            created_by          TEXT,
            created_at          DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at          DATETIME DEFAULT CURRENT_TIMESTAMP,
            deleted_at          DATETIME,
            FOREIGN KEY (customer_id) REFERENCES chart_of_accounts(id)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS custom_order_materials (
            id               TEXT PRIMARY KEY,
            order_id         TEXT NOT NULL,
            product_id       TEXT NOT NULL,
            description      TEXT,
            quantity         REAL NOT NULL,
            unit_id          TEXT NOT NULL,
            rate             REAL NOT NULL,
            amount           REAL NOT NULL,
            stock_journal_id TEXT,
            created_at       DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (order_id)   REFERENCES custom_orders(id) ON DELETE CASCADE,
            FOREIGN KEY (product_id) REFERENCES products(id),
            FOREIGN KEY (unit_id)    REFERENCES units(id)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS custom_order_purchases (
            id              TEXT PRIMARY KEY,
            order_id        TEXT NOT NULL,
            description     TEXT NOT NULL,
            supplier_id     TEXT,
            quantity        REAL NOT NULL DEFAULT 1,
            unit_id         TEXT,
            rate            REAL NOT NULL DEFAULT 0,
            amount          REAL NOT NULL,
            expense_account TEXT,
            purchase_date   DATE,
            voucher_id      TEXT,
            created_at      DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (order_id) REFERENCES custom_orders(id) ON DELETE CASCADE
        )"#,
        r#"CREATE TABLE IF NOT EXISTS custom_order_services (
            id              TEXT PRIMARY KEY,
            order_id        TEXT NOT NULL,
            service_name    TEXT NOT NULL,
            service_cost    REAL NOT NULL,
            service_account TEXT,
            notes           TEXT,
            created_at      DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (order_id) REFERENCES custom_orders(id) ON DELETE CASCADE
        )"#,
        r#"CREATE TABLE IF NOT EXISTS service_orders (
            id                   TEXT PRIMARY KEY,
            order_no             TEXT UNIQUE NOT NULL,
            order_date           DATE NOT NULL,
            expected_date        DATE,
            customer_id          TEXT NOT NULL,
            device_brand         TEXT,
            device_model         TEXT,
            device_imei          TEXT,
            device_color         TEXT,
            device_condition     TEXT,
            security_pin_pattern TEXT,
            complaint            TEXT NOT NULL,
            technician_notes     TEXT,
            assigned_to          TEXT,
            commission_type      TEXT DEFAULT 'percentage',
            commission_rate      REAL DEFAULT 0,
            commission_amount    REAL DEFAULT 0,
            estimated_cost       REAL DEFAULT 0,
            advance_amount       REAL DEFAULT 0,
            advance_voucher_id   TEXT,
            total_parts_cost     REAL DEFAULT 0,
            total_parts_billed   REAL DEFAULT 0,
            total_labour_cost    REAL DEFAULT 0,
            discount_rate        REAL DEFAULT 0,
            discount_amount      REAL DEFAULT 0,
            total_amount         REAL DEFAULT 0,
            final_invoice_id     TEXT,
            final_invoice_no     TEXT,
            status               TEXT DEFAULT 'pending',
            created_by           TEXT,
            created_at           DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at           DATETIME DEFAULT CURRENT_TIMESTAMP,
            deleted_at           DATETIME,
            FOREIGN KEY (customer_id) REFERENCES chart_of_accounts(id),
            FOREIGN KEY (assigned_to) REFERENCES employees(id)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS service_order_parts (
            id               TEXT PRIMARY KEY,
            order_id         TEXT NOT NULL,
            product_id       TEXT NOT NULL,
            quantity         REAL NOT NULL,
            cost_price       REAL NOT NULL,
            billed_price     REAL NOT NULL,
            stock_journal_id TEXT,
            created_at       DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (order_id)   REFERENCES service_orders(id) ON DELETE CASCADE,
            FOREIGN KEY (product_id) REFERENCES products(id)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS service_order_labour (
            id          TEXT PRIMARY KEY,
            order_id    TEXT NOT NULL,
            description TEXT NOT NULL,
            amount      REAL NOT NULL,
            created_at  DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (order_id) REFERENCES service_orders(id) ON DELETE CASCADE
        )"#,
        r#"CREATE TABLE IF NOT EXISTS service_order_status_log (
            id         TEXT PRIMARY KEY,
            order_id   TEXT NOT NULL,
            old_status TEXT,
            new_status TEXT NOT NULL,
            notes      TEXT,
            changed_by TEXT,
            changed_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (order_id) REFERENCES service_orders(id) ON DELETE CASCADE
        )"#,
    ];

    for stmt in schema_statements {
        conn.execute(stmt, ())
            .await
            .map_err(|e| format!("Failed to create table: {}", e))?;
    }

    // Create indexes on timestamp, FK, and lookup columns so incremental syncs avoid full-table scans
    let index_statements = [
        "CREATE INDEX IF NOT EXISTS idx_vouchers_updated_at ON vouchers(updated_at)",
        "CREATE INDEX IF NOT EXISTS idx_vouchers_voucher_no ON vouchers(voucher_no)",
        "CREATE INDEX IF NOT EXISTS idx_voucher_items_voucher_id ON voucher_items(voucher_id)",
        "CREATE INDEX IF NOT EXISTS idx_journal_entries_voucher_id ON journal_entries(voucher_id)",
        "CREATE INDEX IF NOT EXISTS idx_stock_movements_voucher_id ON stock_movements(voucher_id)",
        "CREATE INDEX IF NOT EXISTS idx_payment_allocations_payment_voucher_id ON payment_allocations(payment_voucher_id)",
        "CREATE INDEX IF NOT EXISTS idx_payment_allocations_invoice_voucher_id ON payment_allocations(invoice_voucher_id)",
        "CREATE INDEX IF NOT EXISTS idx_custom_orders_updated_at ON custom_orders(updated_at)",
        "CREATE INDEX IF NOT EXISTS idx_custom_orders_order_no ON custom_orders(order_no)",
        "CREATE INDEX IF NOT EXISTS idx_custom_order_materials_order_id ON custom_order_materials(order_id)",
        "CREATE INDEX IF NOT EXISTS idx_custom_order_purchases_order_id ON custom_order_purchases(order_id)",
        "CREATE INDEX IF NOT EXISTS idx_custom_order_services_order_id ON custom_order_services(order_id)",
        "CREATE INDEX IF NOT EXISTS idx_service_orders_updated_at ON service_orders(updated_at)",
        "CREATE INDEX IF NOT EXISTS idx_service_orders_order_no ON service_orders(order_no)",
        "CREATE INDEX IF NOT EXISTS idx_service_order_parts_order_id ON service_order_parts(order_id)",
        "CREATE INDEX IF NOT EXISTS idx_service_order_labour_order_id ON service_order_labour(order_id)",
        "CREATE INDEX IF NOT EXISTS idx_service_order_status_log_order_id ON service_order_status_log(order_id)",
        "CREATE INDEX IF NOT EXISTS idx_products_updated_at ON products(updated_at)",
        "CREATE INDEX IF NOT EXISTS idx_product_unit_conversions_product_id ON product_unit_conversions(product_id)",
        "CREATE INDEX IF NOT EXISTS idx_customers_updated_at ON customers(updated_at)",
        "CREATE INDEX IF NOT EXISTS idx_suppliers_updated_at ON suppliers(updated_at)",
        "CREATE INDEX IF NOT EXISTS idx_chart_of_accounts_updated_at ON chart_of_accounts(updated_at)",
    ];
    for idx_sql in index_statements {
        let _ = conn.execute(idx_sql, ()).await;
    }
    invalidate_remote_cache(clean_url);

    Ok("Cloud schema bootstrapped successfully!".to_string())
}

async fn fetch_local_seq_seed(
    conn: &mut sqlx::SqliteConnection,
    voucher_type: &str,
) -> Option<VoucherSeqRow> {
    sqlx::query_as::<_, VoucherSeqRow>(
        "SELECT id, prefix, COALESCE(suffix, '') as suffix, COALESCE(separator, '-') as separator,
                next_number, padding, COALESCE(include_financial_year, 0) as include_financial_year,
                COALESCE(reset_yearly, 0) as reset_yearly
         FROM voucher_sequences WHERE voucher_type = ?",
    )
    .bind(voucher_type)
    .fetch_optional(conn)
    .await
    .ok()
    .flatten()
}

/// Promote any locally-saved provisional (`TMP-...`) vouchers to official sequential cloud numbers.
async fn promote_provisional_vouchers(
    local_conn: &mut sqlx::SqliteConnection,
    conn: &libsql::Connection,
) -> Result<usize, String> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT id, voucher_no, voucher_type
         FROM vouchers
         WHERE voucher_no LIKE 'TMP-%'
         ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(&mut *local_conn)
    .await
    .map_err(|e| format!("Failed to scan provisional vouchers: {}", e))?;

    let mut promoted = 0usize;
    for (id, old_no, voucher_type) in rows {
        let Some(seed) = fetch_local_seq_seed(&mut *local_conn, &voucher_type).await else {
            continue;
        };

        let (allocated_num, new_no) =
            reserve_next_cloud_number_conn(conn, &seed, &voucher_type).await?;

        sqlx::query(
            "UPDATE vouchers
             SET voucher_no = ?, updated_at = datetime('now', '+1 second')
             WHERE id = ?",
        )
        .bind(&new_no)
        .bind(&id)
        .execute(&mut *local_conn)
        .await
        .map_err(|e| format!("Failed to promote voucher {} to {}: {}", old_no, new_no, e))?;

        // Update any offline vouchers that stored the provisional number as `reference`
        let _ = sqlx::query(
            "UPDATE vouchers
             SET reference = ?, updated_at = datetime('now', '+1 second')
             WHERE reference = ?",
        )
        .bind(&new_no)
        .bind(&old_no)
        .execute(&mut *local_conn)
        .await;

        let _ = sqlx::query(
            "UPDATE voucher_sequences SET next_number = MAX(next_number, ?) WHERE voucher_type = ?",
        )
        .bind(allocated_num + 1)
        .bind(&voucher_type)
        .execute(&mut *local_conn)
        .await;

        println!("[CloudSync] Promoted provisional voucher {} -> {}", old_no, new_no);
        promoted += 1;
    }

    // Promote provisional custom orders
    let co_rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, order_no
         FROM custom_orders
         WHERE order_no LIKE 'TMP-%'
         ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(&mut *local_conn)
    .await
    .unwrap_or_default();

    for (id, old_no) in co_rows {
        let Some(seed) = fetch_local_seq_seed(&mut *local_conn, "custom_order").await else {
            continue;
        };

        let (allocated_num, new_no) =
            reserve_next_cloud_number_conn(conn, &seed, "custom_order").await?;

        sqlx::query(
            "UPDATE custom_orders
             SET order_no = ?, updated_at = datetime('now', '+1 second')
             WHERE id = ?",
        )
        .bind(&new_no)
        .bind(&id)
        .execute(&mut *local_conn)
        .await
        .map_err(|e| format!("Failed to promote custom order {} to {}: {}", old_no, new_no, e))?;

        let _ = sqlx::query(
            "UPDATE voucher_sequences SET next_number = MAX(next_number, ?) WHERE voucher_type = 'custom_order'",
        )
        .bind(allocated_num + 1)
        .execute(&mut *local_conn)
        .await;

        println!("[CloudSync] Promoted provisional custom order {} -> {}", old_no, new_no);
        promoted += 1;
    }

    // Promote provisional service orders
    let so_rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, order_no
         FROM service_orders
         WHERE order_no LIKE 'TMP-%'
         ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(&mut *local_conn)
    .await
    .unwrap_or_default();

    for (id, old_no) in so_rows {
        let Some(seed) = fetch_local_seq_seed(&mut *local_conn, "service_order").await else {
            continue;
        };

        let (allocated_num, new_no) =
            reserve_next_cloud_number_conn(conn, &seed, "service_order").await?;

        sqlx::query(
            "UPDATE service_orders
             SET order_no = ?, updated_at = datetime('now', '+1 second')
             WHERE id = ?",
        )
        .bind(&new_no)
        .bind(&id)
        .execute(&mut *local_conn)
        .await
        .map_err(|e| format!("Failed to promote service order {} to {}: {}", old_no, new_no, e))?;

        let _ = sqlx::query(
            "UPDATE voucher_sequences SET next_number = MAX(next_number, ?) WHERE voucher_type = 'service_order'",
        )
        .bind(allocated_num + 1)
        .execute(&mut *local_conn)
        .await;

        println!("[CloudSync] Promoted provisional service order {} -> {}", old_no, new_no);
        promoted += 1;
    }

    Ok(promoted)
}

/// Sync `voucher_sequences` monotonically (`MAX(local.next_number, remote.next_number)`)
/// so a slower/older PC never rolls back the shared sequence counter.
async fn sync_voucher_sequences(
    local_conn: &mut sqlx::SqliteConnection,
    conn: &libsql::Connection,
    pull_only: bool,
) -> Result<(usize, usize), String> {
    // Ensure voucher_sequences exists remotely
    let table_exists_remote: bool = {
        let mut r = conn
            .query(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='voucher_sequences'",
                (),
            )
            .await
            .map_err(|e| e.to_string())?;
        r.next().await.map_err(|e| e.to_string())?.is_some()
    };
    if !table_exists_remote {
        if let Ok(Some(ddl)) = sqlx::query_scalar::<_, String>(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name = 'voucher_sequences'",
        )
        .fetch_optional(&mut *local_conn)
        .await
        {
            conn.execute(&ddl, ())
                .await
                .map_err(|e| format!("Failed to create remote voucher_sequences: {}", e))?;
        }
    }

    #[derive(Clone)]
    struct SeqFull {
        id: String,
        voucher_type: String,
        prefix: String,
        suffix: String,
        separator: String,
        next_number: i64,
        padding: i64,
        include_fy: i64,
        reset_yearly: i64,
    }

    let mut remote_map: HashMap<String, SeqFull> = HashMap::new();
    let mut r_rows = conn
        .query(
            "SELECT id, voucher_type, prefix, COALESCE(suffix, ''), COALESCE(separator, '-'),
                    next_number, padding, COALESCE(include_financial_year, 0), COALESCE(reset_yearly, 0)
             FROM voucher_sequences",
            (),
        )
        .await
        .map_err(|e| format!("Failed to query remote voucher_sequences: {}", e))?;
    loop {
        match r_rows.next().await {
            Ok(Some(r)) => {
                let vtype = val_to_string(r.get_value(1));
                if vtype.is_empty() {
                    continue;
                }
                remote_map.insert(
                    vtype.clone(),
                    SeqFull {
                        id: val_to_string(r.get_value(0)),
                        voucher_type: vtype,
                        prefix: val_to_string(r.get_value(2)),
                        suffix: val_to_string(r.get_value(3)),
                        separator: {
                            let s = val_to_string(r.get_value(4));
                            if s.is_empty() { "-".to_string() } else { s }
                        },
                        next_number: val_to_i64(r.get_value(5)),
                        padding: val_to_i64(r.get_value(6)),
                        include_fy: val_to_i64(r.get_value(7)),
                        reset_yearly: val_to_i64(r.get_value(8)),
                    },
                );
            }
            Ok(None) => break,
            Err(e) => {
                return Err(format!(
                    "Stream error reading remote voucher_sequences: {}",
                    e
                ))
            }
        }
    }

    let local_rows = sqlx::query(
        "SELECT id, voucher_type, prefix, COALESCE(suffix, '') as suffix, COALESCE(separator, '-') as separator,
                next_number, padding, COALESCE(include_financial_year, 0) as include_financial_year,
                COALESCE(reset_yearly, 0) as reset_yearly
         FROM voucher_sequences",
    )
    .fetch_all(&mut *local_conn)
    .await
    .map_err(|e| format!("Failed to query local voucher_sequences: {}", e))?;

    let mut local_map: HashMap<String, SeqFull> = HashMap::new();
    for r in local_rows {
        let vtype: String = r.get("voucher_type");
        local_map.insert(
            vtype.clone(),
            SeqFull {
                id: r.get("id"),
                voucher_type: vtype,
                prefix: r.get("prefix"),
                suffix: r.get("suffix"),
                separator: r.get("separator"),
                next_number: r.get("next_number"),
                padding: r.get("padding"),
                include_fy: r.get("include_financial_year"),
                reset_yearly: r.get("reset_yearly"),
            },
        );
    }

    let mut pushed = 0usize;
    let mut pulled = 0usize;

    let upsert_seq_sql = "INSERT INTO voucher_sequences
         (id, voucher_type, prefix, suffix, separator, next_number, padding, include_financial_year, reset_yearly)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(voucher_type) DO UPDATE SET
            prefix = excluded.prefix,
            suffix = excluded.suffix,
            separator = excluded.separator,
            next_number = CASE WHEN ? THEN excluded.next_number ELSE MAX(voucher_sequences.next_number, excluded.next_number) END,
            padding = excluded.padding,
            include_financial_year = excluded.include_financial_year,
            reset_yearly = excluded.reset_yearly";

    if pull_only {
        for rem in remote_map.values() {
            sqlx::query(upsert_seq_sql)
                .bind(&rem.id)
                .bind(&rem.voucher_type)
                .bind(&rem.prefix)
                .bind(&rem.suffix)
                .bind(&rem.separator)
                .bind(rem.next_number)
                .bind(rem.padding)
                .bind(rem.include_fy)
                .bind(rem.reset_yearly)
                .bind(true)
                .execute(&mut *local_conn)
                .await
                .map_err(|e| format!("Failed to pull voucher_sequence {}: {}", rem.voucher_type, e))?;
            pulled += 1;
        }
        return Ok((0, pulled));
    }

    // Push local-only sequences
    for (vtype, loc) in &local_map {
        if !remote_map.contains_key(vtype) {
            if conn
                .execute(
                    "INSERT OR IGNORE INTO voucher_sequences
                     (id, voucher_type, prefix, suffix, separator, next_number, padding, include_financial_year, reset_yearly)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    vec![
                        libsql::Value::Text(loc.id.clone()),
                        libsql::Value::Text(loc.voucher_type.clone()),
                        libsql::Value::Text(loc.prefix.clone()),
                        libsql::Value::Text(loc.suffix.clone()),
                        libsql::Value::Text(loc.separator.clone()),
                        libsql::Value::Integer(loc.next_number),
                        libsql::Value::Integer(loc.padding),
                        libsql::Value::Integer(loc.include_fy),
                        libsql::Value::Integer(loc.reset_yearly),
                    ],
                )
                .await
                .is_ok()
            {
                pushed += 1;
            }
        }
    }

    // Pull remote-only sequences & merge matching ones monotonically
    for (vtype, rem) in &remote_map {
        match local_map.get(vtype) {
            None => {
                if sqlx::query(upsert_seq_sql)
                    .bind(&rem.id)
                    .bind(&rem.voucher_type)
                    .bind(&rem.prefix)
                    .bind(&rem.suffix)
                    .bind(&rem.separator)
                    .bind(rem.next_number)
                    .bind(rem.padding)
                    .bind(rem.include_fy)
                    .bind(rem.reset_yearly)
                    .bind(false)
                    .execute(&mut *local_conn)
                    .await
                    .is_ok()
                {
                    pulled += 1;
                }
            }
            Some(loc) => {
                let merged = loc.next_number.max(rem.next_number);
                if merged > rem.next_number {
                    if conn
                        .execute(
                            "UPDATE voucher_sequences SET next_number = MAX(next_number, ?) WHERE voucher_type = ?",
                            vec![
                                libsql::Value::Integer(merged),
                                libsql::Value::Text(vtype.clone()),
                            ],
                        )
                        .await
                        .is_ok()
                    {
                        pushed += 1;
                    }
                }
                if merged > loc.next_number {
                    if sqlx::query(
                        "UPDATE voucher_sequences SET next_number = MAX(next_number, ?) WHERE voucher_type = ?",
                    )
                    .bind(merged)
                    .bind(vtype)
                    .execute(&mut *local_conn)
                    .await
                    .is_ok()
                    {
                        pulled += 1;
                    }
                }
            }
        }
    }

    Ok((pushed, pulled))
}

/// Perform a full two-way synchronization run between local SQLite and Turso Cloud.
pub async fn sync_company_data(
    pool: &SqlitePool,
    url: &str,
    token: &str,
    last_synced_at: Option<&str>,
) -> Result<SyncReport, String> {
    sync_company_with_cursor(pool, url, token, last_synced_at, 0, false).await
}

/// Synchronization with explicit `pull_only` support (used when joining a cloud company on a new PC).
pub async fn sync_company_data_with_mode(
    pool: &SqlitePool,
    url: &str,
    token: &str,
    last_synced_at: Option<&str>,
    pull_only: bool,
) -> Result<SyncReport, String> {
    sync_company_with_cursor(pool, url, token, last_synced_at, 0, pull_only).await
}

/// Full synchronization engine combining:
/// 1. Provisional `TMP-` voucher promotion + monotonic `voucher_sequences` merge
/// 2. Server-side `_cloud_sync_log` monotonic `seq` changelog (catches offline-delayed pushes)
/// 3. Single-query table count reconciliation (heals any missing rows automatically)
/// 4. 120s timestamp lookback + voucher-child consistency + collision guards
pub async fn sync_company_with_cursor(
    pool: &SqlitePool,
    url: &str,
    token: &str,
    last_synced_at: Option<&str>,
    last_remote_seq: i64,
    pull_only: bool,
) -> Result<SyncReport, String> {
    sync_company_with_options(
        pool,
        url,
        token,
        last_synced_at,
        last_remote_seq,
        pull_only,
        true,
    )
    .await
}

/// Synchronization with explicit control over whether to run full `COUNT(*)` reconciliation.
pub async fn sync_company_with_options(
    pool: &SqlitePool,
    url: &str,
    token: &str,
    last_synced_at: Option<&str>,
    last_remote_seq: i64,
    pull_only: bool,
    reconcile_counts: bool,
) -> Result<SyncReport, String> {
    let clean_url = url.trim();
    let clean_token = token.trim();

    if clean_url.is_empty() || clean_token.is_empty() {
        return Err("Database URL and Auth Token are required for synchronization.".to_string());
    }

    let db = Builder::new_remote(clean_url.to_string(), clean_token.to_string())
        .build()
        .await
        .map_err(|e| format!("Failed to initialize cloud database: {}", e))?;

    let conn = db.connect().map_err(|e| format!("Failed to connect to cloud: {}", e))?;

    // Serialize sync runs within this app instance so background & manual syncs never overlap
    let _sync_guard = sync_mutex().lock().await;

    // Acquire a SINGLE dedicated local SQLite connection for the entire sync so
    // `PRAGMA foreign_keys = OFF` holds across every local query & upsert.
    let mut local_conn = pool
        .acquire()
        .await
        .map_err(|e| format!("Failed to acquire local SQLite connection for sync: {}", e))?;

    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut *local_conn)
        .await
        .map_err(|e| format!("Failed to disable local foreign_keys for sync: {}", e))?;
    let _ = conn.execute("PRAGMA foreign_keys = OFF", ()).await;

    let result = sync_company_with_conn(
        &mut *local_conn,
        &conn,
        clean_url,
        last_synced_at,
        last_remote_seq,
        pull_only,
        reconcile_counts,
    )
    .await;

    // Always restore foreign_keys = ON on this pooled connection before returning it
    let _ = sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&mut *local_conn)
        .await;
    let _ = conn.execute("PRAGMA foreign_keys = ON", ()).await;

    result
}

async fn sync_company_with_conn(
    local_conn: &mut sqlx::SqliteConnection,
    conn: &libsql::Connection,
    cache_key: &str,
    last_synced_at: Option<&str>,
    last_remote_seq: i64,
    pull_only: bool,
    reconcile_counts: bool,
) -> Result<SyncReport, String> {
    let mut pushed_count = 0usize;
    let mut pulled_count = 0usize;
    let mut sync_errors = 0usize;
    let mut pushed_log_count: i64 = 0;
    let mut pushed_voucher_ids: Vec<String> = Vec::new();
    let mut pulled_voucher_ids: Vec<String> = Vec::new();
    let mut pushed_custom_order_ids: Vec<String> = Vec::new();
    let mut pulled_custom_order_ids: Vec<String> = Vec::new();
    let mut pushed_service_order_ids: Vec<String> = Vec::new();
    let mut pulled_service_order_ids: Vec<String> = Vec::new();
    let mut pushed_product_ids: Vec<String> = Vec::new();
    let mut pulled_product_ids: Vec<String> = Vec::new();
    let safe_last_sync = last_synced_at.map(|s| s.trim().replace('\'', ""));
    let sync_started_at: String = sqlx::query_scalar("SELECT datetime('now')")
        .fetch_one(&mut *local_conn)
        .await
        .unwrap_or_else(|_| chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string());

    let mut cached_state = get_cached_remote_state(cache_key);

    // Ensure remote changelog exists (only once per session unless missing)
    if !cached_state.sync_log_ensured {
        conn.execute(
            "CREATE TABLE IF NOT EXISTS _cloud_sync_log (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                table_name TEXT NOT NULL,
                row_pk TEXT NOT NULL
            )",
            (),
        )
        .await
        .map_err(|e| format!("Failed to ensure remote _cloud_sync_log: {}", e))?;
        update_cached_remote_state(cache_key, |s| s.sync_log_ensured = true);
        cached_state.sync_log_ensured = true;
    }

    // Capture remote seq cursor BEFORE pushing so concurrent pushes from other PCs are never skipped
    let remote_max_seq: i64 = {
        let query_res = conn
            .query("SELECT COALESCE(MAX(seq), 0) FROM _cloud_sync_log", ())
            .await;
        let mut rows = match query_res {
            Ok(r) => r,
            Err(_) => {
                // Table may have been dropped; re-create and retry once
                conn.execute(
                    "CREATE TABLE IF NOT EXISTS _cloud_sync_log (
                        seq INTEGER PRIMARY KEY AUTOINCREMENT,
                        table_name TEXT NOT NULL,
                        row_pk TEXT NOT NULL
                    )",
                    (),
                )
                .await
                .map_err(|e| format!("Failed to ensure remote _cloud_sync_log: {}", e))?;
                conn.query("SELECT COALESCE(MAX(seq), 0) FROM _cloud_sync_log", ())
                    .await
                    .map_err(|e| format!("Failed to read remote sync seq: {}", e))?
            }
        };
        match rows.next().await {
            Ok(Some(r)) => val_to_i64(r.get_value(0)),
            Ok(None) => 0,
            Err(e) => return Err(format!("Failed to fetch remote sync seq: {}", e)),
        }
    };

    // Replay any broadcast raw SQL statements from Turso before checking dirty rows or pushing,
    // so deletes/updates executed via SQL Query Console on another client take effect first.
    let mut sql_applied_count: usize = 0;
    let is_initial_sync = last_remote_seq == 0 || safe_last_sync.is_none();
    if is_initial_sync || reconcile_counts || remote_max_seq > last_remote_seq {
        match apply_pending_remote_sql_log(&conn, &mut *local_conn, is_initial_sync).await {
            Ok(n) => sql_applied_count = n,
            Err(e) => {
                sync_errors += 1;
                eprintln!("[CloudSync] {}", e);
            }
        }
    }

    // Fast idle short-circuit: if remote changelog hasn't advanced and local has no dirty rows,
    // return immediately after just 1 Turso row read (`MAX(seq)`).
    let mut preloaded_local_schema: Option<HashMap<String, Vec<String>>> = None;
    if !pull_only && !reconcile_counts && last_remote_seq > 0 && remote_max_seq <= last_remote_seq && sql_applied_count == 0 {
        if let Some(ref last_sync) = safe_last_sync {
            let l_schema = fetch_local_schema(&mut *local_conn).await?;
            if !has_local_dirty_rows(&mut *local_conn, &l_schema, last_sync).await {
                let now_str = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
                return Ok(SyncReport {
                    success: true,
                    pushed_count: 0,
                    pulled_count: 0,
                    message: "Up to date (no local or remote changes).".to_string(),
                    timestamp: now_str,
                    remote_seq: remote_max_seq,
                });
            }
            preloaded_local_schema = Some(l_schema);
        }
    }

    // Fetch changed row PKs recorded by other PCs since `last_remote_seq`
    let mut changelog_pks: HashMap<String, HashSet<String>> = HashMap::new();
    if !pull_only && last_remote_seq > 0 && remote_max_seq > last_remote_seq {
        let mut cl_rows = conn
            .query(
                "SELECT DISTINCT table_name, row_pk FROM _cloud_sync_log WHERE seq > ?",
                vec![libsql::Value::Integer(last_remote_seq)],
            )
            .await
            .map_err(|e| format!("Failed to query remote _cloud_sync_log: {}", e))?;
        loop {
            match cl_rows.next().await {
                Ok(Some(r)) => {
                    let tname = val_to_string(r.get_value(0));
                    let rpk = val_to_string(r.get_value(1));
                    if !tname.is_empty() && !rpk.is_empty() {
                        changelog_pks.entry(tname).or_default().insert(rpk);
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    sync_errors += 1;
                    eprintln!("[CloudSync] Error reading _cloud_sync_log stream: {}", e);
                    break;
                }
            }
        }
    }

    let changelog_pruned = remote_max_seq > 20000
        && last_remote_seq > 0
        && last_remote_seq < (remote_max_seq - 20000);

    if !pull_only {
        // 1. Promote any offline provisional TMP-... vouchers to official cloud numbers before pushing
        if let Err(e) = promote_provisional_vouchers(&mut *local_conn, conn).await {
            eprintln!("[CloudSync] Provisional voucher promotion warning: {}", e);
            sync_errors += 1;
        }
    }

    // 2. Sync voucher_sequences monotonically before regular table sync
    match sync_voucher_sequences(&mut *local_conn, conn, pull_only).await {
        Ok((p, q)) => {
            pushed_count += p;
            pulled_count += q;
        }
        Err(e) => {
            sync_errors += 1;
            eprintln!("[CloudSync] Sequence sync error: {}", e);
        }
    }

    // Deduplicate and purge orphan child records locally before syncing.
    // (Remote cleanup is omitted from the regular sync loop to avoid full-table scans on Turso.)
    cleanup_local_duplicate_child_records(&mut *local_conn).await;

    // 3. Batch-fetch local schema in ONE query, and use cached remote schema when available
    let local_schema: HashMap<String, Vec<String>> = match preloaded_local_schema {
        Some(s) => s,
        None => fetch_local_schema(&mut *local_conn).await?,
    };

    let remote_schema: HashMap<String, Vec<String>> =
        if !reconcile_counts && !pull_only {
            if let Some(cached) = cached_state.remote_schema.take() {
                cached
            } else {
                let mut fetched: HashMap<String, Vec<String>> = HashMap::new();
                let mut rem_schema_rows = conn
                    .query(
                        "SELECT m.name, p.name
                         FROM sqlite_master m
                         JOIN pragma_table_info(m.name) p
                         WHERE m.type = 'table'
                         ORDER BY m.name, p.cid",
                        (),
                    )
                    .await
                    .map_err(|e| format!("Failed to inspect remote Turso schema: {}", e))?;
                loop {
                    match rem_schema_rows.next().await {
                        Ok(Some(r)) => {
                            let t = val_to_string(r.get_value(0));
                            let c = val_to_string(r.get_value(1));
                            if !t.is_empty() && !c.is_empty() {
                                fetched.entry(t).or_default().push(c);
                            }
                        }
                        Ok(None) => break,
                        Err(e) => return Err(format!("Stream error inspecting remote Turso schema: {}", e)),
                    }
                }
                update_cached_remote_state(cache_key, |s| {
                    s.remote_schema = Some(fetched.clone());
                });
                fetched
            }
        } else {
            let mut fetched: HashMap<String, Vec<String>> = HashMap::new();
            let mut rem_schema_rows = conn
                .query(
                    "SELECT m.name, p.name
                     FROM sqlite_master m
                     JOIN pragma_table_info(m.name) p
                     WHERE m.type = 'table'
                     ORDER BY m.name, p.cid",
                    (),
                )
                .await
                .map_err(|e| format!("Failed to inspect remote Turso schema: {}", e))?;
            loop {
                match rem_schema_rows.next().await {
                    Ok(Some(r)) => {
                        let t = val_to_string(r.get_value(0));
                        let c = val_to_string(r.get_value(1));
                        if !t.is_empty() && !c.is_empty() {
                            fetched.entry(t).or_default().push(c);
                        }
                    }
                    Ok(None) => break,
                    Err(e) => return Err(format!("Stream error inspecting remote Turso schema: {}", e)),
                }
            }
            update_cached_remote_state(cache_key, |s| {
                s.remote_schema = Some(fetched.clone());
            });
            fetched
        };

    if !cached_state.indexes_ensured {
        ensure_remote_indexes(conn, &remote_schema).await;
        update_cached_remote_state(cache_key, |s| s.indexes_ensured = true);
    }

    // In initial cloud join (`pull_only`), safely clear local fresh-install random-UUID seed rows
    // ONLY if local has 0 vouchers AND the remote table exists and has rows to replace them.
    if pull_only {
        let local_voucher_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM vouchers")
                .fetch_one(&mut *local_conn)
                .await
                .unwrap_or(0);
        if local_voucher_count == 0 {
            let seed_tables: Vec<&str> = [
                "chart_of_accounts",
                "account_groups",
                "gst_tax_slabs",
                "units",
                "countries",
                "currencies",
                "app_settings",
                "voucher_settings",
                "user_roles",
                "user_permissions",
                "users",
                "invoice_templates",
            ]
            .into_iter()
            .filter(|t| local_schema.contains_key(*t) && remote_schema.contains_key(*t))
            .collect();

            if !seed_tables.is_empty() {
                let exists_union = seed_tables
                    .iter()
                    .map(|t| format!("SELECT '{}' as tname, EXISTS(SELECT 1 FROM {}) as has_rows", t, t))
                    .collect::<Vec<_>>()
                    .join(" UNION ALL ");
                if let Ok(mut e_rows) = conn.query(&exists_union, ()).await {
                    while let Ok(Some(r)) = e_rows.next().await {
                        let tname = val_to_string(r.get_value(0));
                        let has_rows = val_to_i64(r.get_value(1)) != 0;
                        if has_rows && !tname.is_empty() {
                            let _ = sqlx::query(&format!("DELETE FROM {}", tname))
                                .execute(&mut *local_conn)
                                .await;
                        }
                    }
                }
            }
        }
    }

    // 4. Batch-fetch local & remote row counts in ONE query each for missing-row detection
    let count_tables: Vec<&str> = SYNC_TABLES
        .iter()
        .copied()
        .filter(|t| {
            *t != "voucher_sequences"
                && *t != "countries"
                && *t != "currencies"
                && local_schema.contains_key(*t)
                && remote_schema.contains_key(*t)
        })
        .collect();

    let mut local_counts: HashMap<String, i64> = HashMap::new();
    let mut remote_counts: HashMap<String, i64> = HashMap::new();
    if reconcile_counts && !pull_only && !count_tables.is_empty() {
        let count_union = count_tables
            .iter()
            .map(|t| format!("SELECT '{}' as tname, COUNT(*) as cnt FROM {}", t, t))
            .collect::<Vec<_>>()
            .join(" UNION ALL ");

        match sqlx::query(&count_union).fetch_all(&mut *local_conn).await {
            Ok(rows) => {
                for r in rows {
                    local_counts.insert(r.get::<String, _>("tname"), r.get::<i64, _>("cnt"));
                }
            }
            Err(e) => {
                sync_errors += 1;
                eprintln!("[CloudSync] Failed to read local table counts: {}", e);
            }
        }
        match conn.query(&count_union, ()).await {
            Ok(mut rows) => loop {
                match rows.next().await {
                    Ok(Some(r)) => {
                        remote_counts
                            .insert(val_to_string(r.get_value(0)), val_to_i64(r.get_value(1)));
                    }
                    Ok(None) => break,
                    Err(e) => {
                        sync_errors += 1;
                        eprintln!("[CloudSync] Stream error reading remote table counts: {}", e);
                        break;
                    }
                }
            },
            Err(e) => {
                sync_errors += 1;
                eprintln!("[CloudSync] Failed to query remote table counts: {}", e);
            }
        }
    }

    for table in SYNC_TABLES {
        // Handled separately with monotonic MAX merge above
        if *table == "voucher_sequences" {
            continue;
        }

        let Some(local_cols) = local_schema.get(*table).cloned() else {
            continue;
        };
        if local_cols.is_empty() {
            continue;
        }

        // Create missing remote table on Turso from local DDL if needed
        let remote_cols = if let Some(cols) = remote_schema.get(*table).cloned() {
            cols
        } else {
            let create_sql: Option<String> = sqlx::query_scalar(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name = ?",
            )
            .bind(table)
            .fetch_optional(&mut *local_conn)
            .await
            .unwrap_or(None);

            if let Some(ddl) = create_sql {
                let _ = conn.execute(&ddl, ()).await;
            }
            local_cols.clone()
        };

        // Determine common columns
        let col_names: Vec<String> = local_cols
            .into_iter()
            .filter(|c| remote_cols.contains(c))
            .collect();

        if col_names.is_empty() {
            continue;
        }

        let has_updated_at = col_names.iter().any(|c| c == "updated_at");
        let has_created_at = col_names.iter().any(|c| c == "created_at");
        let has_changed_at = col_names.iter().any(|c| c == "changed_at");

        // Static lookup seed tables without timestamps (countries, currencies) only sync on initial sync
        if !pull_only
            && safe_last_sync.is_some()
            && !has_updated_at
            && !has_created_at
            && !has_changed_at
            && (*table == "countries" || *table == "currencies")
        {
            continue;
        }

        let pk_col = table_pk_col(table);
        let has_pk_col = col_names.iter().any(|c| c == pk_col);
        let is_voucher_child = *table == "voucher_items"
            || *table == "journal_entries"
            || *table == "stock_movements"
            || *table == "payment_allocations";
        let is_custom_order_child = *table == "custom_order_materials"
            || *table == "custom_order_purchases"
            || *table == "custom_order_services";
        let is_service_order_child = *table == "service_order_parts"
            || *table == "service_order_labour"
            || *table == "service_order_status_log";
        let is_product_child = *table == "product_unit_conversions";
        let is_child_table = is_voucher_child || is_custom_order_child || is_service_order_child || is_product_child;

        // Reconcile missing PKs if local_count != remote_count
        // NOTE: Child tables are strictly reconciled via their parent entities to prevent resurrecting deleted/orphan child rows.
        let mut extra_push_pks: Vec<String> = Vec::new();
        let mut extra_pull_pks: Vec<String> = Vec::new();
        if !pull_only && has_pk_col && !is_child_table {
            if let (Some(&lc), Some(&rc)) = (local_counts.get(*table), remote_counts.get(*table)) {
                if lc != rc {
                    let pk_sql = format!("SELECT CAST({} AS TEXT) FROM {}", pk_col, table);
                    let local_pk_set: HashSet<String> = sqlx::query_scalar::<_, String>(&pk_sql)
                        .fetch_all(&mut *local_conn)
                        .await
                        .unwrap_or_default()
                        .into_iter()
                        .collect();

                    let mut remote_pk_set: HashSet<String> = HashSet::new();
                    match conn.query(&pk_sql, ()).await {
                        Ok(mut r_pks) => loop {
                            match r_pks.next().await {
                                Ok(Some(r)) => {
                                    let pk_val = val_to_string(r.get_value(0));
                                    if !pk_val.is_empty() {
                                        remote_pk_set.insert(pk_val);
                                    }
                                }
                                Ok(None) => break,
                                Err(e) => {
                                    sync_errors += 1;
                                    eprintln!("[CloudSync] PK reconciliation stream error on {}: {}", table, e);
                                    break;
                                }
                            }
                        },
                        Err(e) => {
                            sync_errors += 1;
                            eprintln!("[CloudSync] PK reconciliation query error on {}: {}", table, e);
                        }
                    }

                    if !remote_pk_set.is_empty() || rc == 0 {
                        extra_push_pks = local_pk_set.difference(&remote_pk_set).cloned().collect();
                        extra_pull_pks = remote_pk_set.difference(&local_pk_set).cloned().collect();
                    }
                }
            }
        }

        // Merge any remote changelog PKs for this table
        let mut pull_pks_needed: Vec<String> = extra_pull_pks;
        if let Some(cl_set) = changelog_pks.get(*table) {
            for pk in cl_set {
                if !pull_pks_needed.contains(pk) {
                    pull_pks_needed.push(pk.clone());
                }
            }
        }

        let pk_col_idx = col_names.iter().position(|c| c == pk_col);
        let id_col_idx = col_names.iter().position(|c| c == "id");
        let vno_col_idx = col_names.iter().position(|c| c == "voucher_no");
        let vtype_col_idx = col_names.iter().position(|c| c == "voucher_type");
        let ono_col_idx = col_names.iter().position(|c| c == "order_no");
        let upsert_sql = build_upsert_sql(table, &col_names, pk_col);
        let fallback_replace_sql = if !has_cascade_children(table) {
            Some(format!(
                "INSERT OR REPLACE INTO {} ({}) VALUES ({})",
                table,
                col_names.join(", "),
                vec!["?"; col_names.len()].join(", ")
            ))
        } else {
            None
        };

        // ── 5. PUSH: Local -> Turso Cloud (skipped in pull_only initial join mode)
        if !pull_only {
            let pushed_parent_ids = get_child_parent_ids(
                table,
                &pushed_voucher_ids,
                &pushed_custom_order_ids,
                &pushed_service_order_ids,
                &pushed_product_ids,
            );
            let child_parent_idxs = if is_child_table {
                child_parent_col_indices(table, &col_names)
            } else {
                Vec::new()
            };

            let push_sql = if let Some(ref last_sync) = safe_last_sync {
                if extra_push_pks.len() > 200 {
                    format!("SELECT {} FROM {}", col_names.join(", "), table)
                } else {
                    let mut conds: Vec<String> = Vec::new();
                    if has_updated_at {
                        conds.push(format!("updated_at >= datetime('{}', '-120 seconds')", last_sync));
                    } else if has_created_at {
                        conds.push(format!("created_at >= datetime('{}', '-120 seconds')", last_sync));
                    } else if has_changed_at {
                        conds.push(format!("changed_at >= datetime('{}', '-120 seconds')", last_sync));
                    }
                    if is_child_table && !pushed_parent_ids.is_empty() {
                        if *table == "payment_allocations" {
                            conds.push(format!("(payment_voucher_id IN ({0}) OR invoice_voucher_id IN ({0}))", quote_sql_list(pushed_parent_ids)));
                        } else if is_custom_order_child || is_service_order_child {
                            conds.push(format!("order_id IN ({})", quote_sql_list(pushed_parent_ids)));
                        } else if is_product_child {
                            conds.push(format!("product_id IN ({})", quote_sql_list(pushed_parent_ids)));
                        } else {
                            conds.push(format!("voucher_id IN ({})", quote_sql_list(pushed_parent_ids)));
                        }
                    }
                    if !extra_push_pks.is_empty() && has_pk_col {
                        conds.push(format!(
                            "CAST({} AS TEXT) IN ({})",
                            pk_col,
                            quote_sql_list(&extra_push_pks)
                        ));
                    }

                    if conds.is_empty() {
                        format!("SELECT {} FROM {}", col_names.join(", "), table)
                    } else {
                        format!("SELECT {} FROM {} WHERE {}", col_names.join(", "), table, conds.join(" OR "))
                    }
                }
            } else {
                format!("SELECT {} FROM {}", col_names.join(", "), table)
            };

            match sqlx::query(&push_sql).fetch_all(&mut *local_conn).await {
                Ok(local_rows) => {
                    // For child tables, prune stale remote rows for EVERY parent whose children we are
                    // pushing (including edits that happened concurrently after the parent table step).
                    let mut prune_ok = true;
                    if is_child_table {
                        let mut effective_parent_set: HashSet<String> =
                            pushed_parent_ids.iter().cloned().collect();
                        for row in &local_rows {
                            for &idx in &child_parent_idxs {
                                if let Ok(Some(pid)) = row.try_get::<Option<String>, _>(idx) {
                                    if !pid.is_empty() {
                                        effective_parent_set.insert(pid);
                                    }
                                }
                            }
                        }
                        if !effective_parent_set.is_empty() {
                            let effective_parents: Vec<String> =
                                effective_parent_set.into_iter().collect();
                            if let Err(e) = prune_remote_child_rows(
                                table,
                                &effective_parents,
                                &mut *local_conn,
                                conn,
                            )
                            .await
                            {
                                sync_errors += 1;
                                prune_ok = false;
                                eprintln!("[CloudSync] {}", e);
                            }
                        }
                    }

                    if prune_ok {
                        for row in local_rows {
                        let mut values: Vec<libsql::Value> = Vec::with_capacity(col_names.len());
                        for (i, _) in col_names.iter().enumerate() {
                            let raw = row.try_get_raw(i).ok();
                            let val = match raw {
                                Some(r) if r.is_null() => libsql::Value::Null,
                                Some(r) => {
                                    let type_name = r.type_info().to_string();
                                    match type_name.as_str() {
                                        "INTEGER" | "INT" | "BOOLEAN" => {
                                            if let Ok(v) = row.try_get::<i64, _>(i) {
                                                libsql::Value::Integer(v)
                                            } else if let Ok(v) = row.try_get::<f64, _>(i) {
                                                libsql::Value::Real(v)
                                            } else if let Ok(v) = row.try_get::<String, _>(i) {
                                                libsql::Value::Text(v)
                                            } else {
                                                libsql::Value::Null
                                            }
                                        }
                                        "REAL" | "FLOAT" | "DOUBLE" => {
                                            if let Ok(v) = row.try_get::<f64, _>(i) {
                                                libsql::Value::Real(v)
                                            } else if let Ok(v) = row.try_get::<i64, _>(i) {
                                                libsql::Value::Integer(v)
                                            } else if let Ok(v) = row.try_get::<String, _>(i) {
                                                libsql::Value::Text(v)
                                            } else {
                                                libsql::Value::Null
                                            }
                                        }
                                        _ => {
                                            if let Ok(v) = row.try_get::<String, _>(i) {
                                                libsql::Value::Text(v)
                                            } else if let Ok(v) = row.try_get::<i64, _>(i) {
                                                libsql::Value::Integer(v)
                                            } else if let Ok(v) = row.try_get::<f64, _>(i) {
                                                libsql::Value::Real(v)
                                            } else {
                                                libsql::Value::Null
                                            }
                                        }
                                    }
                                }
                                None => libsql::Value::Null,
                            };
                            values.push(val);
                        }

                        // Guard vouchers against voucher_no collision across distinct UUID ids
                        if *table == "vouchers" {
                            if let Some(id_i) = id_col_idx {
                                if let libsql::Value::Text(loc_id) = &values[id_i] {
                                    pushed_voucher_ids.push(loc_id.clone());
                                }
                            }
                            if let (Some(id_i), Some(vno_i), Some(vt_i)) = (id_col_idx, vno_col_idx, vtype_col_idx) {
                                if let (libsql::Value::Text(loc_id), libsql::Value::Text(loc_vno), libsql::Value::Text(loc_vt)) =
                                    (&values[id_i], &values[vno_i], &values[vt_i])
                                {
                                    let conflict = match conn
                                        .query(
                                            "SELECT id FROM vouchers WHERE voucher_no = ? AND id != ? LIMIT 1",
                                            vec![libsql::Value::Text(loc_vno.clone()), libsql::Value::Text(loc_id.clone())],
                                        )
                                        .await
                                    {
                                        Ok(mut cr) => matches!(cr.next().await, Ok(Some(_))),
                                        Err(_) => false,
                                    };

                                    if conflict {
                                        if let Some(seed) = fetch_local_seq_seed(&mut *local_conn, loc_vt).await {
                                            if let Ok((_, new_no)) = reserve_next_cloud_number_conn(conn, &seed, loc_vt).await {
                                                let _ = sqlx::query("UPDATE vouchers SET voucher_no = ? WHERE id = ?")
                                                    .bind(&new_no)
                                                    .bind(loc_id)
                                                    .execute(&mut *local_conn)
                                                    .await;
                                                println!("[CloudSync] Resolved voucher_no collision on push: {} -> {}", loc_vno, new_no);
                                                values[vno_i] = libsql::Value::Text(new_no);
                                            }
                                        }
                                    }
                                }
                            }
                        } else if *table == "products" {
                            if let Some(id_i) = id_col_idx {
                                if let libsql::Value::Text(loc_id) = &values[id_i] {
                                    pushed_product_ids.push(loc_id.clone());
                                }
                            }
                        } else if *table == "custom_orders" {
                            if let Some(id_i) = id_col_idx {
                                if let libsql::Value::Text(loc_id) = &values[id_i] {
                                    pushed_custom_order_ids.push(loc_id.clone());
                                }
                            }
                            if let (Some(id_i), Some(ono_i)) = (id_col_idx, col_names.iter().position(|c| c == "order_no")) {
                                if let (libsql::Value::Text(loc_id), libsql::Value::Text(loc_ono)) = (&values[id_i], &values[ono_i]) {
                                    let conflict = match conn.query(
                                        "SELECT id FROM custom_orders WHERE order_no = ? AND id != ? LIMIT 1",
                                        vec![libsql::Value::Text(loc_ono.clone()), libsql::Value::Text(loc_id.clone())],
                                    ).await {
                                        Ok(mut cr) => matches!(cr.next().await, Ok(Some(_))),
                                        Err(_) => false,
                                    };
                                    if conflict {
                                        if let Some(seed) = fetch_local_seq_seed(&mut *local_conn, "custom_order").await {
                                            if let Ok((_, new_no)) = reserve_next_cloud_number_conn(conn, &seed, "custom_order").await {
                                                let _ = sqlx::query("UPDATE custom_orders SET order_no = ? WHERE id = ?")
                                                    .bind(&new_no)
                                                    .bind(loc_id)
                                                    .execute(&mut *local_conn)
                                                    .await;
                                                println!("[CloudSync] Resolved custom_order collision on push: {} -> {}", loc_ono, new_no);
                                                values[ono_i] = libsql::Value::Text(new_no);
                                            }
                                        }
                                    }
                                }
                            }
                        } else if *table == "service_orders" {
                            if let Some(id_i) = id_col_idx {
                                if let libsql::Value::Text(loc_id) = &values[id_i] {
                                    pushed_service_order_ids.push(loc_id.clone());
                                }
                            }
                            if let (Some(id_i), Some(ono_i)) = (id_col_idx, col_names.iter().position(|c| c == "order_no")) {
                                if let (libsql::Value::Text(loc_id), libsql::Value::Text(loc_ono)) = (&values[id_i], &values[ono_i]) {
                                    let conflict = match conn.query(
                                        "SELECT id FROM service_orders WHERE order_no = ? AND id != ? LIMIT 1",
                                        vec![libsql::Value::Text(loc_ono.clone()), libsql::Value::Text(loc_id.clone())],
                                    ).await {
                                        Ok(mut cr) => matches!(cr.next().await, Ok(Some(_))),
                                        Err(_) => false,
                                    };
                                    if conflict {
                                        if let Some(seed) = fetch_local_seq_seed(&mut *local_conn, "service_order").await {
                                            if let Ok((_, new_no)) = reserve_next_cloud_number_conn(conn, &seed, "service_order").await {
                                                let _ = sqlx::query("UPDATE service_orders SET order_no = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
                                                    .bind(&new_no)
                                                    .bind(loc_id)
                                                    .execute(&mut *local_conn)
                                                    .await;
                                                let _ = sqlx::query(
                                                    "UPDATE vouchers SET reference = ?, updated_at = CURRENT_TIMESTAMP WHERE voucher_type = 'receipt' AND deleted_at IS NULL AND created_from_invoice_id IS NULL AND reference = ?",
                                                )
                                                .bind(&new_no)
                                                .bind(loc_ono)
                                                .execute(&mut *local_conn)
                                                .await;
                                                println!("[CloudSync] Resolved service_order collision on push: {} -> {}", loc_ono, new_no);
                                                values[ono_i] = libsql::Value::Text(new_no);
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        let pk_str = pk_col_idx.and_then(|idx| libsql_val_as_pk(&values[idx]));
                        let exec_res = match conn.execute(&upsert_sql, values.clone()).await {
                            Ok(r) => Ok(r),
                            Err(e) => {
                                let err_s = e.to_string();
                                if err_s.contains("UNIQUE constraint failed") {
                                    if let Some(ref rep_sql) = fallback_replace_sql {
                                        conn.execute(rep_sql, values).await
                                    } else {
                                        Err(e)
                                    }
                                } else {
                                    Err(e)
                                }
                            }
                        };

                        match exec_res {
                            Ok(_) => {
                                pushed_count += 1;
                                if let Some(pk) = pk_str {
                                    if conn
                                        .execute(
                                            "INSERT INTO _cloud_sync_log (table_name, row_pk) VALUES (?, ?)",
                                            vec![
                                                libsql::Value::Text((*table).to_string()),
                                                libsql::Value::Text(pk),
                                            ],
                                        )
                                        .await
                                        .is_ok()
                                    {
                                        pushed_log_count += 1;
                                    }
                                }
                            }
                            Err(e) => {
                                sync_errors += 1;
                                eprintln!("Push error on table {}: {}", table, e);
                            }
                        }
                        }
                    }
                }
                Err(e) => {
                    sync_errors += 1;
                    eprintln!("Local push query error on table {}: {}", table, e);
                }
            }
        }

        // ── 6. PULL: Turso Cloud -> Local
        // Skip remote queries entirely for tables with no remote changelog entries,
        // matching row counts, and no pulled parent vouchers.
        let mut pulled_parent_ids = get_child_parent_ids(
            table,
            &pulled_voucher_ids,
            &pulled_custom_order_ids,
            &pulled_service_order_ids,
            &pulled_product_ids,
        )
        .to_vec();

        // When reconciling counts and remote has more child rows than local, check locally
        // for non-deleted vouchers missing their child rows so orphan-parent gaps heal automatically.
        if reconcile_counts
            && !pull_only
            && is_voucher_child
            && (*table == "voucher_items" || *table == "journal_entries" || *table == "stock_movements")
        {
            if let (Some(&lc), Some(&rc)) = (local_counts.get(*table), remote_counts.get(*table)) {
                if rc > lc {
                    let heal_sql = match *table {
                        "voucher_items" => "SELECT id FROM vouchers WHERE deleted_at IS NULL AND voucher_type IN ('sales_invoice', 'purchase_invoice', 'service_invoice', 'co_invoice', 'sales_return', 'purchase_return', 'sales_quotation', 'delivery_note', 'payment', 'receipt') AND id NOT IN (SELECT DISTINCT voucher_id FROM voucher_items WHERE voucher_id IS NOT NULL) LIMIT 200",
                        "journal_entries" => "SELECT id FROM vouchers WHERE deleted_at IS NULL AND voucher_type NOT IN ('sales_quotation', 'delivery_note') AND id NOT IN (SELECT DISTINCT voucher_id FROM journal_entries WHERE voucher_id IS NOT NULL) LIMIT 200",
                        "stock_movements" => "SELECT id FROM vouchers WHERE deleted_at IS NULL AND voucher_type IN ('sales_invoice', 'purchase_invoice', 'sales_return', 'purchase_return', 'stock_adjustment', 'stock_journal', 'opening_stock') AND id NOT IN (SELECT DISTINCT voucher_id FROM stock_movements WHERE voucher_id IS NOT NULL) LIMIT 200",
                        _ => "",
                    };
                    if !heal_sql.is_empty() {
                        if let Ok(missing_pids) = sqlx::query_scalar::<_, String>(heal_sql)
                            .fetch_all(&mut *local_conn)
                            .await
                        {
                            for pid in missing_pids {
                                if !pulled_parent_ids.contains(&pid) {
                                    pulled_parent_ids.push(pid);
                                }
                            }
                        }
                    }
                }
            }
        }

        let should_pull = pull_only
            || safe_last_sync.is_none()
            || last_remote_seq == 0
            || changelog_pruned
            || !pull_pks_needed.is_empty()
            || changelog_pks.contains_key(*table)
            || local_counts.get(*table) != remote_counts.get(*table)
            || (is_child_table && !pulled_parent_ids.is_empty());

        if !should_pull {
            continue;
        }

            let use_timestamp_fallback = pull_only || reconcile_counts || last_remote_seq == 0 || changelog_pruned || !has_pk_col;
            let pull_sql = if let Some(ref last_sync) = safe_last_sync {
                if pull_pks_needed.len() > 200 {
                    format!("SELECT {} FROM {}", col_names.join(", "), table)
                } else {
                    let mut conds: Vec<String> = Vec::new();
                    if use_timestamp_fallback {
                        if has_updated_at {
                            conds.push(format!("updated_at >= datetime('{}', '-120 seconds')", last_sync));
                        } else if has_created_at {
                            conds.push(format!("created_at >= datetime('{}', '-120 seconds')", last_sync));
                        } else if has_changed_at {
                            conds.push(format!("changed_at >= datetime('{}', '-120 seconds')", last_sync));
                        }
                    }
                    if is_child_table && !pulled_parent_ids.is_empty() {
                        if *table == "payment_allocations" {
                            conds.push(format!("(payment_voucher_id IN ({0}) OR invoice_voucher_id IN ({0}))", quote_sql_list(&pulled_parent_ids)));
                        } else if is_custom_order_child || is_service_order_child {
                            conds.push(format!("order_id IN ({})", quote_sql_list(&pulled_parent_ids)));
                        } else if is_product_child {
                            conds.push(format!("product_id IN ({})", quote_sql_list(&pulled_parent_ids)));
                        } else {
                            conds.push(format!("voucher_id IN ({})", quote_sql_list(&pulled_parent_ids)));
                        }
                    }
                    if !pull_pks_needed.is_empty() && has_pk_col {
                        conds.push(format!(
                            "{} IN ({})",
                            pk_col,
                            quote_sql_list_pk(&pull_pks_needed)
                        ));
                    }

                    if conds.is_empty() {
                        if use_timestamp_fallback {
                            format!("SELECT {} FROM {}", col_names.join(", "), table)
                        } else {
                            // Nothing to pull (e.g. count mismatch was local-only extras)
                            String::new()
                        }
                    } else {
                        format!("SELECT {} FROM {} WHERE {}", col_names.join(", "), table, conds.join(" OR "))
                    }
                }
            } else {
                format!("SELECT {} FROM {}", col_names.join(", "), table)
            };

        if pull_sql.is_empty() {
            continue;
        }

        let mut pulled_child_pks: HashSet<String> = HashSet::new();
        let mut touched_child_parent_ids: HashSet<String> = HashSet::new();
        let mut pull_stream_error = false;
        let pull_child_parent_idxs = if is_child_table {
            child_parent_col_indices(table, &col_names)
        } else {
            Vec::new()
        };
        match conn.query(&pull_sql, ()).await {
            Ok(mut turso_rows) => {
                loop {
                    let row = match turso_rows.next().await {
                        Ok(Some(r)) => r,
                        Ok(None) => break,
                        Err(e) => {
                            sync_errors += 1;
                            pull_stream_error = true;
                            eprintln!("Remote pull stream error on table {}: {}", table, e);
                            break;
                        }
                    };

                    // Guard local vouchers from being silently conflicted by voucher_no clash
                    if *table == "vouchers" {
                        if let (Some(id_i), Some(vno_i)) = (id_col_idx, vno_col_idx) {
                            let rem_id = val_to_string(row.get_value(id_i as i32));
                            let rem_vno = val_to_string(row.get_value(vno_i as i32));
                            if !rem_id.is_empty() {
                                pulled_voucher_ids.push(rem_id.clone());
                            }
                            if !rem_id.is_empty() && !rem_vno.is_empty() {
                                if let Ok(Some((loc_id, loc_vt))) = sqlx::query_as::<_, (String, String)>(
                                    "SELECT id, voucher_type FROM vouchers WHERE voucher_no = ? AND id != ? LIMIT 1"
                                )
                                .bind(&rem_vno)
                                .bind(&rem_id)
                                .fetch_optional(&mut *local_conn)
                                .await
                                {
                                    let short_id = &loc_id[..loc_id.len().min(6)];
                                    let parked = format!("TMP-{}-{}", rem_vno, short_id);
                                    let _ = sqlx::query(
                                        "UPDATE vouchers SET voucher_no = ?, updated_at = datetime('now', '+1 second') WHERE id = ?"
                                    )
                                    .bind(&parked)
                                    .bind(&loc_id)
                                    .execute(&mut *local_conn)
                                    .await;
                                    println!("[CloudSync] Parked colliding local voucher {} ({}) as {} before pull", loc_id, loc_vt, parked);
                                }
                            }
                        }
                    } else if *table == "products" {
                        if let Some(id_i) = id_col_idx {
                            let rem_id = val_to_string(row.get_value(id_i as i32));
                            if !rem_id.is_empty() {
                                pulled_product_ids.push(rem_id);
                            }
                        }
                    } else if *table == "custom_orders" {
                        if let (Some(id_i), Some(ono_i)) = (id_col_idx, ono_col_idx) {
                            let rem_id = val_to_string(row.get_value(id_i as i32));
                            let rem_ono = val_to_string(row.get_value(ono_i as i32));
                            if !rem_id.is_empty() {
                                pulled_custom_order_ids.push(rem_id.clone());
                            }
                            if !rem_id.is_empty() && !rem_ono.is_empty() {
                                if let Ok(Some(loc_id)) = sqlx::query_scalar::<_, String>(
                                    "SELECT id FROM custom_orders WHERE order_no = ? AND id != ? LIMIT 1",
                                )
                                .bind(&rem_ono)
                                .bind(&rem_id)
                                .fetch_optional(&mut *local_conn)
                                .await
                                {
                                    let short_id = &loc_id[..loc_id.len().min(6)];
                                    let parked = format!("TMP-{}-{}", rem_ono, short_id);
                                    let _ = sqlx::query(
                                        "UPDATE custom_orders SET order_no = ?, updated_at = datetime('now', '+1 second') WHERE id = ?",
                                    )
                                    .bind(&parked)
                                    .bind(&loc_id)
                                    .execute(&mut *local_conn)
                                    .await;
                                    println!(
                                        "[CloudSync] Parked colliding local custom_order {} as {} before pull",
                                        loc_id, parked
                                    );
                                }
                            }
                        } else if let Some(id_i) = id_col_idx {
                            let rem_id = val_to_string(row.get_value(id_i as i32));
                            if !rem_id.is_empty() {
                                pulled_custom_order_ids.push(rem_id);
                            }
                        }
                    } else if *table == "service_orders" {
                        if let (Some(id_i), Some(ono_i)) = (id_col_idx, ono_col_idx) {
                            let rem_id = val_to_string(row.get_value(id_i as i32));
                            let rem_ono = val_to_string(row.get_value(ono_i as i32));
                            if !rem_id.is_empty() {
                                pulled_service_order_ids.push(rem_id.clone());
                            }
                            if !rem_id.is_empty() && !rem_ono.is_empty() {
                                if let Ok(Some(loc_id)) = sqlx::query_scalar::<_, String>(
                                    "SELECT id FROM service_orders WHERE order_no = ? AND id != ? LIMIT 1",
                                )
                                .bind(&rem_ono)
                                .bind(&rem_id)
                                .fetch_optional(&mut *local_conn)
                                .await
                                {
                                    let short_id = &loc_id[..loc_id.len().min(6)];
                                    let parked = format!("TMP-{}-{}", rem_ono, short_id);
                                    let _ = sqlx::query(
                                        "UPDATE service_orders SET order_no = ?, updated_at = datetime('now', '+1 second') WHERE id = ?",
                                    )
                                    .bind(&parked)
                                    .bind(&loc_id)
                                    .execute(&mut *local_conn)
                                    .await;
                                    println!(
                                        "[CloudSync] Parked colliding local service_order {} as {} before pull",
                                        loc_id, parked
                                    );
                                }
                            }
                        } else if let Some(id_i) = id_col_idx {
                            let rem_id = val_to_string(row.get_value(id_i as i32));
                            if !rem_id.is_empty() {
                                pulled_service_order_ids.push(rem_id);
                            }
                        }
                    }

                    if is_child_table {
                        if let Some(pk_idx) = pk_col_idx {
                            if let Ok(pk_val) = row.get_value(pk_idx as i32) {
                                if let Some(pk_str) = libsql_val_as_pk(&pk_val) {
                                    pulled_child_pks.insert(pk_str);
                                }
                            }
                        }
                        for &p_idx in &pull_child_parent_idxs {
                            if let Ok(p_val) = row.get_value(p_idx as i32) {
                                if let Some(p_str) = libsql_val_as_pk(&p_val) {
                                    touched_child_parent_ids.insert(p_str);
                                }
                            }
                        }
                    }

                    let mut row_vals: Vec<libsql::Value> = Vec::with_capacity(col_names.len());
                    for i in 0..col_names.len() {
                        row_vals.push(match row.get_value(i as i32) {
                            Ok(v) => v,
                            Err(_) => libsql::Value::Null,
                        });
                    }

                    // Skip no-op overwrites & false sync:data-changed events for self-pushed or identical rows
                    if !pull_only && safe_last_sync.is_some() && has_pk_col {
                        if let Some(pk_str) = pk_col_idx.and_then(|idx| libsql_val_as_pk(&row_vals[idx])) {
                            if local_row_matches_remote(
                                table,
                                &col_names,
                                pk_col,
                                &pk_str,
                                &row_vals,
                                &mut *local_conn,
                            )
                            .await
                            {
                                continue;
                            }
                        }
                    }

                    let mut exec_sql = &upsert_sql;
                    let mut attempted_fallback = false;
                    loop {
                        let mut q = sqlx::query(exec_sql);
                        for v in &row_vals {
                            q = match v {
                                libsql::Value::Null => q.bind(None::<String>),
                                libsql::Value::Integer(n) => q.bind(*n),
                                libsql::Value::Real(f) => q.bind(*f),
                                libsql::Value::Text(s) => q.bind(s.as_str()),
                                libsql::Value::Blob(b) => q.bind(b.as_slice()),
                            };
                        }
                        match q.execute(&mut *local_conn).await {
                            Ok(_) => {
                                pulled_count += 1;
                                break;
                            }
                            Err(e) => {
                                let err_s = e.to_string();
                                if !attempted_fallback && err_s.contains("UNIQUE constraint failed") {
                                    if let Some(ref rep_sql) = fallback_replace_sql {
                                        attempted_fallback = true;
                                        exec_sql = rep_sql;
                                        continue;
                                    }
                                }
                                sync_errors += 1;
                                eprintln!("Pull error on table {}: {}", table, e);
                                break;
                            }
                        }
                    }
                }

                if is_child_table && !pull_stream_error {
                    let pulled_parent_ids = get_child_parent_ids(
                        table,
                        &pulled_voucher_ids,
                        &pulled_custom_order_ids,
                        &pulled_service_order_ids,
                        &pulled_product_ids,
                    );
                    let pulled_parent_set: HashSet<String> =
                        pulled_parent_ids.iter().cloned().collect();
                    let extra_touched_parents: Vec<String> = touched_child_parent_ids
                        .into_iter()
                        .filter(|pid| !pulled_parent_set.contains(pid))
                        .collect();

                    let mut all_prune_parents: Vec<String> = pulled_parent_ids.to_vec();
                    if !extra_touched_parents.is_empty() {
                        match fetch_remote_child_pks_for_parents(
                            table,
                            &extra_touched_parents,
                            conn,
                        )
                        .await
                        {
                            Ok(extra_pks) => {
                                pulled_child_pks.extend(extra_pks);
                                all_prune_parents.extend(extra_touched_parents);
                            }
                            Err(e) => {
                                sync_errors += 1;
                                eprintln!("[CloudSync] {}", e);
                            }
                        }
                    }

                    let safe_prune_parents = filter_parents_not_edited_since(
                        table,
                        &all_prune_parents,
                        &sync_started_at,
                        &mut *local_conn,
                    )
                    .await;
                    if !safe_prune_parents.is_empty() {
                        match prune_local_child_rows(
                            table,
                            &safe_prune_parents,
                            &pulled_child_pks,
                            &mut *local_conn,
                        )
                        .await
                        {
                            Ok(deleted) => {
                                pulled_count += deleted;
                            }
                            Err(e) => {
                                sync_errors += 1;
                                eprintln!("[CloudSync] {}", e);
                            }
                        }
                    }
                }
            }
            Err(e) => {
                sync_errors += 1;
                eprintln!("Remote pull query error on table {}: {}", table, e);
            }
        }
    }

    // Advance remote_seq past our own pushed log rows ONLY if no concurrent remote PC
    // inserted log entries in between, avoiding re-pulling our own changes on the next pass.
    let mut final_remote_seq = remote_max_seq;
    if !pull_only && sync_errors == 0 && pushed_log_count > 0 {
        if let Ok(mut rows) = conn
            .query("SELECT COALESCE(MAX(seq), 0) FROM _cloud_sync_log", ())
            .await
        {
            if let Ok(Some(r)) = rows.next().await {
                let post_push_seq = val_to_i64(r.get_value(0));
                if post_push_seq == remote_max_seq + pushed_log_count {
                    final_remote_seq = post_push_seq;
                }
            }
        }
    }

    // Periodically prune old changelog rows to keep _cloud_sync_log small
    if final_remote_seq > 50_000 {
        let _ = conn
            .execute(
                "DELETE FROM _cloud_sync_log WHERE seq < ?",
                vec![libsql::Value::Integer(final_remote_seq - 20_000)],
            )
            .await;
    }

    let now_str = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();

    Ok(SyncReport {
        success: sync_errors == 0,
        pushed_count,
        pulled_count,
        message: if sync_errors == 0 {
            format!(
                "Synchronization completed successfully. Pushed: {}, Pulled: {}.",
                pushed_count, pulled_count
            )
        } else {
            format!(
                "Synchronization completed with {} errors. Pushed: {}, Pulled: {}.",
                sync_errors, pushed_count, pulled_count
            )
        },
        timestamp: now_str,
        remote_seq: final_remote_seq,
    })
}

/// Background task that periodically synchronizes the active company's data.
pub fn start_background_sync(registry: Arc<DbRegistry>, interval_secs: u64) {
    tauri::async_runtime::spawn(async move {
        let interval = Duration::from_secs(interval_secs);
        let mut poll_count: u64 = 0;
        loop {
            sleep(interval).await;

            if let Some(company_id) = registry.active_company_id().await {
                if let Ok(Some(company)) = registry.get_company_by_id(&company_id).await {
                    if company.sync_mode == "online" {
                        if let (Some(url), Some(token)) = (&company.cloud_url, &company.cloud_token) {
                            if !url.trim().is_empty() && !token.trim().is_empty() {
                                if let Ok(pool) = registry.active_pool().await {
                                    // Run full COUNT(*) reconciliation on first poll after startup
                                    // and periodically every 10 polls (~10 mins at 60s interval).
                                    let reconcile_counts = poll_count == 0 || poll_count % 10 == 0;
                                    poll_count = poll_count.wrapping_add(1);
                                    match sync_company_with_options(
                                        &pool,
                                        url,
                                        token,
                                        company.last_synced_at.as_deref(),
                                        company.last_remote_seq,
                                        false,
                                        reconcile_counts,
                                    )
                                    .await
                                    {
                                        Ok(report) => {
                                            if report.pushed_count > 0 || report.pulled_count > 0 {
                                                println!(
                                                    "[CloudSync] Synced company {} ({}): pushed {}, pulled {}",
                                                    company.name, company.id, report.pushed_count, report.pulled_count
                                                );
                                            }
                                            if report.success {
                                                let _ = registry.update_sync_cursors(&company_id, report.remote_seq).await;

                                                // Notify the UI that cloud data has changed so it can refresh
                                                if report.pulled_count > 0 {
                                                    if let Some(app_handle) = registry.app_handle().await {
                                                        let _ = app_handle.emit("sync:data-changed", serde_json::json!({
                                                            "company_id": company_id,
                                                            "pulled": report.pulled_count,
                                                            "pushed": report.pushed_count,
                                                        }));
                                                    }
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            eprintln!(
                                                "[CloudSync] Background sync failed for {} ({}): {}",
                                                company.name, company.id, e
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use std::str::FromStr;

    #[test]
    fn test_build_upsert_sql_never_uses_replace_for_cascade_tables() {
        let cols = vec![
            "id".to_string(),
            "voucher_no".to_string(),
            "total_amount".to_string(),
        ];
        let sql = build_upsert_sql("vouchers", &cols, "id");
        assert!(sql.starts_with("INSERT INTO vouchers"));
        assert!(sql.contains("ON CONFLICT(id) DO UPDATE SET"));
        assert!(sql.contains("voucher_no = excluded.voucher_no"));
        assert!(sql.contains("total_amount = excluded.total_amount"));
        assert!(!sql.contains("excluded.id"));
        assert!(!sql.contains("OR REPLACE"));
        assert!(has_cascade_children("vouchers"));
        assert!(has_cascade_children("products"));
        assert!(!has_cascade_children("app_settings"));

        let settings_cols = vec!["voucher_type".to_string(), "print_title".to_string()];
        let settings_sql = build_upsert_sql("voucher_settings", &settings_cols, "voucher_type");
        assert!(settings_sql.contains("ON CONFLICT(voucher_type) DO UPDATE SET print_title = excluded.print_title"));
    }

    #[tokio::test]
    async fn test_upsert_vouchers_preserves_children_even_with_fk_on() {
        let db_path = std::env::temp_dir().join(format!(
            "kolabiz_sync_upsert_test_{}.db",
            uuid::Uuid::new_v4()
        ));
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let opts = SqliteConnectOptions::from_str(&url)
            .expect("valid sqlite options")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(opts)
            .await
            .expect("open temp pool");

        sqlx::query(
            "CREATE TABLE vouchers (id TEXT PRIMARY KEY, voucher_no TEXT UNIQUE NOT NULL, total_amount REAL NOT NULL);
             CREATE TABLE voucher_items (id TEXT PRIMARY KEY, voucher_id TEXT NOT NULL, qty REAL NOT NULL,
                 FOREIGN KEY (voucher_id) REFERENCES vouchers(id) ON DELETE CASCADE);
             CREATE TABLE journal_entries (id TEXT PRIMARY KEY, voucher_id TEXT NOT NULL, amount REAL NOT NULL,
                 FOREIGN KEY (voucher_id) REFERENCES vouchers(id) ON DELETE CASCADE);",
        )
        .execute(&pool)
        .await
        .expect("create schema");

        for idx in 0..10 {
            let vid = format!("v-{}", idx);
            sqlx::query("INSERT INTO vouchers (id, voucher_no, total_amount) VALUES (?, ?, ?)")
                .bind(&vid)
                .bind(format!("SI-{:04}", idx + 1))
                .bind(100.0 + idx as f64)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO voucher_items (id, voucher_id, qty) VALUES (?, ?, ?)")
                .bind(format!("vi-{}", idx))
                .bind(&vid)
                .bind(2.0)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO journal_entries (id, voucher_id, amount) VALUES (?, ?, ?)")
                .bind(format!("je-{}", idx))
                .bind(&vid)
                .bind(100.0 + idx as f64)
                .execute(&pool)
                .await
                .unwrap();
        }

        // Re-upsert all 10 vouchers across random pooled connections (where PRAGMA foreign_keys = ON!)
        let cols = vec![
            "id".to_string(),
            "voucher_no".to_string(),
            "total_amount".to_string(),
        ];
        let upsert_sql = build_upsert_sql("vouchers", &cols, "id");
        for idx in 0..10 {
            sqlx::query(&upsert_sql)
                .bind(format!("v-{}", idx))
                .bind(format!("SI-{:04}", idx + 1))
                .bind(200.0 + idx as f64)
                .execute(&pool)
                .await
                .expect("upsert voucher");
        }

        let item_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM voucher_items")
            .fetch_one(&pool)
            .await
            .unwrap();
        let je_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM journal_entries")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(item_count, 10, "voucher_items must survive voucher upsert");
        assert_eq!(je_count, 10, "journal_entries must survive voucher upsert");

        pool.close().await;
        let _ = std::fs::remove_file(&db_path);
    }

    #[tokio::test]
    async fn test_prune_local_child_rows_respects_concurrent_edits_and_removes_stale() {
        let db_path = std::env::temp_dir().join(format!(
            "kolabiz_sync_prune_test_{}.db",
            uuid::Uuid::new_v4()
        ));
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let opts = SqliteConnectOptions::from_str(&url)
            .expect("valid sqlite options")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .expect("open temp pool");

        sqlx::query(
            "CREATE TABLE vouchers (id TEXT PRIMARY KEY, updated_at DATETIME DEFAULT CURRENT_TIMESTAMP);
             CREATE TABLE stock_movements (id TEXT PRIMARY KEY, voucher_id TEXT NOT NULL, product_id TEXT NOT NULL, movement_type TEXT NOT NULL);",
        )
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query("INSERT INTO vouchers (id, updated_at) VALUES ('v1', '2026-12-01 10:00:00'), ('v2', '2026-12-01 10:05:00')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO stock_movements (id, voucher_id, product_id, movement_type) VALUES
             ('sm-old', 'v1', 'p1', 'OUT'),
             ('sm-cur', 'v1', 'p1', 'OUT'),
             ('sm-v2',  'v2', 'p2', 'OUT')",
        )
        .execute(&pool)
        .await
        .unwrap();

        let mut conn = pool.acquire().await.unwrap();
        let sync_started_at = "2026-12-01 10:04:00";
        let safe_parents = filter_parents_not_edited_since(
            "stock_movements",
            &["v1".to_string(), "v2".to_string()],
            sync_started_at,
            &mut *conn,
        )
        .await;
        assert_eq!(safe_parents, vec!["v1".to_string()]);

        let kept: HashSet<String> = ["sm-cur".to_string()].into_iter().collect();
        prune_local_child_rows("stock_movements", &safe_parents, &kept, &mut *conn)
            .await
            .unwrap();

        let remaining: Vec<String> =
            sqlx::query_scalar("SELECT id FROM stock_movements ORDER BY id")
                .fetch_all(&mut *conn)
                .await
                .unwrap();
        assert_eq!(remaining, vec!["sm-cur".to_string(), "sm-v2".to_string()]);

        drop(conn);
        pool.close().await;
        let _ = std::fs::remove_file(&db_path);
    }

    #[tokio::test]
    async fn test_take_existing_stock_movement_ids_reuses_ids_across_edits() {
        let db_path = std::env::temp_dir().join(format!(
            "kolabiz_sm_reuse_test_{}.db",
            uuid::Uuid::new_v4()
        ));
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let opts = SqliteConnectOptions::from_str(&url).expect("valid sqlite options");
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .expect("open temp pool");

        sqlx::query(
            "CREATE TABLE stock_movements (id TEXT PRIMARY KEY, voucher_id TEXT NOT NULL, product_id TEXT NOT NULL, movement_type TEXT NOT NULL);",
        )
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO stock_movements (id, voucher_id, product_id, movement_type) VALUES
             ('sm-1', 'v1', 'p1', 'OUT'),
             ('sm-2', 'v1', 'p1', 'OUT')",
        )
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = pool.begin().await.unwrap();
        let mut map = crate::db::take_existing_stock_movement_ids(&mut tx, "v1")
            .await
            .unwrap();
        assert_eq!(
            crate::db::pop_or_new_stock_movement_id(&mut map, "p1", "OUT"),
            "sm-1"
        );
        assert_eq!(
            crate::db::pop_or_new_stock_movement_id(&mut map, "p1", "OUT"),
            "sm-2"
        );
        let fresh = crate::db::pop_or_new_stock_movement_id(&mut map, "p1", "OUT");
        assert_ne!(fresh, "sm-1");
        assert_ne!(fresh, "sm-2");
        assert!(!fresh.is_empty());
        tx.rollback().await.unwrap();

        pool.close().await;
        let _ = std::fs::remove_file(&db_path);
    }

    #[tokio::test]
    async fn test_local_row_matches_remote_skips_identical_echoes() {
        let db_path = std::env::temp_dir().join(format!(
            "kolabiz_echo_match_test_{}.db",
            uuid::Uuid::new_v4()
        ));
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let opts = SqliteConnectOptions::from_str(&url).expect("valid sqlite options");
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .expect("open temp pool");

        sqlx::query(
            "CREATE TABLE chart_of_accounts (id TEXT PRIMARY KEY, account_code TEXT, account_name TEXT, opening_balance REAL, is_active INTEGER, notes TEXT);",
        )
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO chart_of_accounts (id, account_code, account_name, opening_balance, is_active, notes)
             VALUES ('acc-1', '1001', 'Cash', 250.5, 1, NULL)",
        )
        .execute(&pool)
        .await
        .unwrap();

        let cols = vec![
            "id".to_string(),
            "account_code".to_string(),
            "account_name".to_string(),
            "opening_balance".to_string(),
            "is_active".to_string(),
            "notes".to_string(),
        ];
        let same_vals = vec![
            libsql::Value::Text("acc-1".to_string()),
            libsql::Value::Text("1001".to_string()),
            libsql::Value::Text("Cash".to_string()),
            libsql::Value::Real(250.5),
            libsql::Value::Integer(1),
            libsql::Value::Null,
        ];
        let diff_vals = vec![
            libsql::Value::Text("acc-1".to_string()),
            libsql::Value::Text("1001".to_string()),
            libsql::Value::Text("Petty Cash".to_string()),
            libsql::Value::Real(250.5),
            libsql::Value::Integer(1),
            libsql::Value::Null,
        ];

        let mut conn = pool.acquire().await.unwrap();
        assert!(
            local_row_matches_remote("chart_of_accounts", &cols, "id", "acc-1", &same_vals, &mut *conn).await,
            "Identical row should match and skip echo pull"
        );
        assert!(
            !local_row_matches_remote("chart_of_accounts", &cols, "id", "acc-1", &diff_vals, &mut *conn).await,
            "Changed field must not match"
        );
        assert!(
            !local_row_matches_remote("chart_of_accounts", &cols, "id", "acc-missing", &same_vals, &mut *conn).await,
            "Missing local row must not match"
        );

        drop(conn);
        pool.close().await;
        let _ = std::fs::remove_file(&db_path);
    }

    #[tokio::test]
    async fn test_quote_sql_list_pk_and_has_local_dirty_rows() {
        let pks = vec!["abc-1".to_string(), "42".to_string()];
        assert_eq!(quote_sql_list_pk(&pks), "'abc-1', 42, '42'");

        let db_path = std::env::temp_dir().join(format!(
            "kolabiz_dirty_check_test_{}.db",
            uuid::Uuid::new_v4()
        ));
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let opts = SqliteConnectOptions::from_str(&url).expect("valid sqlite options");
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .expect("open temp pool");

        sqlx::query("CREATE TABLE vouchers (id TEXT PRIMARY KEY, voucher_no TEXT, updated_at TEXT, created_at TEXT)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO vouchers (id, voucher_no, updated_at, created_at) VALUES ('v1', 'SAL-1', '2026-01-01 00:00:00', '2026-01-01 00:00:00')",
        )
        .execute(&pool)
        .await
        .unwrap();

        let mut conn = pool.acquire().await.unwrap();
        let schema = fetch_local_schema(&mut *conn).await.unwrap();
        assert!(
            !has_local_dirty_rows(&mut *conn, &schema, "2026-01-02 00:00:00").await,
            "Old row should not be marked dirty"
        );
        assert!(
            has_local_dirty_rows(&mut *conn, &schema, "2026-01-01 00:01:00").await,
            "Row within 120s lookback should be marked dirty"
        );

        sqlx::query(
            "INSERT INTO vouchers (id, voucher_no, updated_at, created_at) VALUES ('v2', 'SAL-2', NULL, '2026-01-02 00:00:00')",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        assert!(
            has_local_dirty_rows(&mut *conn, &schema, "2026-01-02 00:01:00").await,
            "Row with NULL updated_at and recent created_at must be marked dirty"
        );

        drop(conn);
        pool.close().await;
        let _ = std::fs::remove_file(&db_path);
    }
}
