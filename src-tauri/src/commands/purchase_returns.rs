use crate::company_db::DbRegistry;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::State;
use uuid::Uuid;

use super::invoices::{finalize_processed_items, prepare_voucher_line};

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

// ============= PURCHASE RETURN =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct PurchaseReturn {
    pub id: String,
    pub voucher_no: String,
    pub voucher_date: String,
    pub supplier_id: String,
    pub supplier_name: String,
    pub party_type: String,
    pub reference: Option<String>,
    pub total_amount: f64,
    pub tax_amount: f64,
    pub freight_charge: f64,
    pub round_off: f64,
    pub grand_total: f64,
    pub discount_rate: Option<f64>,
    pub discount_amount: Option<f64>,
    pub narration: Option<String>,
    pub status: String,
    pub created_at: String,
    pub deleted_at: Option<String>,
    pub tax_inclusive: i64,
    pub gst_disabled: i64,
    pub currency_id: Option<String>,
    pub exchange_rate: Option<f64>,
    pub foreign_total: Option<f64>,
    pub foreign_currency_code: Option<String>,
    pub foreign_currency_symbol: Option<String>,
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct PurchaseReturnItem {
    pub id: String,
    pub voucher_id: String,
    pub item_type: Option<String>,
    pub product_id: Option<String>,
    pub service_id: Option<String>,
    pub product_name: Option<String>,
    pub description: Option<String>,
    pub initial_quantity: f64,
    pub count: i64,
    pub deduction_per_unit: f64,
    pub final_quantity: f64,
    pub unit_id: Option<String>,
    pub base_quantity: f64,
    pub rate: f64,
    pub amount: f64,     // gross amount (original, before invoice discount)
    pub net_amount: f64, // net amount (after invoice discount)
    pub tax_rate: f64,
    pub tax_amount: f64,
    pub discount_percent: f64,
    pub discount_amount: f64,
    pub invoice_discount_amount: f64,
    pub remarks: Option<String>,
    pub cgst_rate: f64,
    pub sgst_rate: f64,
    pub igst_rate: f64,
    pub cgst_amount: f64,
    pub sgst_amount: f64,
    pub igst_amount: f64,
    pub hsn_sac_code: Option<String>,
    pub gst_slab_id: Option<String>,
    pub resolved_gst_rate: f64,
}

#[derive(Deserialize)]
pub struct CreatePurchaseReturnItem {
    #[serde(default = "default_item_type")]
    pub item_type: String,
    pub product_id: Option<String>,
    pub service_id: Option<String>,
    pub unit_id: Option<String>,
    pub description: Option<String>,
    pub initial_quantity: f64,
    pub count: i64,
    pub deduction_per_unit: f64,
    pub rate: f64,
    pub tax_rate: f64,
    pub discount_percent: Option<f64>,
    pub discount_amount: Option<f64>,
    pub remarks: Option<String>,
}

fn default_item_type() -> String {
    "product".to_string()
}

#[derive(Deserialize)]
pub struct CreatePurchaseReturn {
    #[serde(default)]
    pub voucher_no: Option<String>,
    pub supplier_id: String,
    pub party_type: String,
    pub voucher_date: String,
    pub reference: Option<String>,
    pub narration: Option<String>,
    pub discount_rate: Option<f64>,
    pub discount_amount: Option<f64>,
    #[serde(default)]
    pub freight_charge: Option<f64>,
    #[serde(default)]
    pub round_off: Option<f64>,
    pub items: Vec<CreatePurchaseReturnItem>,
    pub tax_inclusive: Option<bool>,
    pub gst_disabled: Option<bool>,
    /// Foreign currency for this return.
    #[serde(default)]
    pub currency_id: Option<String>,
    /// Exchange rate: 1 foreign unit = this many base currency units.
    #[serde(default)]
    pub exchange_rate: Option<f64>,
}

