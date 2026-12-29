use crate::company_db::DbRegistry;
use serde::{Deserialize, Serialize};
use sqlx::{Column, Row};
use std::sync::Arc;
use tauri::{Manager, State};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Debug, Serialize, Deserialize)]
pub struct PrintSettings {
    pub silent_print: bool,
    pub default_printer: Option<String>,
}

impl Default for PrintSettings {
    fn default() -> Self {
        PrintSettings {
            silent_print: false,
            default_printer: None,
        }
    }
}

/// Get a specific app setting by key
#[tauri::command]
pub async fn get_app_setting(
    registry: State<'_, Arc<DbRegistry>>,
    key: String,
) -> Result<Option<String>, String> {
    let pool = registry.active_pool().await?;
    let result = sqlx::query_scalar::<_, String>(
        "SELECT setting_value FROM app_settings WHERE setting_key = ?",
    )
    .bind(&key)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(result)
}

/// Set an app setting (upsert)
#[tauri::command]
pub async fn set_app_setting(
    registry: State<'_, Arc<DbRegistry>>,
    key: String,
    value: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    sqlx::query(
        "INSERT INTO app_settings (id, setting_key, setting_value, updated_at) 
         VALUES (hex(randomblob(16)), ?, ?, CURRENT_TIMESTAMP)
         ON CONFLICT(setting_key) DO UPDATE SET 
         setting_value = excluded.setting_value,
         updated_at = CURRENT_TIMESTAMP",
    )
    .bind(&key)
    .bind(&value)
    .execute(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(())
}

/// Get print settings
#[tauri::command]
pub async fn get_print_settings(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<PrintSettings, String> {
    let pool = registry.active_pool().await?;
    let silent = sqlx::query_scalar::<_, String>(
        "SELECT setting_value FROM app_settings WHERE setting_key = ?",
    )
    .bind("silent_print")
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;
    let printer = sqlx::query_scalar::<_, String>(
        "SELECT setting_value FROM app_settings WHERE setting_key = ?",
    )
    .bind("default_printer")
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(PrintSettings {
        silent_print: silent.map(|v| v == "true").unwrap_or(false),
        default_printer: printer,
    })
}

/// Save print settings
#[tauri::command]
pub async fn save_print_settings(
    registry: State<'_, Arc<DbRegistry>>,
    settings: PrintSettings,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let upsert = "INSERT INTO app_settings (id, setting_key, setting_value, updated_at) 
         VALUES (hex(randomblob(16)), ?, ?, CURRENT_TIMESTAMP)
         ON CONFLICT(setting_key) DO UPDATE SET 
         setting_value = excluded.setting_value, updated_at = CURRENT_TIMESTAMP";
    sqlx::query(upsert)
        .bind("silent_print")
        .bind(settings.silent_print.to_string())
        .execute(&pool)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(printer) = settings.default_printer {
        sqlx::query(upsert)
            .bind("default_printer")
            .bind(printer)
            .execute(&pool)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Get list of available system printers (Windows)
#[tauri::command]
pub async fn get_system_printers() -> Result<Vec<String>, String> {
    #[cfg(target_os = "windows")]
    {
        use std::process::Command;

        // Use PowerShell to get printer list
        let output = Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "-Command",
                "Get-Printer | Select-Object -ExpandProperty Name",
            ])
            .output()
            .map_err(|e| format!("Failed to get printers: {}", e))?;

        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let printers: Vec<String> = stdout
                .lines()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            Ok(printers)
        } else {
            Err("Failed to enumerate printers".to_string())
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        // For non-Windows, return empty or use lpstat
        Ok(vec![])
    }
}

/// Get the default system printer (Windows)
#[tauri::command]
pub async fn get_default_printer() -> Result<Option<String>, String> {
    #[cfg(target_os = "windows")]
    {
        use std::process::Command;

        let output = Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["-Command", "Get-Printer | Where-Object {$_.IsDefault -eq $true} | Select-Object -ExpandProperty Name"])
            .output()
            .map_err(|e| format!("Failed to get default printer: {}", e))?;

        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if stdout.is_empty() {
                Ok(None)
            } else {
                Ok(Some(stdout))
            }
        } else {
            Ok(None)
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        Ok(None)
    }
}

/// Print HTML content silently to the default printer (Windows).
/// Strategy:
///   1. Try headless Microsoft Edge (or Chrome) with --print-to-default-printer
///      (and optionally --printer-name=<name>). No window, no dialog.
///   2. Fallback: PowerShell Out-Printer (renders raw text, but avoids any pop-up).
#[tauri::command]
pub async fn print_silently(
    app_handle: tauri::AppHandle,
    html_content: String,
    printer_name: Option<String>,
) -> Result<(), String> {
    use std::io::Write;
    use std::process::Command;

    // Write invoice HTML to a temp file
    let temp_dir = app_handle
        .path()
        .temp_dir()
        .map_err(|e| format!("Failed to get temp dir: {}", e))?;

    let temp_file = temp_dir.join("print_temp.html");
    {
        let mut file = std::fs::File::create(&temp_file)
            .map_err(|e| format!("Failed to create temp file: {}", e))?;
        file.write_all(html_content.as_bytes())
            .map_err(|e| format!("Failed to write temp file: {}", e))?;
    }

    #[cfg(target_os = "windows")]
    {
        let printer = printer_name.unwrap_or_default();
        let temp_path = temp_file.to_str().unwrap().to_string();
        let file_url = format!("file:///{}", temp_path.replace('\\', "/"));

        // --- Attempt 1: Headless Edge or Chrome ---
        let browser_candidates = [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        ];

        let browser = browser_candidates
            .iter()
            .find(|p| std::path::Path::new(p).exists())
            .copied();

        if let Some(browser_path) = browser {
            let mut args: Vec<String> = vec![
                "--headless=new".to_string(),
                "--disable-gpu".to_string(),
                "--run-all-compositor-stages-before-draw".to_string(),
                "--disable-extensions".to_string(),
                "--no-first-run".to_string(),
                "--no-default-browser-check".to_string(),
                "--print-to-default-printer".to_string(),
            ];

            if !printer.is_empty() {
                args.push(format!("--printer-name={}", printer));
            }

            args.push(file_url.clone());

            match Command::new(browser_path)
                .creation_flags(CREATE_NO_WINDOW)
                .args(&args)
                .spawn()
            {
                Ok(_) => return Ok(()),
                Err(e) => {
                    eprintln!("Headless browser print failed, falling back to PowerShell: {}", e);
                }
            }
        }

        // --- Fallback: PowerShell Out-Printer ---
        let escaped_path = temp_path.replace('\'', "''");
        let ps_script = if printer.is_empty() {
            format!("Get-Content -Raw '{}' | Out-Printer", escaped_path)
        } else {
            let escaped_printer = printer.replace('\'', "''");
            format!(
                "Get-Content -Raw '{}' | Out-Printer -Name '{}'",
                escaped_path, escaped_printer
            )
        };

        match Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["-NoProfile", "-NonInteractive", "-Command", &ps_script])
            .spawn()
        {
            Ok(_) => Ok(()),
            Err(e) => Err(format!("Print failed: {}", e)),
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        Err("Silent printing is only supported on Windows".to_string())
    }
}


/// Get voucher settings for a specific voucher type
#[tauri::command]
pub async fn get_voucher_settings(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_type: String,
) -> Result<Option<serde_json::Value>, String> {
    let pool = registry.active_pool().await?;
    let result = sqlx::query_scalar::<_, String>(
        "SELECT settings FROM voucher_settings WHERE voucher_type = ?",
    )
    .bind(&voucher_type)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    match result {
        Some(json_str) => serde_json::from_str(&json_str)
            .map(Some)
            .map_err(|e| e.to_string()),
        None => Ok(None),
    }
}

/// Save voucher settings for a specific voucher type
#[tauri::command]
pub async fn save_voucher_settings(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_type: String,
    settings: serde_json::Value,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let settings_json = serde_json::to_string(&settings).map_err(|e| e.to_string())?;

    sqlx::query(
        "INSERT INTO voucher_settings (voucher_type, settings, updated_at) 
         VALUES (?, ?, CURRENT_TIMESTAMP)
         ON CONFLICT(voucher_type) DO UPDATE SET 
         settings = excluded.settings,
         updated_at = CURRENT_TIMESTAMP",
    )
    .bind(&voucher_type)
    .bind(&settings_json)
    .execute(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(())
}

/// Reset database data based on selected options
#[tauri::command]
pub async fn reset_database_data(
    registry: State<'_, Arc<DbRegistry>>,
    mode: String,
    voucher_types: Vec<String>,
    master_tables: Vec<String>,
    reset_sequences: bool,
) -> Result<String, String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Enable foreign keys explicitly to ensure data integrity or cascading
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // 1. Delete selected Voucher Types first (Child tables)
    // This allows deleting master data later if referenced vouchers are removed
    for v_type in &voucher_types {
        if v_type == "service_order" {
            // Service orders live in their own tables, not in `vouchers`
            sqlx::query("DELETE FROM service_order_status_log")
                .execute(&mut *tx)
                .await
                .map_err(|e| format!("Failed to delete service_order_status_log: {}", e))?;
            sqlx::query("DELETE FROM service_order_parts")
                .execute(&mut *tx)
                .await
                .map_err(|e| format!("Failed to delete service_order_parts: {}", e))?;
            sqlx::query("DELETE FROM service_order_labour")
                .execute(&mut *tx)
                .await
                .map_err(|e| format!("Failed to delete service_order_labour: {}", e))?;
            sqlx::query("DELETE FROM service_orders")
                .execute(&mut *tx)
                .await
                .map_err(|e| format!("Failed to delete service_orders: {}", e))?;

            if reset_sequences {
                sqlx::query("UPDATE voucher_sequences SET next_number = 1 WHERE voucher_type = 'service_order'")
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| format!("Failed to reset service_order sequence: {}", e))?;
            }
            continue;
        }

        // Delete vouchers of this type
        // Note: voucher_items, journal_entries, etc. are ON DELETE CASCADE in schema
        sqlx::query("DELETE FROM vouchers WHERE voucher_type = ?")
            .bind(v_type)
            .execute(&mut *tx)
            .await
            .map_err(|e| format!("Failed to delete vouchers of type {}: {}", v_type, e))?;

        // Reset sequence if requested
        if reset_sequences {
            sqlx::query("UPDATE voucher_sequences SET next_number = 1 WHERE voucher_type = ?")
                .bind(v_type)
                .execute(&mut *tx)
                .await
                .map_err(|e| format!("Failed to reset sequence for {}: {}", v_type, e))?;
        }
    }


    // 2. Delete Master Tables (if mode is full)
    // We execute these in a specific dependency order to avoid FK violations
    if mode == "full" {
        // Defined order: Children first, then Parents
        let deletion_order = [
            "payment_allocations", // Refers vouchers (must go before vouchers cascade)
            "opening_balances",    // Refers accounts
            "stock_movements",     // Refers vouchers/products (should be gone via vouchers cascade, but just in case)
            "custom_orders",       // Custom orders (own table hierarchy)
            "products",            // Refers groups/units
            "services",            // Refers units; referenced by voucher_items (cleared via voucher cascade)
            "product_groups",
            "employees",           // Refers accounts
            "customers",           // Legacy table
            "suppliers",           // Legacy table
            "chart_of_accounts",   // Refers nothing (internal self-ref)
            "gst_tax_slabs",       // Independent master table
        ];

        for table_key in deletion_order.iter() {
            // Check if user selected this table to be reset
            let should_delete = master_tables.contains(&table_key.to_string());

            if should_delete {
                match *table_key {
                    "opening_balances" => {
                        sqlx::query("DELETE FROM opening_balances")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "products" => {
                        sqlx::query("DELETE FROM products")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "services" => {
                        // Soft-delete so historical voucher descriptions remain intact,
                        // or hard-delete if the user explicitly chose to wipe them.
                        sqlx::query("DELETE FROM services")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "product_groups" => {
                        sqlx::query("DELETE FROM product_groups")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "employees" => {
                        sqlx::query("DELETE FROM employees")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "customers" => {
                        // Delete from legacy table and Chart of Accounts (party_type='Customer')
                        sqlx::query("DELETE FROM customers")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        sqlx::query("DELETE FROM chart_of_accounts WHERE party_type = 'Customer'")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "suppliers" => {
                        // Delete from legacy table and Chart of Accounts (party_type='Supplier')
                        sqlx::query("DELETE FROM suppliers")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        sqlx::query("DELETE FROM chart_of_accounts WHERE party_type = 'Supplier'")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "chart_of_accounts" => {
                        // Delete all non-system accounts (excluding those we might have just deleted via customers/suppliers)
                        // This wipes the remaining ledger accounts
                        sqlx::query("DELETE FROM chart_of_accounts WHERE is_system = 0")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "custom_orders" => {
                        // Delete child tables first (ON DELETE CASCADE may cover these, but be explicit)
                        sqlx::query("DELETE FROM custom_order_materials")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        sqlx::query("DELETE FROM custom_order_purchases")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        sqlx::query("DELETE FROM custom_order_services")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        sqlx::query("DELETE FROM custom_orders")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        // Reset the custom_order sequence
                        if reset_sequences {
                            sqlx::query("UPDATE voucher_sequences SET next_number = 1 WHERE voucher_type = 'custom_order'")
                                .execute(&mut *tx)
                                .await
                                .map_err(|e| format!("Failed to reset custom_order sequence: {}", e))?;
                        }
                    }
                    "payment_allocations" => {
                        sqlx::query("DELETE FROM payment_allocations")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "gst_tax_slabs" => {
                        // Only delete non-system/user-created slabs to preserve the required defaults
                        sqlx::query("DELETE FROM gst_tax_slabs WHERE id NOT IN ('gst_0','gst_5','gst_18','gst_28','gst_apparel')")
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    _ => {}
                }
            }
        }
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok("Database reset completed successfully".to_string())
}

#[derive(Debug, Serialize)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<serde_json::Value>>,
    pub rows_affected: u64,
    pub is_select: bool,
}

/// Execute a raw SQL query against the database
#[tauri::command]
pub async fn execute_raw_query(
    registry: State<'_, Arc<DbRegistry>>,
    query: String,
) -> Result<QueryResult, String> {
    let pool = registry.active_pool().await?;
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err("Query cannot be empty".to_string());
    }

    // Determine if this is a SELECT-like query (ignoring leading SQL line comments)
    let first_non_comment = trimmed
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("--"))
        .unwrap_or(trimmed);
    let upper = first_non_comment.to_uppercase();
    let is_select = upper.starts_with("SELECT")
        || upper.starts_with("PRAGMA")
        || upper.starts_with("EXPLAIN")
        || upper.starts_with("WITH");

    if is_select {
        // Execute as a query that returns rows
        let rows = sqlx::query(trimmed)
            .fetch_all(&pool)
            .await
            .map_err(|e| e.to_string())?;

        if rows.is_empty() {
            return Ok(QueryResult {
                columns: vec![],
                rows: vec![],
                rows_affected: 0,
                is_select: true,
            });
        }

        // Extract column names from the first row
        let columns: Vec<String> = rows[0]
            .columns()
            .iter()
            .map(|c| c.name().to_string())
            .collect();

        // Convert each row to a Vec of JSON values
        let mut result_rows: Vec<Vec<serde_json::Value>> = Vec::new();
        for row in &rows {
            let mut row_values: Vec<serde_json::Value> = Vec::new();
            for (i, _col) in columns.iter().enumerate() {
                // Try to get the value as different types
                let value: serde_json::Value = if let Ok(v) = row.try_get::<String, _>(i) {
                    serde_json::Value::String(v)
                } else if let Ok(v) = row.try_get::<i64, _>(i) {
                    serde_json::json!(v)
                } else if let Ok(v) = row.try_get::<f64, _>(i) {
                    serde_json::json!(v)
                } else if let Ok(v) = row.try_get::<bool, _>(i) {
                    serde_json::json!(v)
                } else if let Ok(true) = row.try_get::<Option<String>, _>(i).map(|v| v.is_none()) {
                    serde_json::Value::Null
                } else {
                    serde_json::Value::String("(binary)".to_string())
                };
                row_values.push(value);
            }
            result_rows.push(row_values);
        }

        Ok(QueryResult {
            columns,
            rows: result_rows,
            rows_affected: 0,
            is_select: true,
        })
    } else {
        // Execute as a mutating statement/script (INSERT, UPDATE, DELETE, DDL, etc.)
        let rows_affected = if let Some(cloud_cfg) = crate::cloud_sync::get_active_cloud_config() {
            crate::cloud_sync::execute_and_broadcast_cloud_sql(
                &pool,
                &cloud_cfg.url,
                &cloud_cfg.token,
                trimmed,
            )
            .await?
        } else {
            let result = sqlx::raw_sql(trimmed)
                .execute(&pool)
                .await
                .map_err(|e| e.to_string())?;
            result.rows_affected()
        };

        Ok(QueryResult {
            columns: vec![],
            rows: vec![],
            rows_affected,
            is_select: false,
        })
    }
}

// ============= VOUCHER SEQUENCES =============

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct VoucherSequence {
    pub id: String,
    pub voucher_type: String,
    pub prefix: String,
    pub next_number: i64,
    pub padding: i64,
    pub suffix: Option<String>,
    pub separator: String,
    pub include_financial_year: bool,
    pub reset_yearly: bool,
}

#[tauri::command]
pub async fn list_voucher_sequences(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<VoucherSequence>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, VoucherSequence>(
        "SELECT * FROM voucher_sequences ORDER BY voucher_type ASC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[derive(Deserialize)]
pub struct UpdateVoucherSequence {
    pub prefix: String,
    pub next_number: i64,
    pub padding: i64,
    pub suffix: Option<String>,
    pub separator: String,
    pub include_financial_year: bool,
    pub reset_yearly: bool,
}

#[tauri::command]
pub async fn update_voucher_sequence(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    data: UpdateVoucherSequence,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    sqlx::query(
        "UPDATE voucher_sequences 
         SET prefix = ?, next_number = ?, padding = ?, suffix = ?, separator = ?, include_financial_year = ?, reset_yearly = ?
         WHERE id = ?",
    )
    .bind(&data.prefix)
    .bind(data.next_number)
    .bind(data.padding)
    .bind(data.suffix.as_deref().unwrap_or(""))
    .bind(&data.separator)
    .bind(data.include_financial_year)
    .bind(data.reset_yearly)
    .bind(&id)
    .execute(&pool)
    .await
    .map_err(|e| e.to_string())?;

    crate::cloud_sync::push_voucher_sequence_update(&pool, &id).await;

    Ok(())
}

#[tauri::command]
pub async fn preview_voucher_number(
    _pool: State<'_, Arc<DbRegistry>>,
    data: UpdateVoucherSequence,
) -> Result<String, String> {
    let sep = &data.separator;
    let padded_num = format!(
        "{:0width$}",
        data.next_number,
        width = data.padding as usize
    );

    // Build parts list — only include non-empty segments so no spurious separators appear
    let mut parts: Vec<String> = Vec::new();
    if !data.prefix.is_empty() {
        parts.push(data.prefix.clone());
    }
    if data.include_financial_year {
        parts.push(crate::voucher_seq::current_financial_year());
    }
    parts.push(padded_num);

    let base = parts.join(sep);

    // Append suffix (if any) with separator
    let result = match &data.suffix {
        Some(s) if !s.is_empty() => format!("{}{}{}", base, sep, s),
        _ => base,
    };

    Ok(result)
}

/// Returns the next voucher number preview for a given voucher type without
/// incrementing the sequence counter. Used by the new-mode header badge.
#[tauri::command]
pub async fn get_next_voucher_number_preview(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_type: String,
) -> Result<String, String> {
    let pool = registry.active_pool().await?;
    crate::voucher_seq::preview_voucher_number_for(&pool, &voucher_type).await
}

// ============= VOUCHER NUMBER REASSIGNMENT =============

/// Derive the Indian financial year string from a "YYYY-MM-DD" date string.
/// April–March cycle: e.g. "2026-01-15" → "25-26", "2026-06-01" → "26-27"
fn financial_year_from_date(date_str: &str) -> String {
    let year: i32 = date_str.get(..4).and_then(|s| s.parse().ok()).unwrap_or(2024);
    let month: u32 = date_str.get(5..7).and_then(|s| s.parse().ok()).unwrap_or(1);
    if month >= 4 {
        format!("{}-{}", year % 100, (year + 1) % 100)
    } else {
        format!("{}-{}", (year - 1) % 100, year % 100)
    }
}

/// Returns the (start, end) date strings "YYYY-MM-DD" for the current Indian financial year.
fn current_fy_range() -> (String, String) {
    use chrono::{Datelike, FixedOffset, Utc};
    let now = Utc::now().with_timezone(&FixedOffset::east_opt(5 * 3600 + 1800).unwrap());
    let year = now.year();
    let month = now.month();
    let fy_start_year = if month >= 4 { year } else { year - 1 };
    (
        format!("{}-04-01", fy_start_year),
        format!("{}-03-31", fy_start_year + 1),
    )
}

/// Reassign voucher numbers for a given voucher type within the **current Indian
/// financial year** (April 1 – March 31), ordering by invoice date ASC then id ASC.
///
/// Three-phase, collision-free strategy:
///   Phase 1 — Fetch ALL non-deleted vouchers (saving their current voucher_no),
///              then stamp every one with a temp unique placeholder to free the
///              UNIQUE index completely.
///   Phase 2 — Assign sequential numbers (1, 2, 3 …) to current-FY vouchers
///              sorted by voucher_date ASC, id ASC.
///   Phase 3 — Restore the original voucher_no to all non-FY vouchers.
///
/// After committing, `next_number` in `voucher_sequences` is set to
/// (total non-deleted count + 1) so future vouchers continue correctly.
///
/// Returns the count of current-FY vouchers that were renumbered.
#[tauri::command]
pub async fn reassign_voucher_numbers(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_type: String,
) -> Result<u64, String> {
    const ALLOWED: &[&str] = &[
        "sales_invoice",
        "sales_quotation",
        "delivery_note",
        "purchase_invoice",
        "sales_return",
        "purchase_return",
        "opening_stock",
    ];
    if !ALLOWED.contains(&voucher_type.as_str()) {
        return Err(format!(
            "Voucher type '{}' does not support number reassignment",
            voucher_type
        ));
    }

    let (fy_start, fy_end) = current_fy_range();

    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Fetch sequence config
    #[derive(sqlx::FromRow)]
    struct SeqConfig {
        prefix: String,
        suffix: String,
        separator: String,
        padding: i64,
        include_financial_year: bool,
    }
    let seq = sqlx::query_as::<_, SeqConfig>(
        "SELECT prefix,
                COALESCE(suffix, '') AS suffix,
                COALESCE(separator, '-') AS separator,
                padding,
                COALESCE(include_financial_year, 0) AS include_financial_year
         FROM voucher_sequences WHERE voucher_type = ?",
    )
    .bind(&voucher_type)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| format!("No sequence config for '{}': {}", voucher_type, e))?;

    // ── Load EVERY row in the vouchers table (including soft-deleted) ───────────
    // voucher_no is UNIQUE across the entire table — the index covers deleted rows
    // too. If we only clear live rows in Phase 1, a deleted voucher that still
    // holds e.g. "SI-0001" will block Phase 2 from assigning that same string.
    #[derive(sqlx::FromRow)]
    struct VoucherRow {
        id: String,
        voucher_no: String,
        voucher_date: String,
        voucher_type: String,
        is_deleted: bool,
    }
    let all_vouchers = sqlx::query_as::<_, VoucherRow>(
        "SELECT id, voucher_no, voucher_date, voucher_type,
                (deleted_at IS NOT NULL) AS is_deleted
         FROM vouchers",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // ── PHASE 1 ── Stamp EVERY voucher (all types) with a unique temp placeholder.
    // This empties the global UNIQUE index so Phases 2 & 3 cannot collide.
    for v in &all_vouchers {
        let temp = format!("__TEMP_{}__", v.id);
        sqlx::query("UPDATE vouchers SET voucher_no = ? WHERE id = ?")
            .bind(&temp)
            .bind(&v.id)
            .execute(&mut *tx)
            .await
            .map_err(|e| format!("Phase 1 failed for {}: {}", v.id, e))?;
    }

    // ── PHASE 2 ── Assign fresh sequential numbers to current-FY, non-deleted
    //              vouchers of the selected type, sorted by voucher_date ASC, id ASC.
    let mut fy_vouchers: Vec<&VoucherRow> = all_vouchers
        .iter()
        .filter(|v| {
            !v.is_deleted
                && v.voucher_type == voucher_type
                && v.voucher_date.as_str() >= fy_start.as_str()
                && v.voucher_date.as_str() <= fy_end.as_str()
        })
        .collect();
    // Ensure stable date-then-id ordering (the DB fetch has no ORDER BY now).
    fy_vouchers.sort_by(|a, b| a.voucher_date.cmp(&b.voucher_date).then(a.id.cmp(&b.id)));

    let fy_count = fy_vouchers.len() as u64;

    // Build the set of IDs being renumbered so Phase 3 can skip them.
    let renumbered_ids: std::collections::HashSet<&str> =
        fy_vouchers.iter().map(|v| v.id.as_str()).collect();

    for (idx, v) in fy_vouchers.iter().enumerate() {
        let counter = (idx + 1) as i64;
        let padded = format!("{:0>width$}", counter, width = seq.padding as usize);
        let sep = &seq.separator;

        let mut parts: Vec<String> = Vec::new();
        if !seq.prefix.is_empty() {
            parts.push(seq.prefix.clone());
        }
        if seq.include_financial_year {
            parts.push(financial_year_from_date(&v.voucher_date));
        }
        parts.push(padded);

        let base = parts.join(sep);
        let new_no = if seq.suffix.is_empty() {
            base
        } else {
            format!("{}{}{}", base, sep, seq.suffix)
        };

        sqlx::query("UPDATE vouchers SET voucher_no = ? WHERE id = ?")
            .bind(&new_no)
            .bind(&v.id)
            .execute(&mut *tx)
            .await
            .map_err(|e| format!("Phase 2 failed for {}: {}", v.id, e))?;
    }

    // ── PHASE 3 ── Restore original numbers ONLY for live, non-renumbered vouchers
    //              (different type OR same type but outside current FY).
    //
    //  Soft-deleted vouchers are intentionally left with their __TEMP_{id}__
    //  placeholder. They are gone from the business perspective; their old numbers
    //  are now free, which is exactly what eliminates gaps in the live sequence.
    for v in all_vouchers
        .iter()
        .filter(|v| !v.is_deleted && !renumbered_ids.contains(v.id.as_str()))
    {
        sqlx::query("UPDATE vouchers SET voucher_no = ? WHERE id = ?")
            .bind(&v.voucher_no)
            .bind(&v.id)
            .execute(&mut *tx)
            .await
            .map_err(|e| format!("Phase 3 failed for {}: {}", v.id, e))?;
    }

    // Update next_number = total live count (this type) + 1
    let total_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM vouchers WHERE voucher_type = ? AND deleted_at IS NULL",
    )
    .bind(&voucher_type)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    sqlx::query("UPDATE voucher_sequences SET next_number = ? WHERE voucher_type = ?")
        .bind(total_count + 1)
        .bind(&voucher_type)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(fy_count)
}

// ==================== DELETED VOUCHERS MANAGEMENT ====================

pub fn clean_deleted_voucher_no(raw: &str) -> String {
    if let Some(stripped) = raw.strip_prefix("__DELETED__") {
        if let Some(inner) = stripped.strip_suffix("__") {
            if let Some((orig_no, _)) = inner.split_once("__") {
                return orig_no.to_string();
            }
            return inner.to_string();
        }
        return stripped.to_string();
    }
    raw.to_string()
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DeletedVoucher {
    pub id: String,
    pub voucher_no: String,
    pub raw_voucher_no: String,
    pub voucher_type: String,
    pub voucher_date: String,
    pub party_name: Option<String>,
    pub total_amount: f64,
    pub grand_total: Option<f64>,
    pub deleted_at: Option<String>,
    pub deleted_by: Option<String>,
    pub item_count: i64,
}

#[derive(sqlx::FromRow)]
struct RawDeletedVoucher {
    id: String,
    raw_voucher_no: String,
    voucher_type: String,
    voucher_date: String,
    party_name: Option<String>,
    total_amount: f64,
    grand_total: Option<f64>,
    deleted_at: Option<String>,
    item_count: i64,
}

#[tauri::command]
pub async fn get_deleted_vouchers(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_type: Option<String>,
) -> Result<Vec<DeletedVoucher>, String> {
    let pool = registry.active_pool().await?;
    let mut query_str = String::from(
        "SELECT 
            v.id,
            v.voucher_no as raw_voucher_no,
            v.voucher_type,
            v.voucher_date,
            COALESCE(coa.account_name, c.name, s.name, 'N/A') as party_name,
            CAST(COALESCE(v.total_amount, 0) AS REAL) as total_amount,
            CAST(COALESCE(v.grand_total, v.total_amount, 0) AS REAL) as grand_total,
            v.deleted_at,
            (SELECT COUNT(*) FROM voucher_items vi WHERE vi.voucher_id = v.id) as item_count
         FROM vouchers v
         LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
         LEFT JOIN customers c ON v.party_id = c.id
         LEFT JOIN suppliers s ON v.party_id = s.id
         WHERE v.deleted_at IS NOT NULL "
    );

    if let Some(ref vt) = voucher_type {
        if !vt.is_empty() && vt != "all" {
            query_str.push_str(&format!("AND v.voucher_type = '{}' ", vt.replace('\'', "''")));
        }
    }

    query_str.push_str("ORDER BY v.deleted_at DESC, v.voucher_date DESC LIMIT 300");

    let rows: Vec<RawDeletedVoucher> = sqlx::query_as(&query_str)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

    let result = rows
        .into_iter()
        .map(|r| {
            let voucher_no = clean_deleted_voucher_no(&r.raw_voucher_no);
            DeletedVoucher {
                id: r.id,
                voucher_no,
                raw_voucher_no: r.raw_voucher_no,
                voucher_type: r.voucher_type,
                voucher_date: r.voucher_date,
                party_name: r.party_name,
                total_amount: r.total_amount,
                grand_total: r.grand_total,
                deleted_at: r.deleted_at,
                deleted_by: None,
                item_count: r.item_count,
            }
        })
        .collect();

    Ok(result)
}

#[tauri::command]
pub async fn hard_delete_voucher(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    let is_deleted: Option<bool> = sqlx::query_scalar(
        "SELECT deleted_at IS NOT NULL FROM vouchers WHERE id = ?"
    )
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    match is_deleted {
        Some(true) => {},
        Some(false) => return Err("Cannot permanently delete an active voucher. Move it to the Recycle Bin first.".to_string()),
        None => return Err("Voucher not found.".to_string()),
    }

    // Delete related payment allocations
    sqlx::query("DELETE FROM payment_allocations WHERE invoice_voucher_id = ? OR payment_voucher_id = ?")
        .bind(&id)
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Delete related journal entries
    sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Delete related stock movements
    sqlx::query("DELETE FROM stock_movements WHERE voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Delete related voucher items
    sqlx::query("DELETE FROM voucher_items WHERE voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Delete the voucher itself
    sqlx::query("DELETE FROM vouchers WHERE id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn hard_delete_all_deleted_vouchers(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_type: Option<String>,
) -> Result<usize, String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    let filter_type = voucher_type.filter(|vt| !vt.is_empty() && vt != "all");

    let ids: Vec<String> = if let Some(ref vt) = filter_type {
        sqlx::query_scalar("SELECT id FROM vouchers WHERE deleted_at IS NOT NULL AND voucher_type = ?")
            .bind(vt)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| e.to_string())?
    } else {
        sqlx::query_scalar("SELECT id FROM vouchers WHERE deleted_at IS NOT NULL")
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| e.to_string())?
    };

    let count = ids.len();
    if count == 0 {
        return Ok(0);
    }

    for id in &ids {
        let _ = sqlx::query("DELETE FROM payment_allocations WHERE invoice_voucher_id = ? OR payment_voucher_id = ?")
            .bind(id)
            .bind(id)
            .execute(&mut *tx)
            .await;
        let _ = sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await;
        let _ = sqlx::query("DELETE FROM stock_movements WHERE voucher_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await;
        let _ = sqlx::query("DELETE FROM voucher_items WHERE voucher_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await;
        let _ = sqlx::query("DELETE FROM vouchers WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await;
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(count)
}

#[tauri::command]
pub async fn restore_voucher(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    let voucher_opt: Option<(String, String)> = sqlx::query_as(
        "SELECT voucher_no, voucher_type FROM vouchers WHERE id = ? AND deleted_at IS NOT NULL"
    )
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let (raw_no, voucher_type) = voucher_opt.ok_or_else(|| "Deleted voucher not found".to_string())?;
    let target_no = clean_deleted_voucher_no(&raw_no);

    // Check if the original voucher number is already taken by another active voucher
    let existing_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM vouchers WHERE voucher_no = ? AND voucher_type = ? AND deleted_at IS NULL"
    )
    .bind(&target_no)
    .bind(&voucher_type)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    if existing_count > 0 {
        return Err(format!(
            "Cannot restore: Voucher number '{}' is already in use by an active {} voucher.",
            target_no,
            voucher_type.replace('_', " ")
        ));
    }

    // Auto-restore any referenced products that are in the Recycle Bin
    let _ = sqlx::query(
        "UPDATE products 
         SET deleted_at = NULL, is_active = 1, updated_at = CURRENT_TIMESTAMP 
         WHERE id IN (SELECT product_id FROM voucher_items WHERE voucher_id = ?) 
           AND deleted_at IS NOT NULL"
    )
    .bind(&id)
    .execute(&mut *tx)
    .await;

    // Reactivate the voucher
    sqlx::query(
        "UPDATE vouchers 
         SET voucher_no = ?, deleted_at = NULL, status = 'posted', updated_at = CURRENT_TIMESTAMP 
         WHERE id = ?"
    )
    .bind(&target_no)
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(())
}
