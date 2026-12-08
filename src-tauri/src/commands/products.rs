use serde::{Deserialize, Serialize};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::company_db::DbRegistry;
use std::sync::Arc;
use tauri::State;
use uuid::Uuid;

use aws_sdk_s3::config::{Credentials, Region};
use aws_sdk_s3::primitives::ByteStream;
use image::GenericImageView;

// ============= PRODUCT GROUPS =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct ProductGroup {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub is_active: i64,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct CreateProductGroup {
    pub name: String,
    pub description: Option<String>,
}

// ============= PRODUCT BRANDS =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct ProductBrand {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub is_active: i64,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct CreateProductBrand {
    pub name: String,
    pub description: Option<String>,
}

const PRODUCT_CODE_START: i64 = 1001;

fn compute_next_product_code(last_code: Option<i64>) -> String {
    let next_code = last_code.unwrap_or(0).max(PRODUCT_CODE_START - 1) + 1;
    next_code.to_string()
}

async fn generate_product_code_with<'e, E>(executor: E) -> Result<String, String>
where
    E: sqlx::Executor<'e, Database = Sqlite>,
{
    let last_code: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(CAST(code AS INTEGER)) FROM products WHERE code GLOB '[0-9]*'",
    )
    .fetch_optional(executor)
    .await
    .map_err(|e| e.to_string())?
    .flatten();

    Ok(compute_next_product_code(last_code))
}

pub(crate) async fn generate_product_code(pool: &SqlitePool) -> Result<String, String> {
    generate_product_code_with(pool).await
}

/// Like generate_product_code but runs inside a transaction so it sees
/// uncommitted inserts made earlier in the same tx (prevents duplicate codes
/// when multiple master-product lines are in one purchase invoice).
pub(crate) async fn generate_product_code_in_tx(
    tx: &mut Transaction<'_, Sqlite>,
) -> Result<String, String> {
    generate_product_code_with(&mut **tx).await
}

/// Create a child product (batch) inside an existing transaction.
/// Inherits name/group/unit/GST from the master and uses the supplied rates.
/// Returns the new child product's ID.
pub(crate) async fn create_child_product_in_tx(
    tx: &mut Transaction<'_, Sqlite>,
    master_product_id: &str,
    purchase_rate: f64,
    sales_rate: f64,
    mrp: f64,
) -> Result<String, String> {
    // Fetch master fields needed for the child
    let master: Option<(
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<String>,
        Option<f64>,
        Option<f64>,
    )> = sqlx::query_as(
        "SELECT name, group_id, brand_id, color_id, supplier_id, unit_id, hsn_sac_code, gst_slab_id, part_number, serial_number, imei, warranty_months, battery_health, purchase_deduction, sales_deduction FROM products WHERE id = ?",
    )
    .bind(master_product_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| e.to_string())?;

    let (name, group_id, brand_id, color_id, supplier_id, unit_id, hsn_sac_code, gst_slab_id, part_number, serial_number, imei, warranty_months, battery_health, purchase_deduction, sales_deduction) =
        master.ok_or_else(|| format!("Master product '{}' not found", master_product_id))?;

    // Generate next sequential code within the same transaction
    let code = generate_product_code_in_tx(tx).await?;
    let child_id = Uuid::now_v7().to_string();

    sqlx::query(
        "INSERT INTO products \
         (id, code, name, group_id, brand_id, color_id, supplier_id, unit_id, purchase_rate, sales_rate, mrp, \
          barcode, part_number, serial_number, imei, warranty_months, battery_health, hsn_sac_code, gst_slab_id, is_master, parent_product_id, is_active, purchase_deduction, sales_deduction) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, ?, ?, ?, ?, ?, 0, ?, 1, ?, ?)",
    )
    .bind(&child_id)
    .bind(&code)
    .bind(&name)
    .bind(&group_id)
    .bind(&brand_id)
    .bind(&color_id)
    .bind(&supplier_id)
    .bind(&unit_id)
    .bind(purchase_rate)
    .bind(sales_rate)
    .bind(mrp)
    .bind(&part_number)
    .bind(&serial_number)
    .bind(&imei)
    .bind(warranty_months)
    .bind(&battery_health)
    .bind(&hsn_sac_code)
    .bind(&gst_slab_id)
    .bind(master_product_id)
    .bind(purchase_deduction.unwrap_or(0.0))
    .bind(sales_deduction.unwrap_or(0.0))
    .execute(&mut **tx)
    .await
    .map_err(|e| format!("Failed to insert child product: {}", e))?;

    // Insert base unit conversion row for the child
    let puc_id = Uuid::now_v7().to_string();
    sqlx::query(
        "INSERT INTO product_unit_conversions \
         (id, product_id, unit_id, factor_to_base, purchase_rate, sales_rate, \
          is_default_sale, is_default_purchase, is_default_report) \
         VALUES (?, ?, ?, 1.0, ?, ?, 1, 1, 1)",
    )
    .bind(&puc_id)
    .bind(&child_id)
    .bind(&unit_id)
    .bind(purchase_rate)
    .bind(sales_rate)
    .execute(&mut **tx)
    .await
    .map_err(|e| format!("Failed to insert child product unit conversion: {}", e))?;

    Ok(child_id)
}

#[tauri::command]
pub async fn get_next_product_code(registry: State<'_, Arc<DbRegistry>>) -> Result<String, String> {
    let pool = registry.active_pool().await?;
    generate_product_code(&pool).await
}