#[tauri::command]
pub async fn get_purchase_returns(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<PurchaseReturn>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, PurchaseReturn>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            v.party_id as supplier_id,
            coa.account_name as supplier_name,
            v.party_type,
            v.reference,
            v.total_amount,
            COALESCE(SUM(vi.tax_amount), 0) as tax_amount,
            COALESCE(v.freight_charge, 0.0) as freight_charge,
            COALESCE(v.round_off, 0.0) as round_off,
            COALESCE(v.grand_total, ROUND(COALESCE(v.subtotal, v.total_amount, 0) - COALESCE(v.discount_amount, 0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0), 0) + COALESCE(v.freight_charge, 0.0) + COALESCE(v.round_off, 0.0), 2)) as grand_total,
            v.discount_rate,
            v.discount_amount,
            v.narration,
            v.status,
            v.created_at,
            v.deleted_at,
            COALESCE(v.tax_inclusive, 0) as tax_inclusive,
            COALESCE(v.gst_disabled, 0) as gst_disabled,
            v.currency_id,
            v.exchange_rate,
            v.foreign_total,
            cur.code as foreign_currency_code,
            cur.symbol as foreign_currency_symbol
         FROM vouchers v
         LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
         LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
         LEFT JOIN currencies cur ON v.currency_id = cur.id
         WHERE v.voucher_type = 'purchase_return' AND v.deleted_at IS NULL
         GROUP BY v.id
         ORDER BY v.voucher_date DESC, v.id DESC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_purchase_return(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<PurchaseReturn, String> {
    let pool = registry.active_pool().await?;
    let invoice = sqlx::query_as::<_, PurchaseReturn>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            v.party_id as supplier_id,
            coa.account_name as supplier_name,
            v.party_type,
            v.reference,
            v.total_amount,
            COALESCE(SUM(vi.tax_amount), 0) as tax_amount,
            COALESCE(v.freight_charge, 0.0) as freight_charge,
            COALESCE(v.round_off, 0.0) as round_off,
            COALESCE(v.grand_total, ROUND(COALESCE(v.subtotal, v.total_amount, 0) - COALESCE(v.discount_amount, 0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0), 0) + COALESCE(v.freight_charge, 0.0) + COALESCE(v.round_off, 0.0), 2)) as grand_total,
            v.discount_rate,
            v.discount_amount,
            v.narration,
            v.status,
            v.created_at,
            v.deleted_at,
            COALESCE(v.tax_inclusive, 0) as tax_inclusive,
            COALESCE(v.gst_disabled, 0) as gst_disabled,
            v.currency_id,
            v.exchange_rate,
            v.foreign_total,
            cur.code as foreign_currency_code,
            cur.symbol as foreign_currency_symbol
         FROM vouchers v
         LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
         LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
         LEFT JOIN currencies cur ON v.currency_id = cur.id
         WHERE v.id = ? AND v.voucher_type = 'purchase_return' AND v.deleted_at IS NULL
         GROUP BY v.id",
    )
    .bind(id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "Purchase return not found".to_string())?;

    Ok(invoice)
}

