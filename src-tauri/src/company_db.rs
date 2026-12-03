use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use sqlx::ConnectOptions;
use std::collections::HashMap;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::RwLock;

use serde::{Deserialize, Serialize};

// ===================== TYPES =====================

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct CompanyInfo {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub db_path: String,
    pub is_deleted: i64,
    pub is_primary: i64,
    pub is_secondary: i64,
    pub created_at: String,
    pub last_opened: Option<String>,
    #[sqlx(default)]
    pub sync_mode: String,
    #[sqlx(default)]
    pub cloud_url: Option<String>,
    #[sqlx(default)]
    pub cloud_token: Option<String>,
    #[sqlx(default)]
    pub last_synced_at: Option<String>,
    #[sqlx(default)]
    pub device_prefix: Option<String>,
    #[sqlx(default)]
    pub last_remote_seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompanyListItem {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub db_path: String,
    pub is_primary: bool,
    pub is_secondary: bool,
    pub created_at: String,
    pub last_opened: Option<String>,
    pub sync_mode: String,
    pub cloud_url: Option<String>,
    pub last_synced_at: Option<String>,
}

// ===================== REGISTRY =====================

pub struct DbRegistry {
    pub master_pool: SqlitePool,
    pub companies_dir: PathBuf,
    // keyed by company id
    pools: RwLock<HashMap<String, SqlitePool>>,
    // in-memory per app instance, not persisted to master.db
    active_id: RwLock<Option<String>>,
    // cached AppHandle so background tasks can emit Tauri events
    app_handle: RwLock<Option<tauri::AppHandle>>,
}

impl DbRegistry {
    pub fn new(master_pool: SqlitePool, companies_dir: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            master_pool,
            companies_dir,
            pools: RwLock::new(HashMap::new()),
            active_id: RwLock::new(None),
            app_handle: RwLock::new(None),
        })
    }

    /// Store the AppHandle so background async tasks can emit events to the frontend.
    pub async fn set_app_handle(&self, handle: tauri::AppHandle) {
        let mut h = self.app_handle.write().await;
        *h = Some(handle);
    }

    /// Retrieve the cached AppHandle (if any).
    pub async fn app_handle(&self) -> Option<tauri::AppHandle> {
        self.app_handle.read().await.clone()
    }

    /// Automatically discover and register any .db files found in the companies directory
    /// that are not yet recorded in master.db.
    pub async fn auto_discover_companies(&self) {
        if !self.companies_dir.exists() {
            let _ = std::fs::create_dir_all(&self.companies_dir);
            return;
        }

        let entries = match std::fs::read_dir(&self.companies_dir) {
            Ok(rd) => rd,
            Err(_) => return,
        };

        // Fetch existing db_paths from master.db
        let existing_paths: Vec<String> = sqlx::query_scalar("SELECT db_path FROM companies")
            .fetch_all(&self.master_pool)
            .await
            .unwrap_or_default();

        let normalized_existing: std::collections::HashSet<String> = existing_paths
            .into_iter()
            .map(|p| normalize_path_str(&p))
            .collect();

        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }

            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if ext.to_lowercase() != "db" {
                continue;
            }

            let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if file_name.starts_with("master")
                || file_name.ends_with("-wal")
                || file_name.ends_with("-shm")
            {
                continue;
            }

            let db_path_str = path.to_string_lossy().to_string();
            let norm_path = normalize_path_str(&db_path_str);

            if normalized_existing.contains(&norm_path) {
                continue;
            }

            // Unregistered .db file found! Read actual company name from company_profile inside this db
            let company_name = read_company_name_from_db(&db_path_str)
                .await
                .unwrap_or_else(|| {
                    path.file_stem()
                        .map(|s| format_stem_to_title(&s.to_string_lossy()))
                        .unwrap_or_else(|| "Restored Company".to_string())
                });

            let id = uuid::Uuid::now_v7().to_string();
            let slug = slugify(&company_name);

            println!(
                "REGISTRY: Auto-discovered external database file '{}' as company '{}'",
                db_path_str, company_name
            );

            let _ = sqlx::query(
                "INSERT INTO companies (id, name, slug, db_path) VALUES (?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(&company_name)
            .bind(&slug)
            .bind(&db_path_str)
            .execute(&self.master_pool)
            .await;
        }
    }

    /// Returns the pool for the currently active company.
    /// Returns an error string if no company is active.
    pub async fn active_pool(&self) -> Result<SqlitePool, String> {
        let active_id = self.active_id.read().await;
        let id = active_id
            .as_ref()
            .ok_or_else(|| "No company selected. Please select or create a company.".to_string())?
            .clone();
        drop(active_id);

        let pools = self.pools.read().await;
        pools
            .get(&id)
            .cloned()
            .ok_or_else(|| format!("Company pool not found for id: {}", id))
    }

    /// Returns the currently active company id.
    pub async fn active_company_id(&self) -> Option<String> {
        self.active_id.read().await.clone()
    }

    /// Close and evict a company connection pool from memory.
    pub async fn close_company_pool(&self, company_id: &str) {
        let mut pools = self.pools.write().await;
        if let Some(pool) = pools.remove(company_id) {
            pool.close().await;
        }
    }

    /// Set the active company by id. Opens pool if not already cached.
    pub async fn set_active_company(
        &self,
        company_id: &str,
        app_handle: &tauri::AppHandle,
    ) -> Result<CompanyInfo, String> {
        // Fetch company info from master.db
        let company = sqlx::query_as::<_, CompanyInfo>(
            "SELECT id, name, slug, db_path, is_deleted, is_primary, is_secondary, created_at, last_opened,
                    COALESCE(sync_mode, 'offline') as sync_mode, cloud_url, cloud_token, last_synced_at,
                    COALESCE(device_prefix, 'POS1') as device_prefix
             FROM companies WHERE id = ? AND is_deleted = 0",
        )
        .bind(company_id)
        .fetch_one(&self.master_pool)
        .await
        .map_err(|e| format!("Company not found: {}", e))?;

        // Verify the db file exists
        if !PathBuf::from(&company.db_path).exists() {
            return Err(format!(
                "Database file not found at: {}. Please check the storage location.",
                company.db_path
            ));
        }

        // Open pool if not cached
        {
            let pools = self.pools.read().await;
            if !pools.contains_key(company_id) {
                drop(pools);
                let pool = open_company_pool(&company.db_path).await?;
                // Run schema migrations on this pool
                crate::db::init_schema(&pool).await.map_err(|e| e.to_string())?;
                let mut pools = self.pools.write().await;
                pools.insert(company_id.to_string(), pool);
            }
        }

        // Set active
        {
            let mut active = self.active_id.write().await;
            *active = Some(company_id.to_string());
        }

        // Sync active cloud config cache for atomic sequence allocation and clean up any legacy device_prefix
        if company.sync_mode == "online" {
            if let (Some(url), Some(token)) = (&company.cloud_url, &company.cloud_token) {
                if !url.trim().is_empty() && !token.trim().is_empty() {
                    crate::cloud_sync::set_active_cloud_config(Some(
                        crate::cloud_sync::ActiveCloudConfig {
                            company_id: company.id.clone(),
                            url: url.trim().to_string(),
                            token: token.trim().to_string(),
                        },
                    ));
                } else {
                    crate::cloud_sync::set_active_cloud_config(None);
                }
            } else {
                crate::cloud_sync::set_active_cloud_config(None);
            }
        } else {
            crate::cloud_sync::set_active_cloud_config(None);
        }

        if let Ok(pool) = self.active_pool().await {
            let _ = sqlx::query("DELETE FROM app_settings WHERE setting_key = 'device_prefix'")
                .execute(&pool)
                .await;
        }

        // Update last_opened in master.db
        let _ = sqlx::query(
            "UPDATE companies SET last_opened = CURRENT_TIMESTAMP WHERE id = ?",
        )
        .bind(company_id)
        .execute(&self.master_pool)
        .await;

        // Update window title
        let _ = app_handle
            .get_webview_window("main")
            .map(|w| w.set_title(&format!("KolaBiz — {}", company.name)));

        Ok(company)
    }

    /// List all non-deleted companies whose DB file actually exists.
    pub async fn list_companies(&self) -> Result<Vec<CompanyListItem>, String> {
        // Auto-discover any .db files added directly to the companies directory
        self.auto_discover_companies().await;

        let all: Vec<CompanyInfo> = sqlx::query_as::<_, CompanyInfo>(
            "SELECT id, name, slug, db_path, is_deleted, is_primary, is_secondary, created_at, last_opened,
                    COALESCE(sync_mode, 'offline') as sync_mode, cloud_url, cloud_token, last_synced_at,
                    COALESCE(device_prefix, 'POS1') as device_prefix
             FROM companies WHERE is_deleted = 0 ORDER BY is_primary DESC, last_opened DESC, name ASC",
        )
        .fetch_all(&self.master_pool)
        .await
        .map_err(|e| e.to_string())?;

        // Filter to only companies whose DB file exists on disk
        let visible = all
            .into_iter()
            .filter(|c| PathBuf::from(&c.db_path).exists())
            .map(|c| CompanyListItem {
                id: c.id,
                name: c.name,
                slug: c.slug,
                db_path: c.db_path,
                is_primary: c.is_primary != 0,
                is_secondary: c.is_secondary != 0,
                created_at: c.created_at,
                last_opened: c.last_opened,
                sync_mode: c.sync_mode,
                cloud_url: c.cloud_url,
                last_synced_at: c.last_synced_at,
            })
            .collect();

        Ok(visible)
    }

    /// Create a new company. Returns the new company id.
    pub async fn create_company(
        &self,
        name: &str,
        custom_path: Option<String>,
        sync_mode: Option<String>,
        cloud_url: Option<String>,
        cloud_token: Option<String>,
        _app_handle: &tauri::AppHandle,
    ) -> Result<String, String> {
        let id = uuid::Uuid::now_v7().to_string();
        let slug = slugify(name);

        // Determine DB path
        let db_path = match custom_path {
            Some(p) => {
                let dir = PathBuf::from(&p);
                if !dir.exists() {
                    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                }
                dir.join(format!("{}.db", slug))
            }
            None => {
                let companies_dir = &self.companies_dir;
                std::fs::create_dir_all(companies_dir).map_err(|e| e.to_string())?;
                // Handle slug collisions
                let mut candidate = companies_dir.join(format!("{}.db", slug));
                let mut counter = 1u32;
                while candidate.exists() {
                    candidate = companies_dir.join(format!("{}_{}.db", slug, counter));
                    counter += 1;
                }
                candidate
            }
        };

        let db_path_str = db_path.to_string_lossy().to_string();

        // Create the DB file and run schema
        let pool = open_company_pool(&db_path_str).await?;
        crate::db::init_schema(&pool)
            .await
            .map_err(|e| e.to_string())?;

        let mode = sync_mode.unwrap_or_else(|| "offline".to_string());

        // Insert into master.db
        sqlx::query(
            "INSERT INTO companies (id, name, slug, db_path, sync_mode, cloud_url, cloud_token)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(name)
        .bind(&slug)
        .bind(&db_path_str)
        .bind(&mode)
        .bind(&cloud_url)
        .bind(&cloud_token)
        .execute(&self.master_pool)
        .await
        .map_err(|e| e.to_string())?;

        // Cache the pool
        {
            let mut pools = self.pools.write().await;
            pools.insert(id.clone(), pool);
        }

        Ok(id)
    }

    /// Soft-delete a company (level 1).
    pub async fn soft_delete_company(&self, company_id: &str) -> Result<(), String> {
        // Cannot delete the currently active company
        let active = self.active_id.read().await;
        if active.as_deref() == Some(company_id) {
            return Err("Cannot delete the currently active company. Please switch to another company first.".to_string());
        }
        drop(active);

        sqlx::query(
            "UPDATE companies SET is_deleted = 1, deleted_at = CURRENT_TIMESTAMP WHERE id = ?",
        )
        .bind(company_id)
        .execute(&self.master_pool)
        .await
        .map_err(|e| e.to_string())?;

        // Evict from pool cache
        let mut pools = self.pools.write().await;
        if let Some(pool) = pools.remove(company_id) {
            pool.close().await;
        }

        Ok(())
    }

    /// Hard-delete a company (level 2) — permanently deletes the DB file.
    pub async fn hard_delete_company(&self, company_id: &str) -> Result<(), String> {
        let active = self.active_id.read().await;
        if active.as_deref() == Some(company_id) {
            return Err("Cannot permanently delete the currently active company.".to_string());
        }
        drop(active);

        // Get the db_path before deletion
        let company: Option<(String, String)> = sqlx::query_as(
            "SELECT id, db_path FROM companies WHERE id = ?",
        )
        .bind(company_id)
        .fetch_optional(&self.master_pool)
        .await
        .map_err(|e| e.to_string())?;

        if let Some((_, db_path)) = company {
            // Close pool if open
            {
                let mut pools = self.pools.write().await;
                if let Some(pool) = pools.remove(company_id) {
                    pool.close().await;
                }
            }

            // Delete the .db file
            let path = PathBuf::from(&db_path);
            if path.exists() {
                std::fs::remove_file(&path).map_err(|e| {
                    format!("Failed to delete database file: {}", e)
                })?;
                // Also delete WAL/SHM files if present
                let _ = std::fs::remove_file(format!("{}-wal", db_path));
                let _ = std::fs::remove_file(format!("{}-shm", db_path));
            }

            // Remove from master.db
            sqlx::query("DELETE FROM companies WHERE id = ?")
                .bind(company_id)
                .execute(&self.master_pool)
                .await
                .map_err(|e| e.to_string())?;
        }

        Ok(())
    }

    /// Rename a company.
    pub async fn rename_company(&self, company_id: &str, new_name: &str) -> Result<(), String> {
        sqlx::query("UPDATE companies SET name = ? WHERE id = ?")
            .bind(new_name)
            .bind(company_id)
            .execute(&self.master_pool)
            .await
            .map_err(|e| e.to_string())?;

        Ok(())
    }

    /// Set a company as primary (exactly one primary at a time).
    pub async fn set_primary_company(&self, company_id: &str) -> Result<(), String> {
        // Clear existing primary
        sqlx::query("UPDATE companies SET is_primary = 0")
            .execute(&self.master_pool)
            .await
            .map_err(|e| e.to_string())?;
        // Set new primary; also clear secondary if same company
        sqlx::query("UPDATE companies SET is_primary = 1, is_secondary = CASE WHEN id = ? THEN 0 ELSE is_secondary END WHERE id = ?")
            .bind(company_id)
            .bind(company_id)
            .execute(&self.master_pool)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Set a company as secondary (exactly one secondary at a time).
    pub async fn set_secondary_company(&self, company_id: &str) -> Result<(), String> {
        // Clear existing secondary
        sqlx::query("UPDATE companies SET is_secondary = 0")
            .execute(&self.master_pool)
            .await
            .map_err(|e| e.to_string())?;
        // Set new secondary; also clear primary if same company
        sqlx::query("UPDATE companies SET is_secondary = 1, is_primary = CASE WHEN id = ? THEN 0 ELSE is_primary END WHERE id = ?")
            .bind(company_id)
            .bind(company_id)
            .execute(&self.master_pool)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Get the primary company id, if set.
    pub async fn get_primary_company_id(&self) -> Option<String> {
        sqlx::query_as::<_, (String,)>(
            "SELECT id FROM companies WHERE is_primary = 1 AND is_deleted = 0 LIMIT 1",
        )
        .fetch_optional(&self.master_pool)
        .await
        .ok()
        .flatten()
        .map(|(id,)| id)
    }

    /// Returns true if at least one company exists (non-deleted) in master.db.
    pub async fn has_any_company(&self) -> bool {
        let count: Result<(i64,), _> =
            sqlx::query_as("SELECT COUNT(*) FROM companies WHERE is_deleted = 0")
                .fetch_one(&self.master_pool)
                .await;
        count.map(|(n,)| n > 0).unwrap_or(false)
    }

    /// Get info for the currently active company.
    pub async fn get_active_company_info(&self) -> Result<Option<CompanyInfo>, String> {
        let active_id = self.active_id.read().await;
        let id = match active_id.as_ref() {
            Some(id) => id.clone(),
            None => return Ok(None),
        };
        drop(active_id);

        let company = sqlx::query_as::<_, CompanyInfo>(
            "SELECT id, name, slug, db_path, is_deleted, is_primary, is_secondary, created_at, last_opened,
                    COALESCE(sync_mode, 'offline') as sync_mode, cloud_url, cloud_token, last_synced_at,
                    COALESCE(device_prefix, 'POS1') as device_prefix,
                    COALESCE(last_remote_seq, 0) as last_remote_seq
             FROM companies WHERE id = ?",
        )
        .bind(&id)
        .fetch_optional(&self.master_pool)
        .await
        .map_err(|e| e.to_string())?;

        Ok(company)
    }

    /// Fetch full company info by id (including cloud configuration).
    pub async fn get_company_by_id(&self, company_id: &str) -> Result<Option<CompanyInfo>, String> {
        sqlx::query_as::<_, CompanyInfo>(
            "SELECT id, name, slug, db_path, is_deleted, is_primary, is_secondary, created_at, last_opened,
                    COALESCE(sync_mode, 'offline') as sync_mode, cloud_url, cloud_token, last_synced_at,
                    COALESCE(device_prefix, 'POS1') as device_prefix,
                    COALESCE(last_remote_seq, 0) as last_remote_seq
             FROM companies WHERE id = ? AND is_deleted = 0",
        )
        .bind(company_id)
        .fetch_optional(&self.master_pool)
        .await
        .map_err(|e| e.to_string())
    }

    /// Update company cloud configuration (sync mode, URL, token).
    pub async fn update_company_cloud_settings(
        &self,
        company_id: &str,
        sync_mode: &str,
        cloud_url: Option<&str>,
        cloud_token: Option<&str>,
    ) -> Result<(), String> {
        sqlx::query(
            "UPDATE companies
             SET sync_mode = ?,
                 cloud_url = ?,
                 cloud_token = ?,
                 device_prefix = NULL
             WHERE id = ?",
        )
        .bind(sync_mode)
        .bind(cloud_url)
        .bind(cloud_token)
        .bind(company_id)
        .execute(&self.master_pool)
        .await
        .map_err(|e| e.to_string())?;

        // Refresh active cloud config cache if this is the active company
        if self.active_id.read().await.as_deref() == Some(company_id) {
            if sync_mode == "online" {
                if let (Some(u), Some(t)) = (cloud_url, cloud_token) {
                    if !u.trim().is_empty() && !t.trim().is_empty() {
                        crate::cloud_sync::set_active_cloud_config(Some(
                            crate::cloud_sync::ActiveCloudConfig {
                                company_id: company_id.to_string(),
                                url: u.trim().to_string(),
                                token: t.trim().to_string(),
                            },
                        ));
                    } else {
                        crate::cloud_sync::set_active_cloud_config(None);
                    }
                } else {
                    crate::cloud_sync::set_active_cloud_config(None);
                }
            } else {
                crate::cloud_sync::set_active_cloud_config(None);
            }
        }

        // Remove any legacy device_prefix setting from app_settings
        if let Some(pool) = self.pools.read().await.get(company_id).cloned() {
            let _ = sqlx::query("DELETE FROM app_settings WHERE setting_key = 'device_prefix'")
                .execute(&pool)
                .await;
        }

        Ok(())
    }

    /// Update the last_synced_at timestamp and remote changelog cursor.
    pub async fn update_sync_cursors(
        &self,
        company_id: &str,
        remote_seq: i64,
    ) -> Result<(), String> {
        sqlx::query(
            "UPDATE companies
             SET last_synced_at = CURRENT_TIMESTAMP,
                 last_remote_seq = MAX(COALESCE(last_remote_seq, 0), ?)
             WHERE id = ?",
        )
        .bind(remote_seq)
        .bind(company_id)
        .execute(&self.master_pool)
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Update the last_synced_at timestamp to now.
    pub async fn update_last_synced(&self, company_id: &str) -> Result<(), String> {
        sqlx::query("UPDATE companies SET last_synced_at = CURRENT_TIMESTAMP WHERE id = ?")
            .bind(company_id)
            .execute(&self.master_pool)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

// ===================== HELPERS =====================

/// Open (or create) a SQLite pool for a company DB file.
/// Enables WAL mode for safe concurrent access.
async fn open_company_pool(db_path: &str) -> Result<SqlitePool, String> {
    let url = format!("sqlite:{}?mode=rwc", db_path);
    let options = SqliteConnectOptions::from_str(&url)
        .map_err(|e| e.to_string())?
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        .busy_timeout(std::time::Duration::from_secs(15))
        .disable_statement_logging();

    SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .map_err(|e| format!("Failed to open company database: {}", e))
}

/// Convert a company name to a filesystem-safe slug.
fn slugify(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect::<String>()
        .split('_')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}

// ===================== MASTER DB INIT =====================

/// Initialize master.db and return the pool + DbRegistry.
pub async fn init_registry(
    app_handle: &tauri::AppHandle,
) -> Result<Arc<DbRegistry>, Box<dyn std::error::Error>> {
    let app_dir = app_handle.path().app_data_dir()?;
    std::fs::create_dir_all(&app_dir)?;

    let master_path = app_dir.join("master.db");
    let master_url = format!("sqlite:{}?mode=rwc", master_path.display());

    let master_options = SqliteConnectOptions::from_str(&master_url)?
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        .disable_statement_logging();

    let master_pool = SqlitePoolOptions::new()
        .max_connections(3)
        .connect_with(master_options)
        .await?;

    // Init master schema
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS companies (
            id          TEXT PRIMARY KEY,
            name        TEXT NOT NULL,
            slug        TEXT NOT NULL,
            db_path     TEXT NOT NULL,
            is_deleted  INTEGER NOT NULL DEFAULT 0,
            is_primary  INTEGER NOT NULL DEFAULT 0,
            is_secondary INTEGER NOT NULL DEFAULT 0,
            deleted_at  DATETIME,
            created_at  DATETIME DEFAULT CURRENT_TIMESTAMP,
            last_opened DATETIME,
            sync_mode   TEXT NOT NULL DEFAULT 'offline',
            cloud_url   TEXT,
            cloud_token TEXT,
            last_synced_at DATETIME,
            device_prefix TEXT DEFAULT 'POS1'
        )",
    )
    .execute(&master_pool)
    .await?;

    // Migration: add columns if not exists (safe on fresh dbs)
    let _ = sqlx::query("ALTER TABLE companies ADD COLUMN is_deleted INTEGER NOT NULL DEFAULT 0")
        .execute(&master_pool)
        .await;
    let _ = sqlx::query("ALTER TABLE companies ADD COLUMN deleted_at DATETIME")
        .execute(&master_pool)
        .await;
    let _ = sqlx::query("ALTER TABLE companies ADD COLUMN is_primary INTEGER NOT NULL DEFAULT 0")
        .execute(&master_pool)
        .await;
    let _ = sqlx::query("ALTER TABLE companies ADD COLUMN is_secondary INTEGER NOT NULL DEFAULT 0")
        .execute(&master_pool)
        .await;
    let _ = sqlx::query("ALTER TABLE companies ADD COLUMN sync_mode TEXT NOT NULL DEFAULT 'offline'")
        .execute(&master_pool)
        .await;
    let _ = sqlx::query("ALTER TABLE companies ADD COLUMN cloud_url TEXT")
        .execute(&master_pool)
        .await;
    let _ = sqlx::query("ALTER TABLE companies ADD COLUMN cloud_token TEXT")
        .execute(&master_pool)
        .await;
    let _ = sqlx::query("ALTER TABLE companies ADD COLUMN last_synced_at DATETIME")
        .execute(&master_pool)
        .await;
    let _ = sqlx::query("ALTER TABLE companies ADD COLUMN device_prefix TEXT DEFAULT 'POS1'")
        .execute(&master_pool)
        .await;
    let _ = sqlx::query("ALTER TABLE companies ADD COLUMN last_remote_seq INTEGER NOT NULL DEFAULT 0")
        .execute(&master_pool)
        .await;

    let companies_dir = app_dir.join("companies");
    std::fs::create_dir_all(&companies_dir)?;

    let registry = DbRegistry::new(master_pool, companies_dir.clone());

    // ---- Migration: adopt existing erp.db as "Default Company" if no companies registered ----
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM companies")
        .fetch_one(&registry.master_pool)
        .await?;

    if count.0 == 0 {
        let legacy_path = app_dir.join("erp.db");
        if legacy_path.exists() {
            // ── Read actual company name from erp.db's company_profile ────────
            let company_name: String = {
                let legacy_url = format!(
                    "sqlite:{}?mode=ro",
                    legacy_path.to_string_lossy()
                );
                match SqliteConnectOptions::from_str(&legacy_url) {
                    Ok(opts) => {
                        match SqlitePoolOptions::new()
                            .max_connections(1)
                            .connect_with(opts)
                            .await
                        {
                            Ok(tmp_pool) => {
                                let row: Option<(String,)> = sqlx::query_as(
                                    "SELECT company_name FROM company_profile LIMIT 1",
                                )
                                .fetch_optional(&tmp_pool)
                                .await
                                .unwrap_or(None);
                                tmp_pool.close().await;
                                row.map(|(n,)| n)
                                    .filter(|n| !n.trim().is_empty())
                                    .unwrap_or_else(|| "Default Company".to_string())
                            }
                            Err(_) => "Default Company".to_string(),
                        }
                    }
                    Err(_) => "Default Company".to_string(),
                }
            };

            let slug = slugify(&company_name);

            // Handle filename collisions
            let mut new_path = companies_dir.join(format!("{}.db", slug));
            let mut counter = 1u32;
            while new_path.exists() {
                new_path = companies_dir.join(format!("{}_{}.db", slug, counter));
                counter += 1;
            }

            // Copy rather than rename — safer (leaves original as backup)
            std::fs::copy(&legacy_path, &new_path)?;

            let id = uuid::Uuid::now_v7().to_string();
            sqlx::query(
                "INSERT INTO companies (id, name, slug, db_path, is_primary) VALUES (?, ?, ?, ?, 1)",
            )
            .bind(&id)
            .bind(&company_name)
            .bind(&slug)
            .bind(new_path.to_string_lossy().as_ref())
            .execute(&registry.master_pool)
            .await?;

            println!(
                "REGISTRY: Adopted existing erp.db as '{}' → {}",
                company_name,
                new_path.display()
            );
        }
    }

    // Auto-discover any pre-existing or copied .db files in companies directory
    registry.auto_discover_companies().await;

    Ok(registry)
}

fn normalize_path_str(p: &str) -> String {
    std::path::Path::new(p)
        .canonicalize()
        .map(|cp| cp.to_string_lossy().to_string())
        .unwrap_or_else(|_| p.to_string())
        .replace('\\', "/")
        .to_lowercase()
}

fn format_stem_to_title(stem: &str) -> String {
    stem.replace(['_', '-'], " ")
        .split_whitespace()
        .map(|word| {
            let mut c = word.chars();
            match c.next() {
                None => String::new(),
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

async fn read_company_name_from_db(db_path: &str) -> Option<String> {
    let db_url = format!("sqlite:{}?mode=ro", db_path);
    let opts = match SqliteConnectOptions::from_str(&db_url) {
        Ok(o) => o.disable_statement_logging(),
        Err(_) => return None,
    };

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .ok()?;

    let row: Option<(String,)> = sqlx::query_as(
        "SELECT company_name FROM company_profile LIMIT 1",
    )
    .fetch_optional(&pool)
    .await
    .unwrap_or(None);

    pool.close().await;

    row.map(|(n,)| n).filter(|n| !n.trim().is_empty())
}