#[tauri::command]
pub async fn get_product_groups(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<ProductGroup>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, ProductGroup>(
        "SELECT id, name, description, is_active, created_at FROM product_groups WHERE deleted_at IS NULL ORDER BY name ASC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_product_group(
    registry: State<'_, Arc<DbRegistry>>,
    group: CreateProductGroup,
) -> Result<ProductGroup, String> {
    let pool = registry.active_pool().await?;
    let id = Uuid::now_v7().to_string();
    sqlx::query("INSERT INTO product_groups (id, name, description) VALUES (?, ?, ?)")
        .bind(&id)
        .bind(&group.name)
        .bind(&group.description)
        .execute(&pool)
        .await
        .map_err(|e| e.to_string())?;

    sqlx::query_as::<_, ProductGroup>(
        "SELECT id, name, description, is_active, created_at FROM product_groups WHERE id = ?",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_product_group(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    group: CreateProductGroup,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    sqlx::query("UPDATE product_groups SET name = ?, description = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
        .bind(&group.name)
        .bind(&group.description)
        .bind(id)
        .execute(&pool)
        .await
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn delete_product_group(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    // Check if any product is using this group
    let count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM products WHERE group_id = ? AND deleted_at IS NULL")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .map_err(|e| e.to_string())?;

    if count.0 > 0 {
        return Err("Cannot delete group as it is assigned to one or more products.".to_string());
    }

    sqlx::query(
        "UPDATE product_groups SET deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP, is_active = 0 WHERE id = ?",
    )
    .bind(id)
    .execute(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn get_product_brands(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<ProductBrand>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, ProductBrand>(
        "SELECT id, name, description, is_active, created_at FROM product_brands WHERE deleted_at IS NULL ORDER BY name ASC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_product_brand(
    registry: State<'_, Arc<DbRegistry>>,
    brand: CreateProductBrand,
) -> Result<ProductBrand, String> {
    let pool = registry.active_pool().await?;
    let id = Uuid::now_v7().to_string();
    sqlx::query("INSERT INTO product_brands (id, name, description) VALUES (?, ?, ?)")
        .bind(&id)
        .bind(&brand.name)
        .bind(&brand.description)
        .execute(&pool)
        .await
        .map_err(|e| e.to_string())?;

    sqlx::query_as::<_, ProductBrand>(
        "SELECT id, name, description, is_active, created_at FROM product_brands WHERE id = ?",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_product_brand(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    brand: CreateProductBrand,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    sqlx::query("UPDATE product_brands SET name = ?, description = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
        .bind(&brand.name)
        .bind(&brand.description)
        .bind(id)
        .execute(&pool)
        .await
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn delete_product_brand(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    // Check if any product is using this brand
    let count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM products WHERE brand_id = ? AND deleted_at IS NULL")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .map_err(|e| e.to_string())?;

    if count.0 > 0 {
        return Err("Cannot delete brand as it is assigned to one or more products.".to_string());
    }

    sqlx::query(
        "UPDATE product_brands SET deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP, is_active = 0 WHERE id = ?",
    )
    .bind(id)
    .execute(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(())
}

// ============= PRODUCT COLORS =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct ProductColor {
    pub id: String,
    pub name: String,
    pub hex_code: Option<String>,
    pub description: Option<String>,
    pub is_active: i64,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct CreateProductColor {
    pub name: String,
    pub hex_code: Option<String>,
    pub description: Option<String>,
}

#[tauri::command]
pub async fn get_product_colors(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<ProductColor>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, ProductColor>(
        "SELECT id, name, hex_code, description, is_active, created_at FROM product_colors WHERE deleted_at IS NULL ORDER BY name ASC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_product_color(
    registry: State<'_, Arc<DbRegistry>>,
    color: CreateProductColor,
) -> Result<ProductColor, String> {
    let pool = registry.active_pool().await?;
    let id = Uuid::now_v7().to_string();
    sqlx::query("INSERT INTO product_colors (id, name, hex_code, description) VALUES (?, ?, ?, ?)")
        .bind(&id)
        .bind(&color.name)
        .bind(&color.hex_code)
        .bind(&color.description)
        .execute(&pool)
        .await
        .map_err(|e| e.to_string())?;

    sqlx::query_as::<_, ProductColor>(
        "SELECT id, name, hex_code, description, is_active, created_at FROM product_colors WHERE id = ?",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_product_color(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    color: CreateProductColor,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    sqlx::query("UPDATE product_colors SET name = ?, hex_code = ?, description = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
        .bind(&color.name)
        .bind(&color.hex_code)
        .bind(&color.description)
        .bind(id)
        .execute(&pool)
        .await
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn delete_product_color(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    // Check if any product is using this color
    let count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM products WHERE color_id = ? AND deleted_at IS NULL")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .map_err(|e| e.to_string())?;

    if count.0 > 0 {
        return Err("Cannot delete color as it is assigned to one or more products.".to_string());
    }

    sqlx::query(
        "UPDATE product_colors SET deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP, is_active = 0 WHERE id = ?",
    )
    .bind(id)
    .execute(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(())
}

// ============= UNITS =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct Unit {
    pub id: String,
    pub name: String,
    pub symbol: String,
    pub is_default: i64,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct CreateUnit {
    pub name: String,
    pub symbol: String,
    #[serde(default)]
    pub is_default: bool,
}

#[tauri::command]
pub async fn get_units(registry: State<'_, Arc<DbRegistry>>) -> Result<Vec<Unit>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, Unit>("SELECT * FROM units ORDER BY is_default DESC, name ASC")
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_unit(
    registry: State<'_, Arc<DbRegistry>>,
    unit: CreateUnit,
) -> Result<Unit, String> {
    let pool = registry.active_pool().await?;
    let id = Uuid::now_v7().to_string();
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let has_units = has_any_units(&mut tx).await?;
    let should_be_default = unit.is_default || !has_units;

    if should_be_default {
        clear_default_unit(&mut tx).await?;
    }

    sqlx::query("INSERT INTO units (id, name, symbol, is_default) VALUES (?, ?, ?, ?)")
        .bind(&id)
        .bind(&unit.name)
        .bind(&unit.symbol)
        .bind(if should_be_default { 1 } else { 0 })
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;

    sqlx::query_as::<_, Unit>("SELECT * FROM units WHERE id = ?")
        .bind(id)
        .fetch_one(&pool)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_unit(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    unit: CreateUnit,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    if unit.is_default {
        clear_default_unit(&mut tx).await?;
    }

    sqlx::query(
        "UPDATE units SET name = ?, symbol = ?, is_default = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
    )
    .bind(&unit.name)
    .bind(&unit.symbol)
    .bind(if unit.is_default { 1 } else { 0 })
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    ensure_default_unit(&mut tx).await?;
    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn delete_unit(registry: State<'_, Arc<DbRegistry>>, id: String) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    sqlx::query("DELETE FROM units WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    ensure_default_unit(&mut tx).await?;
    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

async fn has_any_units(tx: &mut Transaction<'_, Sqlite>) -> Result<bool, String> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM units")
        .fetch_one(&mut **tx)
        .await
        .map_err(|e| e.to_string())?;

    Ok(count > 0)
}

async fn clear_default_unit(tx: &mut Transaction<'_, Sqlite>) -> Result<(), String> {
    sqlx::query("UPDATE units SET is_default = 0, updated_at = CURRENT_TIMESTAMP")
        .execute(&mut **tx)
        .await
        .map_err(|e| e.to_string())?;

    Ok(())
}

async fn ensure_default_unit(tx: &mut Transaction<'_, Sqlite>) -> Result<(), String> {
    let default_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM units WHERE is_default = 1")
        .fetch_one(&mut **tx)
        .await
        .map_err(|e| e.to_string())?;

    if default_count == 0 {
        sqlx::query(
            "UPDATE units
             SET is_default = 1, updated_at = CURRENT_TIMESTAMP
             WHERE id = (SELECT id FROM units ORDER BY name ASC LIMIT 1)",
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    Ok(())
}

// ============= PRODUCTS =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct Product {
    pub id: String,
    pub code: String,
    pub name: String,
    pub group_id: Option<String>,
    pub brand_id: Option<String>,
    pub color_id: Option<String>,
    pub color_name: Option<String>,
    pub supplier_id: Option<String>,
    pub supplier_name: Option<String>,
    pub unit_id: String,
    pub purchase_rate: f64,
    pub sales_rate: f64,
    pub mrp: f64,
    pub cost: Option<f64>,
    pub barcode: Option<String>,
    pub part_number: Option<String>,
    pub serial_number: Option<String>,
    pub imei: Option<String>,
    pub warranty_months: Option<i64>,
    pub battery_health: Option<String>,
    pub is_active: i64,
    pub created_at: String,
    pub has_transactions: bool,
    pub hsn_sac_code: Option<String>,
    pub gst_slab_id: Option<String>,
    pub is_master: i64,
    pub parent_product_id: Option<String>,
    /// When 1, this product defaults to Margin Scheme mode on sales invoices.
    pub is_margin_scheme_default: i64,
    // Vehicle fields
    pub vehicle_manufacturer: Option<String>,
    pub vehicle_model: Option<String>,
    pub vehicle_year: Option<i64>,
    pub vehicle_odometer: Option<f64>,
    pub vehicle_fuel_type: Option<String>,
    pub vehicle_transmission: Option<String>,
    pub vehicle_owner: Option<String>,
    pub vehicle_color: Option<String>,
    pub purchase_deduction: Option<f64>,
    pub sales_deduction: Option<f64>,
}

#[derive(Serialize, Deserialize, sqlx::FromRow, Clone)]
pub struct ProductUnitConversion {
    pub id: String,
    pub product_id: String,
    pub unit_id: String,
    pub factor_to_base: f64,
    pub purchase_rate: f64,
    pub sales_rate: f64,
    pub is_default_sale: i64,
    pub is_default_purchase: i64,
    pub is_default_report: i64,
    pub unit_name: String,
    pub unit_symbol: String,
}

#[derive(Deserialize, Clone)]
pub struct ProductUnitConversionInput {
    pub unit_id: String,
    pub factor_to_base: f64,
    #[serde(default)]
    pub purchase_rate: f64,
    #[serde(default)]
    pub sales_rate: f64,
    #[serde(default)]
    pub is_default_sale: bool,
    #[serde(default)]
    pub is_default_purchase: bool,
    #[serde(default)]
    pub is_default_report: bool,
}

#[derive(Deserialize)]
pub struct CreateProduct {
    pub code: String,
    pub name: String,
    pub group_id: Option<String>,
    pub brand_id: Option<String>,
    pub color_id: Option<String>,
    pub supplier_id: Option<String>,
    pub unit_id: String,
    pub purchase_rate: f64,
    pub sales_rate: f64,
    pub mrp: f64,
    pub cost: Option<f64>,
    pub barcode: Option<String>,
    pub part_number: Option<String>,
    pub serial_number: Option<String>,
    pub imei: Option<String>,
    pub warranty_months: Option<i64>,
    pub battery_health: Option<String>,
    #[serde(default)]
    pub conversions: Vec<ProductUnitConversionInput>,
    pub hsn_sac_code: Option<String>,
    pub gst_slab_id: Option<String>,
    /// When true, this product is a master/template. Its code must be set manually
    /// (e.g. "SHIRT-M"). Auto-generation is blocked. Child batches are created
    /// automatically during purchase entry.
    #[serde(default)]
    pub is_master: bool,
    /// When true, this product defaults to Margin Scheme mode on sales invoices.
    #[serde(default)]
    pub is_margin_scheme_default: bool,
    #[serde(default)]
    pub purchase_deduction: Option<f64>,
    #[serde(default)]
    pub sales_deduction: Option<f64>,
    // Vehicle fields
    pub vehicle_manufacturer: Option<String>,
    pub vehicle_model: Option<String>,
    pub vehicle_year: Option<i64>,
    pub vehicle_odometer: Option<f64>,
    pub vehicle_fuel_type: Option<String>,
    pub vehicle_transmission: Option<String>,
    pub vehicle_owner: Option<String>,
    pub vehicle_color: Option<String>,
}

fn normalize_product_unit_conversions(
    base_unit_id: &str,
    base_purchase_rate: f64,
    base_sales_rate: f64,
    conversions: &[ProductUnitConversionInput],
) -> Vec<ProductUnitConversionInput> {
    let mut normalized = Vec::<ProductUnitConversionInput>::new();

    for conversion in conversions {
        if conversion.unit_id.trim().is_empty() {
            continue;
        }

        if let Some(existing) = normalized
            .iter_mut()
            .find(|item| item.unit_id == conversion.unit_id)
        {
            *existing = conversion.clone();
        } else {
            normalized.push(conversion.clone());
        }
    }

    if let Some(base_row) = normalized
        .iter_mut()
        .find(|item| item.unit_id == base_unit_id)
    {
        base_row.factor_to_base = 1.0;
        base_row.purchase_rate = base_purchase_rate;
        base_row.sales_rate = base_sales_rate;
    } else {
        normalized.push(ProductUnitConversionInput {
            unit_id: base_unit_id.to_string(),
            factor_to_base: 1.0,
            purchase_rate: base_purchase_rate,
            sales_rate: base_sales_rate,
            is_default_sale: normalized.is_empty(),
            is_default_purchase: normalized.is_empty(),
            is_default_report: normalized.is_empty(),
        });
    }

    if normalized.len() == 1 {
        normalized[0].is_default_sale = true;
        normalized[0].is_default_purchase = true;
        normalized[0].is_default_report = true;
    }

    if !normalized.iter().any(|item| item.is_default_sale) {
        if let Some(base_row) = normalized
            .iter_mut()
            .find(|item| item.unit_id == base_unit_id)
        {
            base_row.is_default_sale = true;
        }
    }
    if !normalized.iter().any(|item| item.is_default_purchase) {
        if let Some(base_row) = normalized
            .iter_mut()
            .find(|item| item.unit_id == base_unit_id)
        {
            base_row.is_default_purchase = true;
        }
    }
    if !normalized.iter().any(|item| item.is_default_report) {
        if let Some(base_row) = normalized
            .iter_mut()
            .find(|item| item.unit_id == base_unit_id)
        {
            base_row.is_default_report = true;
        }
    }

    let mut sale_taken = false;
    let mut purchase_taken = false;
    let mut report_taken = false;
    for conversion in &mut normalized {
        if conversion.is_default_sale {
            if sale_taken {
                conversion.is_default_sale = false;
            } else {
                sale_taken = true;
            }
        }
        if conversion.is_default_purchase {
            if purchase_taken {
                conversion.is_default_purchase = false;
            } else {
                purchase_taken = true;
            }
        }
        if conversion.is_default_report {
            if report_taken {
                conversion.is_default_report = false;
            } else {
                report_taken = true;
            }
        }
    }

    normalized
}

async fn replace_product_unit_conversions(
    tx: &mut Transaction<'_, Sqlite>,
    product_id: &str,
    base_unit_id: &str,
    base_purchase_rate: f64,
    base_sales_rate: f64,
    conversions: &[ProductUnitConversionInput],
) -> Result<(), String> {
    let normalized = normalize_product_unit_conversions(
        base_unit_id,
        base_purchase_rate,
        base_sales_rate,
        conversions,
    );

    let existing_ids: std::collections::HashMap<String, String> = sqlx::query_as::<_, (String, String)>(
        "SELECT unit_id, id FROM product_unit_conversions WHERE product_id = ?",
    )
    .bind(product_id)
    .fetch_all(&mut **tx)
    .await
    .unwrap_or_default()
    .into_iter()
    .collect();

    sqlx::query("DELETE FROM product_unit_conversions WHERE product_id = ?")
        .bind(product_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| e.to_string())?;

    for conversion in normalized {
        let conv_id = existing_ids
            .get(&conversion.unit_id)
            .cloned()
            .unwrap_or_else(|| Uuid::now_v7().to_string());

        sqlx::query(
            "INSERT INTO product_unit_conversions (
                id, product_id, unit_id, factor_to_base, purchase_rate, sales_rate, is_default_sale, is_default_purchase, is_default_report, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)",
        )
        .bind(conv_id)
        .bind(product_id)
        .bind(&conversion.unit_id)
        .bind(conversion.factor_to_base)
        .bind(conversion.purchase_rate)
        .bind(conversion.sales_rate)
        .bind(if conversion.is_default_sale { 1 } else { 0 })
        .bind(if conversion.is_default_purchase { 1 } else { 0 })
        .bind(if conversion.is_default_report { 1 } else { 0 })
        .execute(&mut **tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    Ok(())
}

#[tauri::command]
pub async fn get_all_product_unit_conversions(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<ProductUnitConversion>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, ProductUnitConversion>(
        "SELECT
            puc.id,
            puc.product_id,
            puc.unit_id,
            puc.factor_to_base,
            puc.purchase_rate,
            puc.sales_rate,
            puc.is_default_sale,
            puc.is_default_purchase,
            puc.is_default_report,
            u.name as unit_name,
            u.symbol as unit_symbol
         FROM product_unit_conversions puc
         JOIN units u ON puc.unit_id = u.id
         ORDER BY puc.product_id, puc.factor_to_base ASC, u.name ASC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_product_unit_conversions(
    registry: State<'_, Arc<DbRegistry>>,
    product_id: String,
) -> Result<Vec<ProductUnitConversion>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, ProductUnitConversion>(
        "SELECT
            puc.id,
            puc.product_id,
            puc.unit_id,
            puc.factor_to_base,
            puc.purchase_rate,
            puc.sales_rate,
            puc.is_default_sale,
            puc.is_default_purchase,
            puc.is_default_report,
            u.name as unit_name,
            u.symbol as unit_symbol
         FROM product_unit_conversions puc
         JOIN units u ON puc.unit_id = u.id
         WHERE puc.product_id = ?
         ORDER BY puc.factor_to_base ASC, u.name ASC",
    )
    .bind(product_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_products(registry: State<'_, Arc<DbRegistry>>) -> Result<Vec<Product>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, Product>(
        "SELECT products.id, products.code, products.name, products.group_id, products.brand_id, products.color_id,
                pc.name as color_name, products.supplier_id,
                coa.account_name as supplier_name,
                products.unit_id, products.purchase_rate, products.sales_rate, products.mrp, products.cost, products.barcode, products.part_number, products.serial_number, products.imei, products.warranty_months, products.battery_health, products.is_active, products.created_at,
                EXISTS(SELECT 1 FROM voucher_items vi JOIN vouchers v ON vi.voucher_id = v.id WHERE vi.product_id = products.id AND v.deleted_at IS NULL) as has_transactions,
                products.hsn_sac_code, products.gst_slab_id,
                COALESCE(products.is_master, 0) as is_master,
                products.parent_product_id,
                COALESCE(products.is_margin_scheme_default, 0) as is_margin_scheme_default,
                products.vehicle_manufacturer, products.vehicle_model, products.vehicle_year, products.vehicle_odometer, products.vehicle_fuel_type, products.vehicle_transmission, products.vehicle_owner, products.vehicle_color,
                COALESCE(products.purchase_deduction, 0) as purchase_deduction,
                COALESCE(products.sales_deduction, 0) as sales_deduction
         FROM products
         LEFT JOIN chart_of_accounts coa ON products.supplier_id = coa.id
         LEFT JOIN product_colors pc ON products.color_id = pc.id
         WHERE products.deleted_at IS NULL 
         ORDER BY products.created_at DESC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_product(
    registry: State<'_, Arc<DbRegistry>>,
    mut product: CreateProduct,
) -> Result<Product, String> {
    let pool = registry.active_pool().await?;

    if product.cost.is_none() || product.cost == Some(0.0) {
        product.cost = Some(product.purchase_rate);
    }

    // Check for duplicate names if setting is enabled
    let prevent_duplicates: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM app_settings WHERE setting_key = 'prevent_duplicate_product_names' AND (setting_value = 'true' OR setting_value = '\"true\"'))"
    )
    .fetch_one(&pool)
    .await
    .unwrap_or(0);

    if prevent_duplicates == 1 {
        let name_exists: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM products WHERE LOWER(name) = LOWER(?) AND deleted_at IS NULL)"
        )
        .bind(&product.name)
        .fetch_one(&pool)
        .await
        .unwrap_or(0);

        if name_exists == 1 {
            return Err(format!("A product with the name '{}' already exists.", product.name));
        }
    }

    let id = Uuid::now_v7().to_string();
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Master products MUST have a manually typed code — no auto-generation
    let code = if product.is_master {
        if product.code.trim().is_empty() {
            return Err("Code is required for master products. Enter a unique alphanumeric code (e.g. SHIRT-M).".to_string());
        }
        product.code.clone()
    } else if product.code.is_empty() {
        generate_product_code(&pool).await?
    } else {
        product.code.clone()
    };

    sqlx::query(
        "INSERT INTO products (id, code, name, group_id, brand_id, color_id, supplier_id, unit_id, purchase_rate, sales_rate, mrp, cost, barcode, part_number, serial_number, imei, warranty_months, battery_health, hsn_sac_code, gst_slab_id, is_master, is_margin_scheme_default,
                              purchase_deduction, sales_deduction,
                              vehicle_manufacturer, vehicle_model, vehicle_year, vehicle_odometer, vehicle_fuel_type, vehicle_transmission, vehicle_owner, vehicle_color) 
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&code)
    .bind(&product.name)
    .bind(product.group_id.clone())
    .bind(product.brand_id.clone())
    .bind(product.color_id.clone())
    .bind(product.supplier_id.clone())
    .bind(&product.unit_id)
    .bind(product.purchase_rate)
    .bind(product.sales_rate)
    .bind(product.mrp)
    .bind(product.cost)
    .bind(&product.barcode)
    .bind(&product.part_number)
    .bind(&product.serial_number)
    .bind(&product.imei)
    .bind(product.warranty_months)
    .bind(&product.battery_health)
    .bind(&product.hsn_sac_code)
    .bind(&product.gst_slab_id)
    .bind(if product.is_master { 1i64 } else { 0i64 })
    .bind(if product.is_margin_scheme_default { 1i64 } else { 0i64 })
    .bind(product.purchase_deduction.unwrap_or(0.0))
    .bind(product.sales_deduction.unwrap_or(0.0))
    .bind(&product.vehicle_manufacturer)
    .bind(&product.vehicle_model)
    .bind(product.vehicle_year)
    .bind(product.vehicle_odometer)
    .bind(&product.vehicle_fuel_type)
    .bind(&product.vehicle_transmission)
    .bind(&product.vehicle_owner)
    .bind(&product.vehicle_color)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    replace_product_unit_conversions(
        &mut tx,
        &id,
        &product.unit_id,
        product.purchase_rate,
        product.sales_rate,
        &product.conversions,
    )
    .await?;

    tx.commit().await.map_err(|e| e.to_string())?;

    sqlx::query_as::<_, Product>(
        "SELECT products.id, products.code, products.name, products.group_id, products.brand_id, products.color_id,
                pc.name as color_name, products.supplier_id,
                coa.account_name as supplier_name,
                products.unit_id, products.purchase_rate, products.sales_rate, products.mrp, products.cost, products.barcode, products.part_number, products.serial_number, products.imei, products.warranty_months, products.battery_health, products.is_active, products.created_at,
                EXISTS(SELECT 1 FROM voucher_items vi JOIN vouchers v ON vi.voucher_id = v.id WHERE vi.product_id = products.id AND v.deleted_at IS NULL) as has_transactions,
                products.hsn_sac_code, products.gst_slab_id,
                COALESCE(products.is_master, 0) as is_master,
                products.parent_product_id,
                COALESCE(products.is_margin_scheme_default, 0) as is_margin_scheme_default,
                products.vehicle_manufacturer, products.vehicle_model, products.vehicle_year, products.vehicle_odometer, products.vehicle_fuel_type, products.vehicle_transmission, products.vehicle_owner, products.vehicle_color,
                COALESCE(products.purchase_deduction, 0) as purchase_deduction,
                COALESCE(products.sales_deduction, 0) as sales_deduction
         FROM products
         LEFT JOIN chart_of_accounts coa ON products.supplier_id = coa.id
         LEFT JOIN product_colors pc ON products.color_id = pc.id
         WHERE products.id = ?",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn batch_create_products(
    registry: State<'_, Arc<DbRegistry>>,
    products: Vec<CreateProduct>,
) -> Result<usize, String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    let count = products.len();

    for product in products {
        let id = Uuid::now_v7().to_string();

        let code = if product.is_master {
            if product.code.trim().is_empty() {
                return Err("Code is required for master products.".to_string());
            }
            product.code.clone()
        } else if product.code.is_empty() {
            generate_product_code_in_tx(&mut tx).await?
        } else {
            product.code.clone()
        };

        sqlx::query(
            "INSERT INTO products (id, code, name, group_id, brand_id, color_id, supplier_id, unit_id, purchase_rate, sales_rate, mrp, barcode, part_number, serial_number, imei, warranty_months, battery_health, hsn_sac_code, gst_slab_id, is_master, purchase_deduction, sales_deduction) 
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&code)
        .bind(&product.name)
        .bind(product.group_id.clone())
        .bind(product.brand_id.clone())
        .bind(product.color_id.clone())
        .bind(product.supplier_id.clone())
        .bind(&product.unit_id)
        .bind(product.purchase_rate)
        .bind(product.sales_rate)
        .bind(product.mrp)
        .bind(&product.barcode)
        .bind(&product.part_number)
        .bind(&product.serial_number)
        .bind(&product.imei)
        .bind(product.warranty_months)
        .bind(&product.battery_health)
        .bind(&product.hsn_sac_code)
        .bind(&product.gst_slab_id)
        .bind(if product.is_master { 1i64 } else { 0i64 })
        .bind(product.purchase_deduction.unwrap_or(0.0))
        .bind(product.sales_deduction.unwrap_or(0.0))
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        replace_product_unit_conversions(
            &mut tx,
            &id,
            &product.unit_id,
            product.purchase_rate,
            product.sales_rate,
            &product.conversions,
        )
        .await?;
    }

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(count)
}

#[tauri::command]
pub async fn update_product(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    product: CreateProduct,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let existing_unit_id: Option<String> =
        sqlx::query_scalar("SELECT unit_id FROM products WHERE id = ?")
            .bind(&id)
            .fetch_optional(&pool)
            .await
            .map_err(|e| e.to_string())?;

    if let Some(current_unit_id) = existing_unit_id {
        if current_unit_id != product.unit_id {
            let ref_count: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM voucher_items WHERE product_id = ?")
                    .bind(&id)
                    .fetch_one(&pool)
                    .await
                    .map_err(|e| e.to_string())?;

            if ref_count > 0 {
                return Err(
                    "Cannot change the product unit after transactions exist for this product."
                        .to_string(),
                );
            }
        }
    }

    // Check for duplicate names if setting is enabled
    let prevent_duplicates: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM app_settings WHERE setting_key = 'prevent_duplicate_product_names' AND (setting_value = 'true' OR setting_value = '\"true\"'))"
    )
    .fetch_one(&pool)
    .await
    .unwrap_or(0);

    if prevent_duplicates == 1 {
        let name_exists: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM products WHERE LOWER(name) = LOWER(?) AND id <> ? AND deleted_at IS NULL)"
        )
        .bind(&product.name)
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap_or(0);

        if name_exists == 1 {
            return Err(format!("A product with the name '{}' already exists.", product.name));
        }
    }

    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    sqlx::query(
        "UPDATE products 
         SET code = ?, name = ?, group_id = ?, brand_id = ?, color_id = ?, supplier_id = ?, unit_id = ?, purchase_rate = ?, sales_rate = ?, mrp = ?, cost = ?,
             barcode = ?, part_number = ?, serial_number = ?, imei = ?, warranty_months = ?, battery_health = ?, hsn_sac_code = ?, gst_slab_id = ?, is_master = ?, is_margin_scheme_default = ?,
             purchase_deduction = ?, sales_deduction = ?,
             vehicle_manufacturer = ?, vehicle_model = ?, vehicle_year = ?, vehicle_odometer = ?, vehicle_fuel_type = ?, vehicle_transmission = ?, vehicle_owner = ?, vehicle_color = ?,
             updated_at = CURRENT_TIMESTAMP 
         WHERE id = ?",
    )
    .bind(&product.code)
    .bind(&product.name)
    .bind(product.group_id)
    .bind(product.brand_id)
    .bind(product.color_id)
    .bind(product.supplier_id)
    .bind(&product.unit_id)
    .bind(product.purchase_rate)
    .bind(product.sales_rate)
    .bind(product.mrp)
    .bind(product.cost)
    .bind(&product.barcode)
    .bind(&product.part_number)
    .bind(&product.serial_number)
    .bind(&product.imei)
    .bind(product.warranty_months)
    .bind(&product.battery_health)
    .bind(&product.hsn_sac_code)
    .bind(&product.gst_slab_id)
    .bind(if product.is_master { 1i64 } else { 0i64 })
    .bind(if product.is_margin_scheme_default { 1i64 } else { 0i64 })
    .bind(product.purchase_deduction.unwrap_or(0.0))
    .bind(product.sales_deduction.unwrap_or(0.0))
    .bind(&product.vehicle_manufacturer)
    .bind(&product.vehicle_model)
    .bind(product.vehicle_year)
    .bind(product.vehicle_odometer)
    .bind(&product.vehicle_fuel_type)
    .bind(&product.vehicle_transmission)
    .bind(&product.vehicle_owner)
    .bind(&product.vehicle_color)
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    replace_product_unit_conversions(
        &mut tx,
        &id,
        &product.unit_id,
        product.purchase_rate,
        product.sales_rate,
        &product.conversions,
    )
    .await?;

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

#[derive(Deserialize)]
pub struct UpdateProductSupplier {
    pub id: String,
    pub supplier_id: String,
}

#[tauri::command]
pub async fn update_multiple_product_suppliers(
    registry: State<'_, Arc<DbRegistry>>,
    suppliers: Vec<UpdateProductSupplier>,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    for item in suppliers {
        if !item.id.trim().is_empty() && !item.supplier_id.trim().is_empty() {
            sqlx::query(
                "UPDATE products 
                 SET supplier_id = ?, updated_at = CURRENT_TIMESTAMP 
                 WHERE id = ? OR parent_product_id = ?",
            )
            .bind(&item.supplier_id)
            .bind(&item.id)
            .bind(&item.id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
    }

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

#[derive(Deserialize)]
pub struct UpdateProductRates {
    pub id: String,
    pub purchase_rate: f64,
    pub sales_rate: f64,
    pub mrp: f64,
    pub cost: f64,
}

#[tauri::command]
pub async fn update_multiple_product_rates(
    registry: State<'_, Arc<DbRegistry>>,
    rates: Vec<UpdateProductRates>,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    for rate in rates {
        sqlx::query(
            "UPDATE products 
             SET purchase_rate = ?, sales_rate = ?, mrp = ?, cost = ?, updated_at = CURRENT_TIMESTAMP 
             WHERE id = ?",
        )
        .bind(rate.purchase_rate)
        .bind(rate.sales_rate)
        .bind(rate.mrp)
        .bind(rate.cost)
        .bind(&rate.id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        // Update the base unit conversion too since that's where the rate gets picked up sometimes
        sqlx::query(
            "UPDATE product_unit_conversions
             SET purchase_rate = ?, sales_rate = ?
             WHERE product_id = ? AND factor_to_base = 1.0",
        )
        .bind(rate.purchase_rate)
        .bind(rate.sales_rate)
        .bind(&rate.id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn delete_product(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    deleted_by: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;

    // Check for child products if this is a master product
    let child_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM products WHERE parent_product_id = ? AND deleted_at IS NULL",
    )
    .bind(&id)
    .fetch_one(&pool)
    .await
    .unwrap_or(0);

    if child_count > 0 {
        return Err("Cannot delete product as it has active child batch/variant products.".to_string());
    }

    // Check for references in active vouchers
    let voucher_references: Vec<(String, String)> = sqlx::query_as::<_, (String, String)>(
        "SELECT DISTINCT v.voucher_type, v.voucher_no 
         FROM voucher_items vi 
         JOIN vouchers v ON vi.voucher_id = v.id 
         WHERE vi.product_id = ? AND v.deleted_at IS NULL 
         LIMIT 3",
    )
    .bind(&id)
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    if !voucher_references.is_empty() {
        let refs = voucher_references
            .into_iter()
            .map(|(v_type, v_no)| format!("{} ({})", v_no, v_type.replace('_', " ")))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!("Cannot delete product as it is referenced in active vouchers: {}", refs));
    }

    // Check for references in active stock_movements
    let stock_movements: Vec<(String, String)> = sqlx::query_as::<_, (String, String)>(
        "SELECT DISTINCT v.voucher_type, v.voucher_no 
         FROM stock_movements sm 
         JOIN vouchers v ON sm.voucher_id = v.id 
         WHERE sm.product_id = ? AND v.deleted_at IS NULL 
         LIMIT 3",
    )
    .bind(&id)
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    if !stock_movements.is_empty() {
        let refs = stock_movements
            .into_iter()
            .map(|(v_type, v_no)| format!("{} ({})", v_no, v_type.replace('_', " ")))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!("Cannot delete product as it has stock movement records in: {}", refs));
    }

    sqlx::query(
        "UPDATE products 
         SET deleted_at = CURRENT_TIMESTAMP, deleted_by = ?, is_active = 0, updated_at = CURRENT_TIMESTAMP 
         WHERE id = ?",
    )
    .bind(deleted_by)
    .bind(id)
    .execute(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn get_deleted_products(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<Product>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, Product>(
        "SELECT products.id, products.code, products.name, products.group_id, products.brand_id, products.color_id,
                pc.name as color_name, products.supplier_id,
                coa.account_name as supplier_name,
                products.unit_id, products.purchase_rate, products.sales_rate, products.mrp, products.cost, products.barcode, products.part_number, products.serial_number, products.imei, products.warranty_months, products.battery_health, products.is_active, products.created_at,
                EXISTS(SELECT 1 FROM voucher_items vi JOIN vouchers v ON vi.voucher_id = v.id WHERE vi.product_id = products.id AND v.deleted_at IS NULL) as has_transactions,
                products.hsn_sac_code, products.gst_slab_id,
                COALESCE(products.is_master, 0) as is_master,
                products.parent_product_id,
                COALESCE(products.is_margin_scheme_default, 0) as is_margin_scheme_default,
                products.vehicle_manufacturer, products.vehicle_model, products.vehicle_year, products.vehicle_odometer, products.vehicle_fuel_type, products.vehicle_transmission, products.vehicle_owner, products.vehicle_color,
                COALESCE(products.purchase_deduction, 0) as purchase_deduction,
                COALESCE(products.sales_deduction, 0) as sales_deduction
         FROM products
         LEFT JOIN chart_of_accounts coa ON products.supplier_id = coa.id
         LEFT JOIN product_colors pc ON products.color_id = pc.id
         WHERE products.deleted_at IS NOT NULL 
         ORDER BY products.deleted_at DESC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn restore_product(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    sqlx::query(
        "UPDATE products 
         SET deleted_at = NULL, deleted_by = NULL, is_active = 1, updated_at = CURRENT_TIMESTAMP 
         WHERE id = ?",
    )
    .bind(id)
    .execute(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn hard_delete_product(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;

    let child_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM products WHERE parent_product_id = ?",
    )
    .bind(&id)
    .fetch_one(&pool)
    .await
    .unwrap_or(0);

    if child_count > 0 {
        return Err("Cannot permanently delete product as it has child batch/variant products.".to_string());
    }

    // Reference checks (active vouchers)
    let voucher_references: Vec<(String, String)> = sqlx::query_as::<_, (String, String)>(
        "SELECT DISTINCT v.voucher_type, v.voucher_no 
         FROM voucher_items vi 
         JOIN vouchers v ON vi.voucher_id = v.id 
         WHERE vi.product_id = ? AND v.deleted_at IS NULL 
         LIMIT 3",
    )
    .bind(&id)
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    if !voucher_references.is_empty() {
        let refs = voucher_references
            .into_iter()
            .map(|(v_type, v_no)| format!("{} ({})", v_no, v_type.replace('_', " ")))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "Cannot permanently delete product as it is referenced in active vouchers: {}",
            refs
        ));
    }

    // Reference checks (soft-deleted vouchers in Recycle Bin)
    let deleted_voucher_references: Vec<(String, String)> = sqlx::query_as::<_, (String, String)>(
        "SELECT DISTINCT v.voucher_type, v.voucher_no 
         FROM voucher_items vi 
         JOIN vouchers v ON vi.voucher_id = v.id 
         WHERE vi.product_id = ? AND v.deleted_at IS NOT NULL 
         LIMIT 3",
    )
    .bind(&id)
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    if !deleted_voucher_references.is_empty() {
        let refs = deleted_voucher_references
            .into_iter()
            .map(|(v_type, raw_no)| format!("{} ({})", crate::commands::settings::clean_deleted_voucher_no(&raw_no), v_type.replace('_', " ")))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "Cannot permanently delete product as it is referenced in Recycle Bin voucher(s): {}. Please permanently delete those vouchers in Voucher Settings first.",
            refs
        ));
    }

    let stock_movements: Vec<(String, String)> = sqlx::query_as::<_, (String, String)>(
        "SELECT DISTINCT v.voucher_type, v.voucher_no 
         FROM stock_movements sm 
         JOIN vouchers v ON sm.voucher_id = v.id 
         WHERE sm.product_id = ? AND v.deleted_at IS NULL 
         LIMIT 3",
    )
    .bind(&id)
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    if !stock_movements.is_empty() {
        let refs = stock_movements
            .into_iter()
            .map(|(v_type, v_no)| format!("{} ({})", v_no, v_type.replace('_', " ")))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "Cannot permanently delete product as it has stock movement records in: {}",
            refs
        ));
    }

    // Fetch and delete product images on disk
    let image_paths: Vec<String> = sqlx::query_scalar(
        "SELECT image_path FROM product_images WHERE product_id = ?"
    )
    .bind(&id)
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    for path_str in image_paths {
        let path = std::path::Path::new(&path_str);
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }
    }

    sqlx::query("DELETE FROM products WHERE id = ?")
        .bind(id)
        .execute(&pool)
        .await
        .map_err(|e| e.to_string())?;

    Ok(())
}

// ============= PRODUCT IMAGES =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct ProductImage {
    pub id: String,
    pub product_id: String,
    pub image_path: String,
    pub display_order: i64,
    pub created_at: String,
}

#[tauri::command]
pub async fn upload_product_image(
    app_handle: tauri::AppHandle,
    registry: State<'_, Arc<DbRegistry>>,
    product_id: String,
    filename: String,
    base64_data: String,
) -> Result<ProductImage, String> {
    use tauri::Manager;
    use base64::Engine;

    let target_company_id = registry
        .active_company_id()
        .await
        .ok_or_else(|| "No active company selected.".to_string())?;

    let company: crate::company_db::CompanyInfo = sqlx::query_as(
        "SELECT id, name, slug, db_path, is_deleted, is_primary, is_secondary, created_at, last_opened
         FROM companies WHERE id = ?"
    )
    .bind(&target_company_id)
    .fetch_optional(&registry.master_pool)
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "Company not found".to_string())?;

    let clean_base64 = if base64_data.contains("base64,") {
        base64_data.split("base64,").nth(1).unwrap_or(&base64_data)
    } else {
        &base64_data
    };

    let bytes = base64::prelude::BASE64_STANDARD
        .decode(clean_base64.trim())
        .map_err(|e| format!("Failed to decode base64 image data: {}", e))?;

    let pool = registry.active_pool().await?;
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM product_images WHERE product_id = ?"
    )
    .bind(&product_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())?;

    if count >= 10 {
        return Err("Maximum limit of 10 images reached for this product.".to_string());
    }

    let ext = std::path::Path::new(&filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("png");

    let app_dir = app_handle.path().app_data_dir().map_err(|e| e.to_string())?;
    let image_id = Uuid::now_v7().to_string();
    let file_relative_dir = format!("product_images/{}/{}", company.slug, product_id);
    let target_dir = app_dir.join(&file_relative_dir);
    std::fs::create_dir_all(&target_dir).map_err(|e| e.to_string())?;

    let filename_saved = format!("{}.{}", image_id, ext);
    let full_image_path = target_dir.join(&filename_saved);
    std::fs::write(&full_image_path, bytes).map_err(|e| e.to_string())?;

    let db_image_path = full_image_path.to_string_lossy().to_string();

    sqlx::query(
        "INSERT INTO product_images (id, product_id, image_path, display_order)
         VALUES (?, ?, ?, ?)"
    )
    .bind(&image_id)
    .bind(&product_id)
    .bind(&db_image_path)
    .bind(count)
    .execute(&pool)
    .await
    .map_err(|e| e.to_string())?;

    let _ = sqlx::query("UPDATE products SET updated_at = CURRENT_TIMESTAMP WHERE id = ?")
        .bind(&product_id)
        .execute(&pool)
        .await;

    sqlx::query_as::<_, ProductImage>(
        "SELECT id, product_id, image_path, display_order, created_at FROM product_images WHERE id = ?"
    )
    .bind(image_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_product_images(
    registry: State<'_, Arc<DbRegistry>>,
    product_id: String,
) -> Result<Vec<ProductImage>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, ProductImage>(
        "SELECT id, product_id, image_path, display_order, created_at
         FROM product_images
         WHERE product_id = ?
         ORDER BY display_order ASC, created_at ASC"
    )
    .bind(product_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_product_image(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    
    // Fetch image details first
    let img: Option<(String, String)> = sqlx::query_as(
        "SELECT image_path, product_id FROM product_images WHERE id = ?"
    )
    .bind(&id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    if let Some((image_path, product_id)) = img {
        // Delete file on disk
        let path = std::path::Path::new(&image_path);
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }

        // Delete from database
        sqlx::query("DELETE FROM product_images WHERE id = ?")
            .bind(&id)
            .execute(&pool)
            .await
            .map_err(|e| e.to_string())?;

        // Reorder remaining images
        let remaining_images: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM product_images WHERE product_id = ? ORDER BY display_order ASC, created_at ASC"
        )
        .bind(&product_id)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

        for (idx, img_id) in remaining_images.iter().enumerate() {
            let _ = sqlx::query("UPDATE product_images SET display_order = ? WHERE id = ?")
                .bind(idx as i64)
                .bind(img_id)
                .execute(&pool)
                .await;
        }

        let _ = sqlx::query("UPDATE products SET updated_at = CURRENT_TIMESTAMP WHERE id = ?")
            .bind(&product_id)
            .execute(&pool)
            .await;
    }

    Ok(())
}

#[tauri::command]
pub async fn reorder_product_images(
    registry: State<'_, Arc<DbRegistry>>,
    image_ids: Vec<String>,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    for (idx, id) in image_ids.iter().enumerate() {
        sqlx::query("UPDATE product_images SET display_order = ? WHERE id = ?")
            .bind(idx as i64)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    }

    if let Some(first_id) = image_ids.first() {
        let _ = sqlx::query("UPDATE products SET updated_at = CURRENT_TIMESTAMP WHERE id = (SELECT product_id FROM product_images WHERE id = ?)")
            .bind(first_id)
            .execute(&mut *tx)
            .await;
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(())
}

// ============= R2 / SPA SYNC =============

/// Resize an image to fit within a 1920×1920 boundary (preserving aspect ratio)
/// and return the bytes encoded as WebP.
fn optimize_image_to_webp(raw: &[u8]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(raw)
        .map_err(|e| format!("Failed to decode image: {}", e))?;

    let (w, h) = img.dimensions();
    let max_side: u32 = 1920;

    let resized = if w > max_side || h > max_side {
        img.resize(max_side, max_side, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };

    let mut out: Vec<u8> = Vec::new();
    resized
        .write_to(
            &mut std::io::Cursor::new(&mut out),
            image::ImageFormat::WebP,
        )
        .map_err(|e| format!("Failed to encode to WebP: {}", e))?;

    Ok(out)
}

/// Build an S3 client targeting the configured Cloudflare R2 endpoint.
async fn build_r2_client(
    endpoint_url: &str,
    access_key_id: &str,
    secret_access_key: &str,
) -> aws_sdk_s3::Client {
    let creds = Credentials::new(
        access_key_id,
        secret_access_key,
        None,
        None,
        "r2-credentials",
    );

    let config = aws_sdk_s3::Config::builder()
        .behavior_version(aws_sdk_s3::config::BehaviorVersion::latest())
        .credentials_provider(creds)
        .region(Region::new("auto"))
        .endpoint_url(endpoint_url)
        .force_path_style(true)
        .build();

    aws_sdk_s3::Client::from_conf(config)
}

/// Check if a given key already exists in the R2 bucket (head_object).
async fn r2_object_exists(
    client: &aws_sdk_s3::Client,
    bucket: &str,
    key: &str,
) -> bool {
    client
        .head_object()
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .is_ok()
}

#[tauri::command]
pub async fn sync_all_to_r2(
    _app_handle: tauri::AppHandle,
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<(), String> {
    // ── 1. Load R2 config from app_settings ──
    let pool = registry.active_pool().await?;

    let get_setting = |key: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT setting_value FROM app_settings WHERE setting_key = ?",
            )
            .bind(key)
            .fetch_optional(&pool)
            .await
            .ok()
            .flatten()
        }
    };

    let enabled = get_setting("r2_sync_enabled").await.unwrap_or_default();
    if enabled != "true" {
        return Err("Public product pages feature is disabled. Enable it in Product Settings first.".to_string());
    }

    let endpoint_url = get_setting("r2_endpoint_url").await
        .or_else(|| std::env::var("R2_ENDPOINT_URL").ok())
        .ok_or("R2_ENDPOINT_URL is not configured")?;

    let bucket = get_setting("r2_bucket_name").await
        .or_else(|| std::env::var("R2_BUCKET_NAME").ok())
        .ok_or("R2_BUCKET_NAME is not configured")?;

    let access_key_id = get_setting("r2_access_key_id").await
        .or_else(|| std::env::var("R2_ACCESS_KEY_ID").ok())
        .ok_or("R2_ACCESS_KEY_ID is not configured")?;

    let secret_access_key = get_setting("r2_secret_access_key").await
        .or_else(|| std::env::var("R2_SECRET_ACCESS_KEY").ok())
        .ok_or("R2_SECRET_ACCESS_KEY is not configured")?;

    let public_url = get_setting("r2_public_url").await
        .or_else(|| std::env::var("R2_PUBLIC_URL").ok())
        .ok_or("R2_PUBLIC_URL is not configured")?;
    let public_url = public_url.trim_end_matches('/').to_string();

    // ── 2. Fetch company info ──
    let active_company_id = registry
        .active_company_id()
        .await
        .ok_or("No active company selected")?;

    let company: crate::company_db::CompanyInfo = sqlx::query_as(
        "SELECT id, name, slug, db_path, is_deleted, is_primary, is_secondary, created_at, last_opened
         FROM companies WHERE id = ?",
    )
    .bind(&active_company_id)
    .fetch_optional(&registry.master_pool)
    .await
    .map_err(|e| e.to_string())?
    .ok_or("Active company not found")?;

    // Company name used as "location" in the JSON payload
    let company_name = company.name.clone();

    // Fetch company profile for the actual company name display
    let company_display_name: Option<String> = sqlx::query_scalar(
        "SELECT company_name FROM company_profile LIMIT 1",
    )
    .fetch_optional(&pool)
    .await
    .ok()
    .flatten();

    let location = company_display_name.unwrap_or_else(|| company_name.clone());

    // ── 3. Build S3 / R2 client ──
    let client = build_r2_client(&endpoint_url, &access_key_id, &secret_access_key).await;

    // ── 4. Fetch all active products ──
    #[derive(sqlx::FromRow)]
    struct ProductRow {
        id: String,
        name: String,
        sales_rate: f64,
        vehicle_manufacturer: Option<String>,
        vehicle_model: Option<String>,
        vehicle_year: Option<i64>,
        vehicle_odometer: Option<f64>,
        vehicle_fuel_type: Option<String>,
        vehicle_transmission: Option<String>,
        vehicle_owner: Option<String>,
        vehicle_color: Option<String>,
    }

    let products: Vec<ProductRow> = sqlx::query_as(
        "SELECT id, name, sales_rate,
                vehicle_manufacturer, vehicle_model, vehicle_year,
                vehicle_odometer, vehicle_fuel_type, vehicle_transmission,
                vehicle_owner, vehicle_color
         FROM products
         WHERE deleted_at IS NULL AND is_active = 1",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    // ── 5. Process each product ──
    for product in &products {
        // Fetch images for this product
        #[derive(sqlx::FromRow)]
        struct ImageRow {
            id: String,
            image_path: String,
        }

        let images: Vec<ImageRow> = sqlx::query_as(
            "SELECT id, image_path FROM product_images
             WHERE product_id = ?
             ORDER BY display_order ASC, created_at ASC",
        )
        .bind(&product.id)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

        let mut public_image_urls: Vec<String> = Vec::new();

        for img in &images {
            let r2_key = format!(
                "product_images/{}/{}/{}.webp",
                company.slug, product.id, img.id
            );
            let public_img_url = format!("{}/{}", public_url, r2_key);

            // Smart sync: skip if already exists in R2
            if r2_object_exists(&client, &bucket, &r2_key).await {
                public_image_urls.push(public_img_url);
                continue;
            }

            // Read & optimize
            let raw = std::fs::read(&img.image_path)
                .map_err(|e| format!("Failed to read image {}: {}", img.image_path, e))?;

            let webp_bytes = optimize_image_to_webp(&raw)?;

            // Upload to R2
            client
                .put_object()
                .bucket(&bucket)
                .key(&r2_key)
                .content_type("image/webp")
                .body(ByteStream::from(webp_bytes))
                .send()
                .await
                .map_err(|e| format!("Failed to upload image {}: {}", r2_key, e))?;

            public_image_urls.push(public_img_url);
        }

        // ── 6. Build the JSON payload ──
        let title = {
            let parts: Vec<String> = [
                product.vehicle_manufacturer.clone(),
                product.vehicle_model.clone(),
                product.vehicle_year.map(|y| y.to_string()),
            ]
            .into_iter()
            .flatten()
            .collect();
            if parts.is_empty() {
                product.name.clone()
            } else {
                parts.join(" ")
            }
        };

        let mileage_str = product.vehicle_odometer
            .map(|km| format!("{} km", km))
            .unwrap_or_default();

        let owner_str = product.vehicle_owner
            .as_deref()
            .map(|o| match o {
                "1" => "1st".to_string(),
                "2" => "2nd".to_string(),
                "3" => "3rd".to_string(),
                other => format!("{} Owner", other),
            })
            .unwrap_or_default();

        let payload = serde_json::json!({
            "id": product.id,
            "title": title,
            "price": product.sales_rate,
            "location": location,
            "specs": {
                "manufacturer": product.vehicle_manufacturer,
                "model": product.vehicle_model,
                "year": product.vehicle_year.map(|y| y.to_string()),
                "mileage": mileage_str,
                "fuel": product.vehicle_fuel_type,
                "transmission": product.vehicle_transmission,
                "owners": owner_str,
                "color": product.vehicle_color,
            },
            "images": public_image_urls,
        });

        let json_str = serde_json::to_string_pretty(&payload)
            .map_err(|e| format!("Failed to serialize JSON: {}", e))?;

        // ── 7. Upload JSON to R2 (always refreshed) ──
        let json_key = format!("products/{}.json", product.id);
        client
            .put_object()
            .bucket(&bucket)
            .key(&json_key)
            .content_type("application/json")
            .body(ByteStream::from(json_str.into_bytes()))
            .send()
            .await
            .map_err(|e| format!("Failed to upload JSON for product {}: {}", product.id, e))?;
    }

    Ok(())
}

#[tauri::command]
pub async fn share_listing_to_whatsapp(specs_text: String, image_paths: Vec<String>) -> Result<(), String> {
    use std::path::Path;
    use std::thread::sleep;
    use std::time::Duration;
    use std::borrow::Cow;

    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    let mut enigo = enigo::Enigo::new(&enigo::Settings::default()).map_err(|e| e.to_string())?;

    // STEP 1: Copy Specs Text to Clipboard & give OS a brief rest
    clipboard.set_text(specs_text).map_err(|e| e.to_string())?;
    sleep(Duration::from_millis(150));

    // STEP 2: Trigger the first Paste action to drop the spec caption into the active chat UI
    simulate_paste(&mut enigo)?;
    sleep(Duration::from_millis(300));

    // STEP 3: Sequential Media Loop Injection
    for path in image_paths {
        if !Path::new(&path).exists() { continue; }

        // Decode the file format directly to raw byte arrays 
        let img = image::open(&path).map_err(|e| e.to_string())?;
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        
        let img_data = arboard::ImageData {
            width: w as usize,
            height: h as usize,
            bytes: Cow::Owned(rgba.into_raw()),
        };

        // Inject the current image frame into the OS registry buffer
        clipboard.set_image(img_data).map_err(|e| e.to_string())?;
        sleep(Duration::from_millis(150));

        // Fire paste action to attach the image file object to the WhatsApp message stack
        simulate_paste(&mut enigo)?;
        
        // Critical padding delay: allows WhatsApp's UI interface thread to process the attachment
        sleep(Duration::from_millis(400));
    }

    Ok(())
}

fn simulate_paste(enigo: &mut enigo::Enigo) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use enigo::{Direction::{Click, Press, Release}, Key, Keyboard};
        enigo.key(Key::Meta, Press).map_err(|e| e.to_string())?;
        enigo.key(Key::Unicode('v'), Click).map_err(|e| e.to_string())?;
        enigo.key(Key::Meta, Release).map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "macos"))]
    {
        use enigo::{Direction::{Click, Press, Release}, Key, Keyboard};
        enigo.key(Key::Control, Press).map_err(|e| e.to_string())?;
        enigo.key(Key::Unicode('v'), Click).map_err(|e| e.to_string())?;
        enigo.key(Key::Control, Release).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ============= PRODUCT TRACE =============

#[derive(Serialize, Deserialize)]
pub struct ProductTraceInfo {
    pub id: String,
    pub code: String,
    pub name: String,
    pub barcode: Option<String>,
    pub unit_symbol: String,
    pub purchase_rate: f64,
    pub sales_rate: f64,
    pub mrp: f64,
    pub current_stock: f64,
    pub group_name: Option<String>,
    pub brand_name: Option<String>,
    pub supplier_name: Option<String>,
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct ProductTraceTransaction {
    pub voucher_id: String,
    pub voucher_no: String,
    pub voucher_type: String,
    pub voucher_date: String,
    pub party_name: Option<String>,
    pub movement_type: String,
    pub quantity: f64,
    pub unit_symbol: String,
    pub rate: f64,
    pub discount_percent: f64,
    pub discount_amount: f64,
    pub total_amount: f64,
    pub tax_amount: f64,
}

#[derive(Serialize, Deserialize)]
pub struct ProductTraceSummary {
    pub total_purchase_qty: f64,
    pub total_purchase_amount: f64,
    pub avg_purchase_rate: f64,
    pub total_sales_qty: f64,
    pub total_sales_amount: f64,
    pub avg_sales_rate: f64,
    pub current_stock: f64,
}

#[derive(Serialize, Deserialize)]
pub struct ProductTraceResponse {
    pub product: ProductTraceInfo,
    pub summary: ProductTraceSummary,
    pub transactions: Vec<ProductTraceTransaction>,
}

#[tauri::command]
pub async fn get_product_trace(
    registry: State<'_, Arc<DbRegistry>>,
    product_id: String,
    from_date: Option<String>,
    to_date: Option<String>,
) -> Result<ProductTraceResponse, String> {
    let pool = registry.active_pool().await?;

    // 1. Fetch Product metadata
    let product_row: Option<(
        String,
        String,
        String,
        Option<String>,
        String,
        f64,
        f64,
        f64,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT 
            p.id, p.code, p.name, p.barcode,
            u.symbol as unit_symbol,
            CAST(p.purchase_rate AS REAL),
            CAST(p.sales_rate AS REAL),
            CAST(p.mrp AS REAL),
            pg.name as group_name,
            pb.name as brand_name,
            coa.account_name as supplier_name
         FROM products p
         JOIN units u ON p.unit_id = u.id
         LEFT JOIN product_groups pg ON p.group_id = pg.id
         LEFT JOIN product_brands pb ON p.brand_id = pb.id
         LEFT JOIN chart_of_accounts coa ON p.supplier_id = coa.id
         WHERE p.id = ?"
    )
    .bind(&product_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    let (p_id, p_code, p_name, p_barcode, p_unit_symbol, p_purchase_rate, p_sales_rate, p_mrp, p_group_name, p_brand_name, p_supplier_name) = 
        product_row.ok_or_else(|| "Product not found".to_string())?;

    // 2. Fetch current stock
    let current_stock: f64 = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(
            CASE
                WHEN sm.movement_type = 'IN' THEN sm.quantity
                WHEN sm.movement_type = 'OUT' THEN -sm.quantity
                ELSE 0
            END
        ), 0) AS REAL)
        FROM stock_movements sm
        JOIN vouchers v ON sm.voucher_id = v.id
        WHERE sm.product_id = ? AND v.deleted_at IS NULL"
    )
    .bind(&product_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())?;

    // 3. Fetch transactions from voucher_items
    let mut query_str = String::from(
        "SELECT
            v.id as voucher_id,
            v.voucher_no,
            v.voucher_type,
            v.voucher_date,
            COALESCE(
                (SELECT name FROM customers WHERE id = v.party_id),
                (SELECT name FROM suppliers WHERE id = v.party_id),
                (SELECT account_name FROM chart_of_accounts WHERE id = v.party_id),
                (SELECT account_name FROM chart_of_accounts WHERE id = v.account_id),
                'Counter / Cash'
            ) as party_name,
            CASE 
                WHEN v.voucher_type IN ('purchase_invoice', 'sales_return', 'opening_stock') THEN 'IN'
                WHEN v.voucher_type IN ('sales_invoice', 'purchase_return', 'delivery_note') THEN 'OUT'
                ELSE 'IN'
            END as movement_type,
            CAST(COALESCE(NULLIF(vi.final_quantity, 0), vi.initial_quantity, 0) AS REAL) as quantity,
            COALESCE(u.symbol, ?) as unit_symbol,
            CAST(COALESCE(vi.rate, 0) AS REAL) as rate,
            CAST(COALESCE(vi.discount_percent, 0) AS REAL) as discount_percent,
            CAST(COALESCE(vi.discount_amount, 0) AS REAL) as discount_amount,
            CAST(COALESCE(NULLIF(vi.net_amount, 0), vi.amount, 0) AS REAL) as total_amount,
            CAST(COALESCE(vi.tax_amount, 0) AS REAL) as tax_amount
        FROM voucher_items vi
        JOIN vouchers v ON vi.voucher_id = v.id
        LEFT JOIN units u ON vi.unit_id = u.id
        WHERE vi.product_id = ?
          AND v.deleted_at IS NULL"
    );

    if from_date.is_some() {
        query_str.push_str(" AND v.voucher_date >= ?");
    }
    if to_date.is_some() {
        query_str.push_str(" AND v.voucher_date <= ?");
    }

    query_str.push_str(" ORDER BY v.voucher_date DESC, v.created_at DESC");

    let mut query = sqlx::query_as::<_, ProductTraceTransaction>(&query_str)
        .bind(&p_unit_symbol)
        .bind(&product_id);

    if let Some(ref fd) = from_date {
        query = query.bind(fd);
    }
    if let Some(ref td) = to_date {
        query = query.bind(td);
    }

    let transactions = query.fetch_all(&pool).await.map_err(|e| e.to_string())?;

    // 4. Compute summary metrics
    let mut total_purchase_qty = 0.0;
    let mut total_purchase_amount = 0.0;
    let mut total_sales_qty = 0.0;
    let mut total_sales_amount = 0.0;

    for tx in &transactions {
        if tx.voucher_type == "purchase_invoice" {
            total_purchase_qty += tx.quantity;
            total_purchase_amount += tx.total_amount;
        } else if tx.voucher_type == "sales_invoice" {
            total_sales_qty += tx.quantity;
            total_sales_amount += tx.total_amount;
        }
    }

    let avg_purchase_rate = if total_purchase_qty > 0.0 {
        total_purchase_amount / total_purchase_qty
    } else {
        p_purchase_rate
    };

    let avg_sales_rate = if total_sales_qty > 0.0 {
        total_sales_amount / total_sales_qty
    } else {
        p_sales_rate
    };

    let product_info = ProductTraceInfo {
        id: p_id,
        code: p_code,
        name: p_name,
        barcode: p_barcode,
        unit_symbol: p_unit_symbol,
        purchase_rate: p_purchase_rate,
        sales_rate: p_sales_rate,
        mrp: p_mrp,
        current_stock,
        group_name: p_group_name,
        brand_name: p_brand_name,
        supplier_name: p_supplier_name,
    };

    let summary = ProductTraceSummary {
        total_purchase_qty,
        total_purchase_amount,
        avg_purchase_rate,
        total_sales_qty,
        total_sales_amount,
        avg_sales_rate,
        current_stock,
    };

    Ok(ProductTraceResponse {
        product: product_info,
        summary,
        transactions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn setup_products_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();

        sqlx::query("CREATE TABLE products (id TEXT PRIMARY KEY, code TEXT NOT NULL)")
            .execute(&pool)
            .await
            .unwrap();

        pool
    }

    #[test]
    fn test_compute_next_product_code_starts_at_1001() {
        assert_eq!(compute_next_product_code(None), "1001");
        assert_eq!(compute_next_product_code(Some(101)), "1001");
        assert_eq!(compute_next_product_code(Some(999)), "1001");
        assert_eq!(compute_next_product_code(Some(1000)), "1001");
        assert_eq!(compute_next_product_code(Some(1001)), "1002");
        assert_eq!(compute_next_product_code(Some(1234)), "1235");
    }

    #[tokio::test]
    async fn test_generate_product_code_pool_and_tx() {
        let pool = setup_products_pool().await;

        assert_eq!(generate_product_code(&pool).await.unwrap(), "1001");

        // Non-numeric codes should not affect numeric start
        sqlx::query("INSERT INTO products (id, code) VALUES ('p0', 'SHIRT-M')")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(generate_product_code(&pool).await.unwrap(), "1001");

        // Existing legacy code below 1001 should still jump to 1001
        sqlx::query("INSERT INTO products (id, code) VALUES ('p1', '101')")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(generate_product_code(&pool).await.unwrap(), "1001");

        // Sequential increment inside a transaction
        let mut tx = pool.begin().await.unwrap();
        let c1 = generate_product_code_in_tx(&mut tx).await.unwrap();
        assert_eq!(c1, "1001");
        sqlx::query("INSERT INTO products (id, code) VALUES ('p2', ?)")
            .bind(&c1)
            .execute(&mut *tx)
            .await
            .unwrap();

        let c2 = generate_product_code_in_tx(&mut tx).await.unwrap();
        assert_eq!(c2, "1002");
        tx.commit().await.unwrap();

        assert_eq!(generate_product_code(&pool).await.unwrap(), "1002");
    }
}