#[tauri::command]
pub async fn get_purchase_return_items(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_id: String,
) -> Result<Vec<PurchaseReturnItem>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, PurchaseReturnItem>(
        "SELECT vi.*,
                COALESCE(p.name, s.name) as product_name
         FROM voucher_items vi
         LEFT JOIN products p ON vi.product_id = p.id
         LEFT JOIN services s ON vi.service_id = s.id
         WHERE vi.voucher_id = ?",
    )
    .bind(voucher_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_purchase_return(
    registry: State<'_, Arc<DbRegistry>>,
    invoice: CreatePurchaseReturn,
) -> Result<String, String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    let voucher_no = match &invoice.voucher_no {
        Some(v) if !v.trim().is_empty() => {
            let custom_no = v.trim().to_string();
            crate::voucher_seq::sync_voucher_sequence_if_higher_in_tx(&mut tx, "purchase_return", &custom_no).await?;
            custom_no
        }
        _ => crate::voucher_seq::get_next_voucher_number_in_tx(&mut tx, "purchase_return").await?,
    };
    let company_state: Option<String> =
        sqlx::query_scalar("SELECT state FROM company_profile ORDER BY id DESC LIMIT 1")
            .fetch_optional(&mut *tx)
            .await
            .ok()
            .flatten();
    let party_state: Option<String> =
        sqlx::query_scalar("SELECT state FROM chart_of_accounts WHERE id = ?")
            .bind(&invoice.supplier_id)
            .fetch_optional(&mut *tx)
            .await
            .ok()
            .flatten();
    let is_inter_state = crate::commands::tax_utils::is_inter_state(
        company_state.as_deref(),
        party_state.as_deref(),
    );
    let tax_inclusive = invoice.tax_inclusive.unwrap_or(false);
    let gst_disabled_by_voucher = invoice.gst_disabled.unwrap_or(false);
    let gst_enabled_globally: bool = sqlx::query_scalar::<_, String>(
        "SELECT setting_value FROM app_settings WHERE setting_key = 'gst_enabled'",
    )
    .fetch_optional(&mut *tx)
    .await
    .ok()
    .flatten()
    .map(|v| v == "true")
    .unwrap_or(false);
    let gst_disabled = gst_disabled_by_voucher || !gst_enabled_globally;

    let mut prepared_lines = Vec::new();
    for item in &invoice.items {
        let item_id = if item.item_type == "service" {
            item.service_id.as_deref().unwrap_or("")
        } else {
            item.product_id.as_deref().unwrap_or("")
        };
        prepared_lines.push(
            prepare_voucher_line(
                &mut tx,
                &pool,
                "purchase",
                &item.item_type,
                item_id,
                item.unit_id.as_deref(),
                item.description.clone(),
                item.initial_quantity,
                item.count,
                item.deduction_per_unit,
                item.rate,
                item.tax_rate,
                item.discount_percent,
                item.discount_amount,
                item.remarks.clone(),
                tax_inclusive,
                gst_disabled,
            )
            .await?,
        );
    }

    let (processed, discount_rate, discount_amount) = finalize_processed_items(
        prepared_lines,
        is_inter_state,
        invoice.discount_rate,
        invoice.discount_amount,
    );
    let processed_items = processed.items;
    let subtotal = processed.subtotal;
    let total_tax = processed.total_cgst + processed.total_sgst + processed.total_igst;
    let freight_charge_foreign = invoice.freight_charge.unwrap_or(0.0);
    let round_off_foreign = invoice.round_off.unwrap_or(0.0);
    let total_amount = subtotal - discount_amount;
    let grand_total = total_amount + total_tax + freight_charge_foreign + round_off_foreign;

    let exchange_rate = invoice.exchange_rate.unwrap_or(1.0).max(0.0001);
    let is_foreign_currency = invoice.currency_id.is_some() && exchange_rate != 1.0;
    let fx = if is_foreign_currency { exchange_rate } else { 1.0 };

    let grand_total_foreign = round2(grand_total);
    let subtotal_bc = if is_foreign_currency { round2(subtotal * exchange_rate) } else { round2(subtotal) };
    let discount_amount_bc = if is_foreign_currency { round2(discount_amount * exchange_rate) } else { round2(discount_amount) };
    let freight_charge_bc = if is_foreign_currency { round2(freight_charge_foreign * exchange_rate) } else { round2(freight_charge_foreign) };
    let round_off_bc = if is_foreign_currency { round2(round_off_foreign * exchange_rate) } else { round2(round_off_foreign) };
    let total_tax_bc = if is_foreign_currency { round2(total_tax * exchange_rate) } else { round2(total_tax) };
    let total_amount_bc = if is_foreign_currency { round2(total_amount * exchange_rate) } else { round2(total_amount) };
    let grand_total_bc = if is_foreign_currency { round2(grand_total * exchange_rate) } else { round2(grand_total) };

    let voucher_id = Uuid::now_v7().to_string();
    sqlx::query(
        "INSERT INTO vouchers (id, voucher_no, voucher_type, voucher_date, party_id, party_type, reference, subtotal, discount_rate, discount_amount, tax_amount, freight_charge, round_off, total_amount, narration, status, tax_inclusive, grand_total, gst_disabled, currency_id, exchange_rate, foreign_total)
         VALUES (?, ?, 'purchase_return', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'posted', ?, ?, ?, ?, ?, ?)",
    )
    .bind(&voucher_id)
    .bind(&voucher_no)
    .bind(&invoice.voucher_date)
    .bind(&invoice.supplier_id)
    .bind(&invoice.party_type)
    .bind(&invoice.reference)
    .bind(subtotal_bc)
    .bind(discount_rate)
    .bind(discount_amount_bc)
    .bind(total_tax_bc)
    .bind(freight_charge_bc)
    .bind(round_off_bc)
    .bind(total_amount_bc)
    .bind(&invoice.narration)
    .bind(tax_inclusive as i64)
    .bind(grand_total_bc)
    .bind(gst_disabled as i64)
    .bind(&invoice.currency_id)
    .bind(exchange_rate)
    .bind(grand_total_foreign)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    for item in &processed_items {
        sqlx::query(
            "INSERT INTO voucher_items (id, voucher_id, item_type, product_id, service_id, description, initial_quantity, count, deduction_per_unit, final_quantity, unit_id, base_quantity, rate, amount, net_amount, tax_rate, tax_amount, discount_percent, discount_amount, invoice_discount_amount, remarks, cgst_rate, sgst_rate, igst_rate, cgst_amount, sgst_amount, igst_amount, hsn_sac_code, gst_slab_id, resolved_gst_rate)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&item.id)
        .bind(&voucher_id)
        .bind(&item.item_type)
        .bind(&item.product_id)
        .bind(&item.service_id)
        .bind(&item.description)
        .bind(item.initial_quantity)
        .bind(item.count)
        .bind(item.deduction_per_unit)
        .bind(item.final_quantity)
        .bind(&item.unit_id)
        .bind(item.base_quantity)
        .bind(item.rate)
        .bind(item.amount)
        .bind(item.net_amount)
        .bind(item.tax_rate)
        .bind(item.tax_amount)
        .bind(item.discount_percent)
        .bind(item.discount_amount)
        .bind(item.invoice_discount_amount)
        .bind(&item.remarks)
        .bind(item.cgst_rate)
        .bind(item.sgst_rate)
        .bind(item.igst_rate)
        .bind(item.cgst_amount)
        .bind(item.sgst_amount)
        .bind(item.igst_amount)
        .bind(&item.hsn_sac_code)
        .bind(&item.gst_slab_id)
        .bind(item.resolved_gst_rate)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    let party_id = invoice.supplier_id;
    let purchase_return_account: String =
        sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '1004'")
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    let tax_account: String =
        sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '1005'")
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    let party_account: String = sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE id = ?")
        .bind(&party_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| format!("Party account not found: {}", e))?;

    // Cr Inventory/Purchase — base currency
    let product_net_subtotal = round2(
        processed_items
            .iter()
            .filter(|i| i.item_type != "service")
            .map(|i| round2(i.net_amount * fx))
            .sum::<f64>(),
    );
    let service_net_subtotal = round2(
        processed_items
            .iter()
            .filter(|i| i.item_type == "service")
            .map(|i| round2(i.net_amount * fx))
            .sum::<f64>(),
    );

    if product_net_subtotal > 0.0 {
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, 0, ?, 'Purchase Return (Goods returned)')",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&voucher_id)
        .bind(&purchase_return_account)
        .bind(product_net_subtotal)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    if service_net_subtotal > 0.0 {
        let svc_exp_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5011'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, 0, ?, 'Purchase Return (Service reversal)')",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&voucher_id)
        .bind(&svc_exp_acc)
        .bind(service_net_subtotal)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    if total_tax_bc > 0.0 {
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, 0, ?, 'Tax Reversal on Purchase Return')",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&voucher_id)
        .bind(&tax_account)
        .bind(total_tax_bc)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    if freight_charge_bc > 0.0 {
        let freight_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5012'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, 0, ?, 'Reversal of Freight Charge on Purchase Return')",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&voucher_id)
        .bind(&freight_acc)
        .bind(freight_charge_bc)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    if round_off_bc.abs() > 0.0001 {
        let round_off_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5013'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

        let (dr, cr) = if round_off_bc > 0.0 {
            (0.0, round_off_bc)
        } else {
            (round_off_bc.abs(), 0.0)
        };

        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, ?, ?, 'Round Off adjustment on Purchase Return')",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&voucher_id)
        .bind(&round_off_acc)
        .bind(dr)
        .bind(cr)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    // Dr Supplier — base currency
    sqlx::query(
        "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
         VALUES (?, ?, ?, ?, 0, 'Debit Note issued to Supplier')",
    )
    .bind(Uuid::now_v7().to_string())
    .bind(&voucher_id)
    .bind(&party_account)
    .bind(grand_total_bc)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    for item in &processed_items {
        if item.item_type == "service" {
            continue;
        } // skip services
        let base_qty = item.base_quantity;
        let rate_per_base = if base_qty > 0.0 {
            item.net_amount / base_qty
        } else {
            item.rate
        };
        let amount = item.net_amount;
        sqlx::query(
            "INSERT INTO stock_movements (id, voucher_id, product_id, movement_type, quantity, count, rate, amount, cost_rate, cost_amount)
             VALUES (?, ?, ?, 'OUT', ?, ?, ?, ?, ?, ?)",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&voucher_id)
        .bind(&item.product_id)
        .bind(base_qty)
        .bind(item.count)
        .bind(rate_per_base)
        .bind(amount)
        .bind(rate_per_base)
        .bind(amount)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(voucher_id)
}

#[tauri::command]
pub async fn update_purchase_return(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    invoice: CreatePurchaseReturn,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let company_state: Option<String> =
        sqlx::query_scalar("SELECT state FROM company_profile ORDER BY id DESC LIMIT 1")
            .fetch_optional(&mut *tx)
            .await
            .ok()
            .flatten();
    let party_state: Option<String> =
        sqlx::query_scalar("SELECT state FROM chart_of_accounts WHERE id = ?")
            .bind(&invoice.supplier_id)
            .fetch_optional(&mut *tx)
            .await
            .ok()
            .flatten();
    let is_inter_state = crate::commands::tax_utils::is_inter_state(
        company_state.as_deref(),
        party_state.as_deref(),
    );
    let tax_inclusive = invoice.tax_inclusive.unwrap_or(false);
    let gst_disabled_by_voucher = invoice.gst_disabled.unwrap_or(false);
    let gst_enabled_globally: bool = sqlx::query_scalar::<_, String>(
        "SELECT setting_value FROM app_settings WHERE setting_key = 'gst_enabled'",
    )
    .fetch_optional(&mut *tx)
    .await
    .ok()
    .flatten()
    .map(|v| v == "true")
    .unwrap_or(false);
    let gst_disabled = gst_disabled_by_voucher || !gst_enabled_globally;

    let mut prepared_lines = Vec::new();
    for item in &invoice.items {
        let item_id = if item.item_type == "service" {
            item.service_id.as_deref().unwrap_or("")
        } else {
            item.product_id.as_deref().unwrap_or("")
        };
        prepared_lines.push(
            prepare_voucher_line(
                &mut tx,
                &pool,
                "purchase",
                &item.item_type,
                item_id,
                item.unit_id.as_deref(),
                item.description.clone(),
                item.initial_quantity,
                item.count,
                item.deduction_per_unit,
                item.rate,
                item.tax_rate,
                item.discount_percent,
                item.discount_amount,
                item.remarks.clone(),
                tax_inclusive,
                gst_disabled,
            )
            .await?,
        );
    }

    let (processed, discount_rate, discount_amount) = finalize_processed_items(
        prepared_lines,
        is_inter_state,
        invoice.discount_rate,
        invoice.discount_amount,
    );
    let processed_items = processed.items;
    let subtotal = processed.subtotal;
    let total_tax = processed.total_cgst + processed.total_sgst + processed.total_igst;
    let freight_charge_foreign = invoice.freight_charge.unwrap_or(0.0);
    let round_off_foreign = invoice.round_off.unwrap_or(0.0);
    let total_amount = subtotal - discount_amount;
    let grand_total = total_amount + total_tax + freight_charge_foreign + round_off_foreign;

    let exchange_rate = invoice.exchange_rate.unwrap_or(1.0).max(0.0001);
    let is_foreign_currency = invoice.currency_id.is_some() && exchange_rate != 1.0;
    let fx = if is_foreign_currency { exchange_rate } else { 1.0 };

    let grand_total_foreign = round2(grand_total);
    let subtotal_bc = if is_foreign_currency { round2(subtotal * exchange_rate) } else { round2(subtotal) };
    let discount_amount_bc = if is_foreign_currency { round2(discount_amount * exchange_rate) } else { round2(discount_amount) };
    let freight_charge_bc = if is_foreign_currency { round2(freight_charge_foreign * exchange_rate) } else { round2(freight_charge_foreign) };
    let round_off_bc = if is_foreign_currency { round2(round_off_foreign * exchange_rate) } else { round2(round_off_foreign) };
    let total_tax_bc = if is_foreign_currency { round2(total_tax * exchange_rate) } else { round2(total_tax) };
    let total_amount_bc = if is_foreign_currency { round2(total_amount * exchange_rate) } else { round2(total_amount) };
    let grand_total_bc = if is_foreign_currency { round2(grand_total * exchange_rate) } else { round2(grand_total) };

    sqlx::query(
        "UPDATE vouchers
         SET voucher_date = ?, party_id = ?, party_type = ?, reference = ?, subtotal = ?, discount_rate = ?, discount_amount = ?, tax_amount = ?, freight_charge = ?, round_off = ?, total_amount = ?, narration = ?, status = 'posted', tax_inclusive = ?, grand_total = ?, gst_disabled = ?, currency_id = ?, exchange_rate = ?, foreign_total = ?, updated_at = CURRENT_TIMESTAMP
         WHERE id = ? AND voucher_type = 'purchase_return'",
    )
    .bind(&invoice.voucher_date)
    .bind(&invoice.supplier_id)
    .bind(&invoice.party_type)
    .bind(&invoice.reference)
    .bind(subtotal_bc)
    .bind(discount_rate)
    .bind(discount_amount_bc)
    .bind(total_tax_bc)
    .bind(freight_charge_bc)
    .bind(round_off_bc)
    .bind(total_amount_bc)
    .bind(&invoice.narration)
    .bind(tax_inclusive as i64)
    .bind(grand_total_bc)
    .bind(gst_disabled as i64)
    .bind(&invoice.currency_id)
    .bind(exchange_rate)
    .bind(grand_total_foreign)
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    sqlx::query("DELETE FROM voucher_items WHERE voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    let mut existing_sm_ids = crate::db::take_existing_stock_movement_ids(&mut tx, &id).await?;
    sqlx::query("DELETE FROM stock_movements WHERE voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    for item in &processed_items {
        sqlx::query(
            "INSERT INTO voucher_items (id, voucher_id, item_type, product_id, service_id, description, initial_quantity, count, deduction_per_unit, final_quantity, unit_id, base_quantity, rate, amount, net_amount, tax_rate, tax_amount, discount_percent, discount_amount, invoice_discount_amount, remarks, cgst_rate, sgst_rate, igst_rate, cgst_amount, sgst_amount, igst_amount, hsn_sac_code, gst_slab_id, resolved_gst_rate)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&item.id)
        .bind(&id)
        .bind(&item.item_type)
        .bind(&item.product_id)
        .bind(&item.service_id)
        .bind(&item.description)
        .bind(item.initial_quantity)
        .bind(item.count)
        .bind(item.deduction_per_unit)
        .bind(item.final_quantity)
        .bind(&item.unit_id)
        .bind(item.base_quantity)
        .bind(item.rate)
        .bind(item.amount)
        .bind(item.net_amount)
        .bind(item.tax_rate)
        .bind(item.tax_amount)
        .bind(item.discount_percent)
        .bind(item.discount_amount)
        .bind(item.invoice_discount_amount)
        .bind(&item.remarks)
        .bind(item.cgst_rate)
        .bind(item.sgst_rate)
        .bind(item.igst_rate)
        .bind(item.cgst_amount)
        .bind(item.sgst_amount)
        .bind(item.igst_amount)
        .bind(&item.hsn_sac_code)
        .bind(&item.gst_slab_id)
        .bind(item.resolved_gst_rate)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    let purchase_return_account: String =
        sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '1004'")
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    let tax_account: String =
        sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '1005'")
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    let party_account: String = sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE id = ?")
        .bind(&invoice.supplier_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Cr Inventory/Purchase — base currency
    let product_net_subtotal = round2(
        processed_items
            .iter()
            .filter(|i| i.item_type != "service")
            .map(|i| round2(i.net_amount * fx))
            .sum::<f64>(),
    );
    let service_net_subtotal = round2(
        processed_items
            .iter()
            .filter(|i| i.item_type == "service")
            .map(|i| round2(i.net_amount * fx))
            .sum::<f64>(),
    );

    if product_net_subtotal > 0.0 {
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, 0, ?, 'Purchase Return (Goods returned)')",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&id)
        .bind(&purchase_return_account)
        .bind(product_net_subtotal)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    if service_net_subtotal > 0.0 {
        let svc_exp_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5011'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, 0, ?, 'Purchase Return (Service reversal)')",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&id)
        .bind(&svc_exp_acc)
        .bind(service_net_subtotal)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    if total_tax_bc > 0.0 {
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, 0, ?, 'Tax Reversal on Purchase Return')",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&id)
        .bind(&tax_account)
        .bind(total_tax_bc)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    if freight_charge_bc > 0.0 {
        let freight_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5012'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, 0, ?, 'Reversal of Freight Charge on Purchase Return')",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&id)
        .bind(&freight_acc)
        .bind(freight_charge_bc)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    // Dr Supplier — base currency
    sqlx::query(
        "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
         VALUES (?, ?, ?, ?, 0, 'Debit Note issued to Supplier')",
    )
    .bind(Uuid::now_v7().to_string())
    .bind(&id)
    .bind(&party_account)
    .bind(grand_total_bc)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    if round_off_bc.abs() > 0.0001 {
        let round_off_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5013'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

        let (dr, cr) = if round_off_bc > 0.0 {
            (0.0, round_off_bc)
        } else {
            (round_off_bc.abs(), 0.0)
        };

        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, ?, ?, 'Round Off adjustment on Purchase Return')",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&id)
        .bind(&round_off_acc)
        .bind(dr)
        .bind(cr)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    for item in &processed_items {
        if item.item_type == "service" {
            continue;
        } // Services have no stock
        let base_qty = item.base_quantity;
        let rate_per_base = if base_qty > 0.0 {
            item.net_amount / base_qty
        } else {
            item.rate
        };
        let amount = item.net_amount;
        let product_id = item.product_id.as_deref().unwrap_or("");
        let sm_id =
            crate::db::pop_or_new_stock_movement_id(&mut existing_sm_ids, product_id, "OUT");
        sqlx::query(
            "INSERT INTO stock_movements (id, voucher_id, product_id, movement_type, quantity, count, rate, amount, cost_rate, cost_amount)
             VALUES (?, ?, ?, 'OUT', ?, ?, ?, ?, ?, ?)",
        )
        .bind(&sm_id)
        .bind(&id)
        .bind(&item.product_id)
        .bind(base_qty)
        .bind(item.count)
        .bind(rate_per_base)
        .bind(amount)
        .bind(rate_per_base)
        .bind(amount)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn delete_purchase_return(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query("DELETE FROM stock_movements WHERE voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query("DELETE FROM voucher_items WHERE voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Handle voucher deletion sequence decrement and rename to free the unique constraint
    crate::voucher_seq::handle_voucher_deletion_in_tx(&mut tx, &id).await?;

    sqlx::query("UPDATE vouchers SET deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP WHERE id = ? AND voucher_type = 'purchase_return'")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(())
}
