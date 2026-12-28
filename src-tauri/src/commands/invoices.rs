use crate::company_db::DbRegistry;
use serde::{Deserialize, Serialize};
use sqlx::{Sqlite, SqlitePool, Transaction};
use std::sync::Arc;
use tauri::State;

use super::resolve_voucher_line_unit;
use super::sales_returns::{create_sales_return_in_tx, CreateSalesReturn, CreateSalesReturnItem};
use uuid::Uuid;

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

pub(crate) async fn get_product_purchase_cost_rate(
    tx: &mut Transaction<'_, Sqlite>,
    product_id: &str,
) -> Result<f64, String> {
    if product_id.trim().is_empty() {
        return Ok(0.0);
    }

    // Compute Weighted Average Cost (WAC) from actual purchase stock movements.
    // cost_amount and quantity on IN movements are already tax-exclusive and
    // discount-applied (set by prepare_voucher_line), so WAC is the true
    // per-unit cost irrespective of how products.purchase_rate is set.
    // Falls back to products.purchase_rate when no purchase history exists yet.
    let wac: Option<f64> = sqlx::query_scalar(
        "SELECT CASE
             WHEN SUM(sm.quantity) > 0 THEN SUM(sm.cost_amount) / SUM(sm.quantity)
             ELSE NULL
         END
         FROM stock_movements sm
         JOIN vouchers v ON sm.voucher_id = v.id
         WHERE sm.product_id = ?
           AND sm.movement_type = 'IN'
           AND v.voucher_type IN ('purchase_invoice', 'opening_stock', 'stock_journal')
           AND v.deleted_at IS NULL",
    )
    .bind(product_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| e.to_string())?
    .flatten();

    if let Some(w) = wac {
        if w > 0.0 {
            return Ok(w);
        }
    }

    // Fallback: use the product master purchase_rate (e.g. for new products
    // that have not yet had a purchase invoice recorded against them).
    sqlx::query_scalar::<_, f64>("SELECT COALESCE(purchase_rate, 0) FROM products WHERE id = ?")
        .bind(product_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|e| e.to_string())
        .map(|value| value.unwrap_or(0.0))
}


// ============= GST INVOICE HELPERS =============

#[derive(Debug)]
pub struct ProcessedVoucherItem {
    pub id: String,
    pub item_type: String, // "product" | "service"
    pub product_id: Option<String>,
    pub service_id: Option<String>,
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
    pub discount_percent: f64,
    pub discount_amount: f64,
    pub invoice_discount_amount: f64,
    pub tax_rate: f64,
    pub tax_amount: f64,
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
    // Margin Scheme fields
    pub is_margin_scheme: bool,
    pub purchase_cost: f64,
    pub margin_amount: f64,
}

pub struct ProcessedVoucher {
    pub items: Vec<ProcessedVoucherItem>,
    pub subtotal: f64,
    pub total_cgst: f64,
    pub total_sgst: f64,
    pub total_igst: f64,
}

// ============= PURCHASE INVOICE =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct PurchaseInvoice {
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
    pub created_by_name: Option<String>,
    pub tax_inclusive: i64,
    pub gst_disabled: i64,
    pub currency_id: Option<String>,
    pub exchange_rate: Option<f64>,
    pub foreign_total: Option<f64>,
    pub foreign_currency_code: Option<String>,
    pub foreign_currency_symbol: Option<String>,
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct PurchaseInvoiceItem {
    pub id: String,
    pub voucher_id: String,
    pub item_type: Option<String>,
    pub product_id: Option<String>,
    pub service_id: Option<String>,
    pub product_code: Option<String>,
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

#[derive(Clone, Debug)]
pub(crate) struct DiscountAllocationInput {
    net_before_invoice_discount: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedVoucherLine {
    pub(crate) id: Option<String>,
    item_type: String,
    product_id: Option<String>,
    service_id: Option<String>,
    description: Option<String>,
    initial_quantity: f64,
    count: i64,
    deduction_per_unit: f64,
    final_quantity: f64,
    unit_id: Option<String>,
    base_quantity: f64,
    rate: f64,
    original_amount: f64,
    net_before_invoice_discount: f64,
    discount_percent: f64,
    discount_amount: f64,
    remarks: Option<String>,
    hsn_sac_code: Option<String>,
    gst_slab_id: Option<String>,
    effective_rate: f64,
    // Margin Scheme — pub(crate) so sales_returns.rs can mutate them after prepare
    pub(crate) is_margin_scheme: bool,
    pub(crate) purchase_cost: f64,
}

pub(crate) fn normalize_invoice_discount(
    subtotal_before_invoice_discount: f64,
    discount_rate: Option<f64>,
    discount_amount: Option<f64>,
) -> (f64, f64) {
    let mut resolved_amount = discount_amount.unwrap_or(0.0);
    let mut resolved_rate = discount_rate.unwrap_or(0.0);

    if resolved_amount <= 0.0 && resolved_rate > 0.0 && subtotal_before_invoice_discount > 0.0 {
        resolved_amount = round2(subtotal_before_invoice_discount * (resolved_rate / 100.0));
    } else if resolved_amount > 0.0 && subtotal_before_invoice_discount > 0.0 {
        resolved_rate = round2((resolved_amount / subtotal_before_invoice_discount) * 100.0);
    }

    resolved_amount = round2(resolved_amount.min(subtotal_before_invoice_discount.max(0.0)));
    (resolved_rate, resolved_amount)
}

pub(crate) fn allocate_invoice_discount(
    lines: &[DiscountAllocationInput],
    total_invoice_discount: f64,
) -> Vec<f64> {
    if lines.is_empty() || total_invoice_discount <= 0.0 {
        return vec![0.0; lines.len()];
    }

    let subtotal: f64 = lines
        .iter()
        .map(|line| line.net_before_invoice_discount.max(0.0))
        .sum();
    if subtotal <= 0.0 {
        return vec![0.0; lines.len()];
    }

    let mut allocations = Vec::with_capacity(lines.len());
    let mut allocated = 0.0;

    for (index, line) in lines.iter().enumerate() {
        let line_base = line.net_before_invoice_discount.max(0.0);
        let allocation = if index == lines.len() - 1 {
            round2((total_invoice_discount - allocated).max(0.0))
        } else {
            round2(total_invoice_discount * (line_base / subtotal))
        };
        let capped = allocation.min(round2(line_base));
        allocations.push(capped);
        allocated = round2(allocated + capped);
    }

    allocations
}

pub(crate) async fn prepare_voucher_line(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    pool: &SqlitePool,
    unit_kind: &str,
    item_type: &str, // "product" | "service"
    item_id: &str,   // product_id or service_id depending on item_type
    unit_id: Option<&str>,
    description: Option<String>,
    initial_quantity: f64,
    count: i64,
    deduction_per_unit: f64,
    rate: f64,
    tax_rate: f64,
    discount_percent: Option<f64>,
    discount_amount: Option<f64>,
    remarks: Option<String>,
    tax_inclusive: bool,
    gst_disabled: bool,
) -> Result<PreparedVoucherLine, String> {
    let final_quantity = initial_quantity - (count as f64 * deduction_per_unit);

    // Unit resolution: services bypass product_unit_conversions (factor = 1.0)
    let (resolved_unit_id, base_quantity) = if item_type == "service" {
        (unit_id.unwrap_or("").to_string(), final_quantity)
    } else {
        let snap =
            resolve_voucher_line_unit(tx, item_id, unit_id, unit_kind, final_quantity).await?;
        (snap.unit_id.clone(), snap.base_quantity)
    };

    // HSN/SAC + GST slab: same column name on both tables
    let (hsn_sac_code, gst_slab_id): (Option<String>, Option<String>) = if item_type == "service" {
        sqlx::query_as("SELECT hsn_sac_code, gst_slab_id FROM services WHERE id = ?")
            .bind(item_id)
            .fetch_optional(&mut **tx)
            .await
            .unwrap_or(None)
            .unwrap_or((None, None))
    } else {
        sqlx::query_as("SELECT hsn_sac_code, gst_slab_id FROM products WHERE id = ?")
            .bind(item_id)
            .fetch_optional(&mut **tx)
            .await
            .unwrap_or(None)
            .unwrap_or((None, None))
    };

    let mut effective_rate = if gst_disabled { 0.0 } else { tax_rate };
    if !gst_disabled {
        if let Some(ref slab_id) = gst_slab_id {
            if let Some(slab) = crate::commands::tax_utils::get_slab(pool, slab_id).await {
                effective_rate = crate::commands::tax_utils::resolve_effective_rate(rate, &slab);
            }
        }
    }

    let gross_amount = round2(final_quantity * rate);
    let mut resolved_discount_percent = discount_percent.unwrap_or(0.0);
    let entered_discount_amount = if let Some(amt) = discount_amount.filter(|&a| a > 0.0) {
        round2(amt)
    } else if resolved_discount_percent > 0.0 {
        round2(gross_amount * (resolved_discount_percent / 100.0))
    } else {
        0.0
    };

    if resolved_discount_percent <= 0.0 && entered_discount_amount > 0.0 && gross_amount > 0.0 {
        resolved_discount_percent = round2((entered_discount_amount / gross_amount) * 100.0);
    }

    let (original_amount, net_before_invoice_discount, stored_discount_amount, stored_rate) =
        if tax_inclusive {
            let divisor = 1.0 + (effective_rate / 100.0);
            let original_taxable_amount = if divisor > 0.0 {
                round2(gross_amount / divisor)
            } else {
                round2(gross_amount)
            };
            let net_inclusive_amount = round2((gross_amount - entered_discount_amount).max(0.0));
            let taxable_after_item_discount = if divisor > 0.0 {
                round2(net_inclusive_amount / divisor)
            } else {
                round2(net_inclusive_amount)
            };
            let item_discount_taxable =
                round2((original_taxable_amount - taxable_after_item_discount).max(0.0));
            let stored_rate = if final_quantity.abs() > f64::EPSILON {
                round2(original_taxable_amount / final_quantity)
            } else {
                rate
            };
            (
                original_taxable_amount,
                taxable_after_item_discount,
                item_discount_taxable,
                stored_rate,
            )
        } else {
            let raw_discountable_amount = round2((gross_amount - entered_discount_amount).max(0.0));
            (
                gross_amount,
                raw_discountable_amount,
                round2((gross_amount - raw_discountable_amount).max(0.0)),
                rate,
            )
        };

    let (product_id, service_id) = if item_type == "service" {
        (None, Some(item_id.to_string()))
    } else {
        (Some(item_id.to_string()), None)
    };

    Ok(PreparedVoucherLine {
        item_type: item_type.to_string(),
        product_id,
        service_id,
        description,
        initial_quantity,
        count,
        deduction_per_unit,
        final_quantity,
        unit_id: Some(resolved_unit_id),
        base_quantity,
        rate: stored_rate,
        original_amount,
        net_before_invoice_discount,
        discount_percent: resolved_discount_percent,
        discount_amount: stored_discount_amount,
        remarks,
        hsn_sac_code,
        gst_slab_id,
        effective_rate,
        id: None,
        is_margin_scheme: false, // default; caller sets this from invoice-level flag
        purchase_cost: 0.0,      // default; caller sets this from item payload
    })
}

pub(crate) fn finalize_processed_items(
    prepared_lines: Vec<PreparedVoucherLine>,
    is_inter_state: bool,
    discount_rate: Option<f64>,
    discount_amount: Option<f64>,
) -> (ProcessedVoucher, f64, f64) {
    let subtotal_before_invoice_discount = round2(
        prepared_lines
            .iter()
            .map(|line| line.net_before_invoice_discount)
            .sum(),
    );
    let (resolved_discount_rate, resolved_discount_amount) = normalize_invoice_discount(
        subtotal_before_invoice_discount,
        discount_rate,
        discount_amount,
    );
    let allocations = allocate_invoice_discount(
        &prepared_lines
            .iter()
            .map(|line| DiscountAllocationInput {
                net_before_invoice_discount: line.net_before_invoice_discount,
            })
            .collect::<Vec<_>>(),
        resolved_discount_amount,
    );

    let mut items = Vec::with_capacity(prepared_lines.len());
    let mut seen_ids = std::collections::HashSet::new();
    let mut total_cgst = 0.0;
    let mut total_sgst = 0.0;
    let mut total_igst = 0.0;

    for (line, invoice_discount_amount) in prepared_lines.into_iter().zip(allocations.into_iter()) {
        // net_amount = amount after invoice discount (taxable base)
        let net_amount =
            round2((line.net_before_invoice_discount - invoice_discount_amount).max(0.0));

        let (split, margin_amount) = if line.is_margin_scheme && !line.gst_slab_id.is_none() {
            // Margin scheme: GST on (selling_price - purchase_cost) × qty
            if let Some(ref slab_id) = line.gst_slab_id {
                // We need a pool here but finalize is sync; purchase_cost and slab resolved by caller
                // Use pre-resolved effective_rate and calculate on margin
                let margin_per_unit = (line.rate - line.purchase_cost).max(0.0);
                let taxable_margin = round2(margin_per_unit * line.final_quantity);
                let gst = crate::commands::tax_utils::compute_split(
                    taxable_margin,
                    line.effective_rate,
                    is_inter_state,
                );
                let _ = slab_id; // suppress unused warning
                (gst, taxable_margin)
            } else {
                (crate::commands::tax_utils::compute_split(net_amount, line.effective_rate, is_inter_state), 0.0)
            }
        } else {
            let split = crate::commands::tax_utils::compute_split(
                net_amount,
                line.effective_rate,
                is_inter_state,
            );
            (split, 0.0)
        };

        total_cgst += split.cgst_amount;
        total_sgst += split.sgst_amount;
        total_igst += split.igst_amount;

        let line_id = line
            .id
            .filter(|s| !s.trim().is_empty() && s.trim().len() >= 30)
            .and_then(|s| {
                let clean = s.trim().to_string();
                if seen_ids.insert(clean.clone()) {
                    Some(clean)
                } else {
                    None
                }
            })
            .unwrap_or_else(|| {
                let new_id = Uuid::now_v7().to_string();
                seen_ids.insert(new_id.clone());
                new_id
            });

        items.push(ProcessedVoucherItem {
            id: line_id,
            item_type: line.item_type,
            product_id: line.product_id,
            service_id: line.service_id,
            description: line.description,
            initial_quantity: line.initial_quantity,
            count: line.count,
            deduction_per_unit: line.deduction_per_unit,
            final_quantity: line.final_quantity,
            unit_id: line.unit_id,
            base_quantity: line.base_quantity,
            rate: line.rate,
            amount: line.original_amount, // gross stored in amount
            net_amount,                   // net after invoice discount
            discount_percent: line.discount_percent,
            discount_amount: line.discount_amount,
            invoice_discount_amount,
            tax_rate: line.effective_rate,
            tax_amount: round2(split.cgst_amount + split.sgst_amount + split.igst_amount),
            remarks: line.remarks,
            cgst_rate: split.cgst_rate,
            sgst_rate: split.sgst_rate,
            igst_rate: split.igst_rate,
            cgst_amount: split.cgst_amount,
            sgst_amount: split.sgst_amount,
            igst_amount: split.igst_amount,
            hsn_sac_code: line.hsn_sac_code,
            gst_slab_id: line.gst_slab_id,
            resolved_gst_rate: line.effective_rate,
            is_margin_scheme: line.is_margin_scheme,
            purchase_cost: line.purchase_cost,
            margin_amount,
        });
    }

    (
        ProcessedVoucher {
            items,
            subtotal: subtotal_before_invoice_discount,
            total_cgst: round2(total_cgst),
            total_sgst: round2(total_sgst),
            total_igst: round2(total_igst),
        },
        resolved_discount_rate,
        resolved_discount_amount,
    )
}

#[derive(Deserialize, Clone)]
pub struct CreatePurchaseInvoiceItem {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default = "default_item_type")]
    pub item_type: String, // "product" | "service"
    pub product_id: Option<String>, // nullable — None for service lines
    pub service_id: Option<String>, // Some for service lines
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
    /// Sales rate to assign to the auto-created child product (master product lines only)
    pub sales_rate: Option<f64>,
    /// MRP to assign to the auto-created child product (master product lines only)
    pub mrp: Option<f64>,
}

fn default_item_type() -> String {
    "product".to_string()
}

#[derive(Deserialize)]
pub struct CreatePurchaseInvoice {
    #[serde(default)]
    pub voucher_no: Option<String>,
    /// Foreign currency ID for this invoice. None means base/domestic currency.
    #[serde(default)]
    pub currency_id: Option<String>,
    /// Exchange rate: 1 foreign unit = this many base currency units.
    /// Only used when currency_id is Some and differs from the company base currency.
    #[serde(default)]
    pub exchange_rate: Option<f64>,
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
    pub items: Vec<CreatePurchaseInvoiceItem>,
    pub user_id: Option<String>,
    pub tax_inclusive: Option<bool>,
    pub gst_disabled: Option<bool>,
}

#[tauri::command]
pub async fn get_purchase_invoices(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<PurchaseInvoice>, String> {
    let pool = registry.active_pool().await?;
    let invoices = sqlx::query_as::<_, PurchaseInvoice>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            v.party_id as supplier_id,
            coa.account_name as supplier_name,
            v.party_type,
            v.reference,
            v.total_amount,
            ROUND(COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0), 0), 2) as tax_amount,
            COALESCE(v.freight_charge, 0.0) as freight_charge,
            COALESCE(v.round_off, 0.0) as round_off,
            COALESCE(v.grand_total, ROUND(COALESCE(v.subtotal, v.total_amount, 0) - COALESCE(v.discount_amount, 0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0), 0) + COALESCE(v.freight_charge, 0.0) + COALESCE(v.round_off, 0.0), 2)) as grand_total,
            v.discount_rate,
            v.discount_amount,
            v.narration,
            v.status,
            v.created_at,
            v.deleted_at,
            u.full_name as created_by_name,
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
        LEFT JOIN users u ON v.created_by = u.id
        LEFT JOIN currencies cur ON v.currency_id = cur.id
        WHERE v.voucher_type = 'purchase_invoice' AND v.deleted_at IS NULL
        GROUP BY v.id
        ORDER BY v.voucher_date DESC, v.id DESC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(invoices)
}

#[tauri::command]
pub async fn get_purchase_invoice(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<PurchaseInvoice, String> {
    let pool = registry.active_pool().await?;
    let invoice = sqlx::query_as::<_, PurchaseInvoice>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            v.party_id as supplier_id,
            coa.account_name as supplier_name,
            v.party_type,
            v.reference,
            v.total_amount,
            ROUND(COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0), 0), 2) as tax_amount,
            COALESCE(v.freight_charge, 0.0) as freight_charge,
            COALESCE(v.round_off, 0.0) as round_off,
            COALESCE(v.grand_total, ROUND(COALESCE(v.subtotal, v.total_amount, 0) - COALESCE(v.discount_amount, 0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0), 0) + COALESCE(v.freight_charge, 0.0) + COALESCE(v.round_off, 0.0), 2)) as grand_total,
            v.discount_rate,
            v.discount_amount,
            v.narration,
            v.status,
            v.created_at,
            v.deleted_at,
            u.full_name as created_by_name,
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
        LEFT JOIN users u ON v.created_by = u.id
        LEFT JOIN currencies cur ON v.currency_id = cur.id
        WHERE v.id = ? AND v.voucher_type = 'purchase_invoice' AND v.deleted_at IS NULL
        GROUP BY v.id",
    )
    .bind(id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "Purchase invoice not found".to_string())?;

    Ok(invoice)
}

#[tauri::command]
pub async fn get_purchase_invoice_items(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_id: String,
) -> Result<Vec<PurchaseInvoiceItem>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, PurchaseInvoiceItem>(
        "SELECT vi.*,
                COALESCE(p.code, s.code) as product_code,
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

/// Internal version for use by other modules (e.g., templates.rs)
pub(crate) async fn get_purchase_invoice_with_pool(
    pool: &SqlitePool,
    id: &str,
) -> Result<PurchaseInvoice, String> {
    sqlx::query_as::<_, PurchaseInvoice>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            v.party_id as supplier_id,
            coa.account_name as supplier_name,
            v.party_type,
            v.reference,
            v.total_amount,
            ROUND(COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0), 0), 2) as tax_amount,
            COALESCE(v.freight_charge, 0.0) as freight_charge,
            COALESCE(v.round_off, 0.0) as round_off,
            COALESCE(v.grand_total, ROUND(COALESCE(v.subtotal, v.total_amount, 0) - COALESCE(v.discount_amount, 0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0), 0) + COALESCE(v.freight_charge, 0.0) + COALESCE(v.round_off, 0.0), 2)) as grand_total,
            v.discount_rate,
            v.discount_amount,
            v.narration,
            v.status,
            v.created_at,
            v.deleted_at,
            u.full_name as created_by_name,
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
        LEFT JOIN users u ON v.created_by = u.id
        LEFT JOIN currencies cur ON v.currency_id = cur.id
        WHERE v.id = ? AND v.voucher_type = 'purchase_invoice' AND v.deleted_at IS NULL
        GROUP BY v.id",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "Purchase invoice not found".to_string())
}

/// Internal version for use by other modules (e.g., templates.rs)
pub(crate) async fn get_purchase_invoice_items_with_pool(
    pool: &SqlitePool,
    voucher_id: &str,
) -> Result<Vec<PurchaseInvoiceItem>, String> {
    sqlx::query_as::<_, PurchaseInvoiceItem>(
        "SELECT vi.*,
                COALESCE(p.code, s.code) as product_code,
                COALESCE(p.name, s.name) as product_name
         FROM voucher_items vi
         LEFT JOIN products p ON vi.product_id = p.id
         LEFT JOIN services s ON vi.service_id = s.id
         WHERE vi.voucher_id = ?",
    )
    .bind(voucher_id)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_purchase_invoice(
    registry: State<'_, Arc<DbRegistry>>,
    invoice: CreatePurchaseInvoice,
) -> Result<String, String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    let voucher_no = match &invoice.voucher_no {
        Some(v) if !v.trim().is_empty() => {
            let custom_no = v.trim().to_string();
            crate::voucher_seq::sync_voucher_sequence_if_higher_in_tx(&mut tx, "purchase_invoice", &custom_no).await?;
            custom_no
        }
        _ => crate::voucher_seq::get_next_voucher_number_in_tx(&mut tx, "purchase_invoice").await?,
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
    let gst_enabled_for_voucher = crate::commands::tax_utils::is_gst_enabled_for_voucher(
        &mut tx,
        "purchase_invoice",
    )
    .await;
    let gst_disabled = gst_disabled_by_voucher || !gst_enabled_for_voucher;

    let mut prepared_lines = Vec::new();

    // ============= MASTER PRODUCT RESOLUTION =============
    // For each product line, check if the selected product is a master (is_master=1).
    // If so, automatically create a child batch product inside this transaction and
    // use the child's ID for all downstream processing (stock, journal, voucher items).
    let mut resolved_product_ids: Vec<Option<String>> = Vec::new();
    for item in &invoice.items {
        if item.item_type == "service" {
            resolved_product_ids.push(None);
            continue;
        }
        let product_id = item.product_id.as_deref().unwrap_or("");
        if product_id.is_empty() {
            resolved_product_ids.push(item.product_id.clone());
            continue;
        }
        let is_master: i64 =
            sqlx::query_scalar("SELECT COALESCE(is_master, 0) FROM products WHERE id = ?")
                .bind(product_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?
                .unwrap_or(0);

        if is_master == 1 {
            let child_id = crate::commands::products::create_child_product_in_tx(
                &mut tx,
                product_id,
                item.rate,
                item.sales_rate.unwrap_or(0.0),
                item.mrp.unwrap_or(0.0),
            )
            .await?;
            resolved_product_ids.push(Some(child_id));
        } else {
            resolved_product_ids.push(item.product_id.clone());
        }
    }

    for (i, item) in invoice.items.iter().enumerate() {
        let item_id = if item.item_type == "service" {
            item.service_id.as_deref().unwrap_or("")
        } else {
            resolved_product_ids[i].as_deref().unwrap_or("")
        };
        let mut line = prepare_voucher_line(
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
        .await?;
        line.id = item.id.clone();
        prepared_lines.push(line);
    }

    let (processed, discount_rate, discount_amount) = finalize_processed_items(
        prepared_lines,
        is_inter_state,
        invoice.discount_rate,
        invoice.discount_amount,
    );
    let processed_items = processed.items;
    let subtotal = processed.subtotal;
    let total_cgst = processed.total_cgst;
    let total_sgst = processed.total_sgst;
    let total_igst = processed.total_igst;

    let exchange_rate = invoice.exchange_rate.unwrap_or(1.0).max(0.0001);
    let is_foreign_currency = invoice.currency_id.is_some() && exchange_rate != 1.0;

    // Foreign currency amounts (as entered by user)
    let subtotal_foreign = subtotal;
    let discount_amount_foreign = discount_amount;
    let freight_charge_foreign = invoice.freight_charge.unwrap_or(0.0);
    let round_off_foreign = invoice.round_off.unwrap_or(0.0);
    let total_tax_foreign = round2(total_cgst + total_sgst + total_igst);
    let total_amount_foreign = round2(subtotal_foreign - discount_amount_foreign);
    let grand_total_foreign = round2(total_amount_foreign + total_tax_foreign + freight_charge_foreign + round_off_foreign);

    // Base currency amounts (converted)
    let subtotal = if is_foreign_currency { round2(subtotal_foreign * exchange_rate) } else { subtotal_foreign };
    let discount_amount = if is_foreign_currency { round2(discount_amount_foreign * exchange_rate) } else { discount_amount_foreign };
    let freight_charge = if is_foreign_currency { round2(freight_charge_foreign * exchange_rate) } else { freight_charge_foreign };
    let round_off = if is_foreign_currency { round2(round_off_foreign * exchange_rate) } else { round_off_foreign };
    let total_tax = if is_foreign_currency { round2(total_tax_foreign * exchange_rate) } else { total_tax_foreign };
    let total_amount = if is_foreign_currency { round2(total_amount_foreign * exchange_rate) } else { total_amount_foreign };
    let total_cgst = if is_foreign_currency { round2(total_cgst * exchange_rate) } else { total_cgst };
    let total_sgst = if is_foreign_currency { round2(total_sgst * exchange_rate) } else { total_sgst };
    let total_igst = if is_foreign_currency { round2(total_igst * exchange_rate) } else { total_igst };
    let grand_total = if is_foreign_currency { round2(grand_total_foreign * exchange_rate) } else { grand_total_foreign };

    let voucher_id = Uuid::now_v7().to_string();
    let _ = sqlx::query(
        "INSERT INTO vouchers (id, voucher_no, voucher_type, voucher_date, party_id, party_type, reference, subtotal, discount_rate, discount_amount, tax_amount, total_amount, narration, status, created_by, tax_inclusive, cgst_amount, sgst_amount, igst_amount, grand_total, gst_disabled, currency_id, exchange_rate, foreign_total, freight_charge, round_off)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'posted', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
    )
    .bind(&voucher_id).bind(&voucher_no).bind("purchase_invoice").bind(&invoice.voucher_date).bind(&invoice.supplier_id)
    .bind(&invoice.party_type).bind(&invoice.reference).bind(subtotal).bind(discount_rate)
    .bind(discount_amount).bind(total_tax).bind(total_amount).bind(&invoice.narration)
    .bind(&invoice.user_id).bind(tax_inclusive as i64).bind(total_cgst).bind(total_sgst).bind(total_igst).bind(grand_total)
    .bind(gst_disabled as i64).bind(&invoice.currency_id).bind(exchange_rate).bind(grand_total_foreign)
    .bind(freight_charge).bind(round_off)
    .execute(&mut *tx).await.map_err(|e| e.to_string())?;

    // Insert items
    for item in &processed_items {
        sqlx::query(
            "INSERT INTO voucher_items (id, voucher_id, item_type, product_id, service_id, description, initial_quantity, count, deduction_per_unit, final_quantity, unit_id, base_quantity, rate, amount, net_amount, tax_rate, tax_amount, discount_percent, discount_amount, invoice_discount_amount, remarks, cgst_rate, sgst_rate, igst_rate, cgst_amount, sgst_amount, igst_amount, hsn_sac_code, gst_slab_id, resolved_gst_rate)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        )
        .bind(&item.id).bind(&voucher_id).bind(&item.item_type).bind(&item.product_id).bind(&item.service_id)
        .bind(&item.description).bind(item.initial_quantity)
        .bind(item.count).bind(item.deduction_per_unit).bind(item.final_quantity).bind(&item.unit_id).bind(item.base_quantity)
        .bind(item.rate).bind(item.amount).bind(item.net_amount).bind(item.tax_rate).bind(item.tax_amount).bind(item.discount_percent).bind(item.discount_amount)
        .bind(item.invoice_discount_amount).bind(&item.remarks).bind(item.cgst_rate).bind(item.sgst_rate).bind(item.igst_rate).bind(item.cgst_amount).bind(item.sgst_amount)
        .bind(item.igst_amount).bind(&item.hsn_sac_code).bind(&item.gst_slab_id).bind(item.resolved_gst_rate)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    // ============= INSERT STOCK MOVEMENTS (IN) =============
    for item in &processed_items {
        if item.item_type == "service" {
            continue;
        } // Services have no stock
        let sm_id = Uuid::now_v7().to_string();
        let qty = item.base_quantity;
        let rate_per_base = if qty > 0.0 {
            item.net_amount / qty
        } else {
            item.rate
        };
        let amount = item.net_amount;
        sqlx::query(
            "INSERT INTO stock_movements (id, voucher_id, product_id, movement_type, quantity, count, rate, amount, cost_rate, cost_amount) VALUES (?, ?, ?, 'IN', ?, ?, ?, ?, ?, ?)"
        )
        .bind(&sm_id).bind(&voucher_id).bind(&item.product_id)
        .bind(qty).bind(item.count).bind(rate_per_base).bind(amount)
        .bind(rate_per_base).bind(amount)
        .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // ============= CREATE JOURNAL ENTRIES =============

    let party_id = invoice.supplier_id;

    // ============= JOURNAL: SPLIT BY ITEM TYPE =============
    // For foreign currency invoices, item amounts are in foreign currency;
    // multiply by exchange_rate to get base currency for GL posting.
    let fx = if is_foreign_currency { exchange_rate } else { 1.0 };
    let product_subtotal = round2(
        processed_items
            .iter()
            .filter(|i| i.item_type != "service")
            .map(|i| round2(i.net_amount * fx))
            .sum::<f64>(),
    );
    let service_subtotal = round2(
        processed_items
            .iter()
            .filter(|i| i.item_type == "service")
            .map(|i| round2(i.net_amount * fx))
            .sum::<f64>(),
    );

    // Group tax — convert to base currency
    let mut tax_ledgers: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for row in &processed_items {
        if row.tax_amount > 0.0 {
            let accounts = crate::commands::tax_utils::resolve_gst_account_names(
                row.resolved_gst_rate,
                is_inter_state,
                true,
            );
            if let Some(cgst_acc) = accounts.cgst_account {
                *tax_ledgers.entry(cgst_acc).or_insert(0.0) += round2(row.cgst_amount * fx);
            }
            if let Some(sgst_acc) = accounts.sgst_account {
                *tax_ledgers.entry(sgst_acc).or_insert(0.0) += round2(row.sgst_amount * fx);
            }
            if let Some(igst_acc) = accounts.igst_account {
                *tax_ledgers.entry(igst_acc).or_insert(0.0) += round2(row.igst_amount * fx);
            }
        }
    }

    // Party entry (Cr supplier) — grand_total already in base currency
    sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
        .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&party_id).bind(0.0).bind(grand_total)
        .execute(&mut *tx).await.map_err(|e| e.to_string())?;

    // Dr 1004 Inventory for product lines (base currency)
    if product_subtotal > 0.0 {
        let inventory_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '1004'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(inventory_acc).bind(product_subtotal).bind(0.0)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // Dr 5011 Service Expenses for service lines (base currency)
    if service_subtotal > 0.0 {
        let svc_exp_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5011'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(svc_exp_acc).bind(service_subtotal).bind(0.0)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // Tax entries (base currency)
    for (acc_name, amt) in tax_ledgers {
        if amt > 0.0 {
            let acc_id = crate::commands::tax_utils::ensure_gst_account_exists_in_tx(
                &mut tx, &acc_name, false,
            )
            .await?;
            sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
                .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(acc_id).bind(amt).bind(0.0)
                .execute(&mut *tx).await.map_err(|e| e.to_string())?;
        }
    }

    // Dr 5012 Freight Charges for purchase freight (base currency)
    if freight_charge > 0.0 {
        let freight_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5012'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(freight_acc).bind(freight_charge).bind(0.0)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // Dr/Cr 5013 Round Off for purchase round off (base currency)
    if round_off.abs() > 0.0001 {
        let round_off_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5013'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        if round_off > 0.0 {
            sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
                .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&round_off_acc).bind(round_off).bind(0.0)
                .execute(&mut *tx).await.map_err(|e| e.to_string())?;
        } else {
            sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
                .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&round_off_acc).bind(0.0).bind(round_off.abs())
                .execute(&mut *tx).await.map_err(|e| e.to_string())?;
        }
    }

    // Stamp foreign amounts on journal entries
    if is_foreign_currency {
        if let Some(ref cid) = invoice.currency_id {
            let _ = sqlx::query(
                "UPDATE journal_entries 
                 SET foreign_debit = CASE WHEN debit > 0 THEN ROUND(debit / ?, 6) ELSE 0 END,
                     foreign_credit = CASE WHEN credit > 0 THEN ROUND(credit / ?, 6) ELSE 0 END,
                     currency_id = ?,
                     exchange_rate = ?
                 WHERE voucher_id = ?"
            )
            .bind(exchange_rate).bind(exchange_rate).bind(cid).bind(exchange_rate).bind(&voucher_id)
            .execute(&mut *tx).await;
        }
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(voucher_id.to_string())
}

#[tauri::command]
pub async fn delete_purchase_invoice(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Get all payment/receipt vouchers created from this invoice
    let related_payment_ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM vouchers WHERE created_from_invoice_id = ?")
            .bind(&id)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;

    // Delete related data for each payment/receipt voucher created from this invoice
    for payment_id in &related_payment_ids {
        // Delete journal entries for the payment
        sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
            .bind(payment_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;

        // Delete voucher items for the payment
        sqlx::query("DELETE FROM voucher_items WHERE voucher_id = ?")
            .bind(payment_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;

        // Delete payment allocations where this payment voucher is involved
        sqlx::query("DELETE FROM payment_allocations WHERE payment_voucher_id = ?")
            .bind(payment_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;

        // Delete the payment voucher itself
        sqlx::query("DELETE FROM vouchers WHERE id = ?")
            .bind(payment_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    }

    // Delete related journal entries for the invoice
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

    // Delete related payment allocations for the invoice
    sqlx::query("DELETE FROM payment_allocations WHERE invoice_voucher_id = ?")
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

    // Handle voucher deletion sequence decrement and rename to free the unique constraint
    crate::voucher_seq::handle_voucher_deletion_in_tx(&mut tx, &id).await?;

    // Soft delete the voucher
    sqlx::query("UPDATE vouchers SET deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP WHERE id = ? AND voucher_type = 'purchase_invoice'")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn update_purchase_invoice(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    invoice: CreatePurchaseInvoice,
) -> Result<String, String> {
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
    let gst_enabled_for_voucher = crate::commands::tax_utils::is_gst_enabled_for_voucher(
        &mut tx,
        "purchase_invoice",
    )
    .await;
    let gst_disabled = gst_disabled_by_voucher || !gst_enabled_for_voucher;

    let mut prepared_lines = Vec::new();

    // ============= MASTER PRODUCT RESOLUTION (update path) =============
    let mut resolved_product_ids: Vec<Option<String>> = Vec::new();
    for item in &invoice.items {
        if item.item_type == "service" {
            resolved_product_ids.push(None);
            continue;
        }
        let product_id = item.product_id.as_deref().unwrap_or("");
        if product_id.is_empty() {
            resolved_product_ids.push(item.product_id.clone());
            continue;
        }
        let is_master: i64 =
            sqlx::query_scalar("SELECT COALESCE(is_master, 0) FROM products WHERE id = ?")
                .bind(product_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?
                .unwrap_or(0);

        if is_master == 1 {
            let child_id = crate::commands::products::create_child_product_in_tx(
                &mut tx,
                product_id,
                item.rate,
                item.sales_rate.unwrap_or(0.0),
                item.mrp.unwrap_or(0.0),
            )
            .await?;
            resolved_product_ids.push(Some(child_id));
        } else {
            resolved_product_ids.push(item.product_id.clone());
        }
    }

    for (i, item) in invoice.items.iter().enumerate() {
        let item_id = if item.item_type == "service" {
            item.service_id.as_deref().unwrap_or("")
        } else {
            resolved_product_ids[i].as_deref().unwrap_or("")
        };
        let mut line = prepare_voucher_line(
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
        .await?;
        line.id = item.id.clone();
        prepared_lines.push(line);
    }

    let (processed, discount_rate, discount_amount) = finalize_processed_items(
        prepared_lines,
        is_inter_state,
        invoice.discount_rate,
        invoice.discount_amount,
    );
    let processed_items = processed.items;
    let subtotal = processed.subtotal;
    let total_cgst = processed.total_cgst;
    let total_sgst = processed.total_sgst;
    let total_igst = processed.total_igst;

    let exchange_rate = invoice.exchange_rate.unwrap_or(1.0).max(0.0001);
    let is_foreign_currency = invoice.currency_id.is_some() && exchange_rate != 1.0;

    let subtotal_foreign = subtotal;
    let discount_amount_foreign = discount_amount;
    let freight_charge_foreign = invoice.freight_charge.unwrap_or(0.0);
    let round_off_foreign = invoice.round_off.unwrap_or(0.0);
    let total_tax_foreign = round2(total_cgst + total_sgst + total_igst);
    let total_amount_foreign = round2(subtotal_foreign - discount_amount_foreign);
    let grand_total_foreign = round2(total_amount_foreign + total_tax_foreign + freight_charge_foreign + round_off_foreign);

    let subtotal = if is_foreign_currency { round2(subtotal_foreign * exchange_rate) } else { subtotal_foreign };
    let discount_amount = if is_foreign_currency { round2(discount_amount_foreign * exchange_rate) } else { discount_amount_foreign };
    let freight_charge = if is_foreign_currency { round2(freight_charge_foreign * exchange_rate) } else { freight_charge_foreign };
    let round_off = if is_foreign_currency { round2(round_off_foreign * exchange_rate) } else { round_off_foreign };
    let total_tax = if is_foreign_currency { round2(total_tax_foreign * exchange_rate) } else { total_tax_foreign };
    let total_amount = if is_foreign_currency { round2(total_amount_foreign * exchange_rate) } else { total_amount_foreign };
    let total_cgst = if is_foreign_currency { round2(total_cgst * exchange_rate) } else { total_cgst };
    let total_sgst = if is_foreign_currency { round2(total_sgst * exchange_rate) } else { total_sgst };
    let total_igst = if is_foreign_currency { round2(total_igst * exchange_rate) } else { total_igst };
    let grand_total = if is_foreign_currency { round2(grand_total_foreign * exchange_rate) } else { grand_total_foreign };

    let voucher_id = id;
    let old_party_id: Option<String> = sqlx::query_scalar(
        "SELECT party_id FROM vouchers WHERE id = ? AND voucher_type = 'purchase_invoice'",
    )
    .bind(&voucher_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    let _ = sqlx::query(
        "UPDATE vouchers 
         SET voucher_date = ?, party_id = ?, party_type = ?, reference = ?, subtotal = ?, 
             discount_rate = ?, discount_amount = ?, tax_amount = ?, total_amount = ?, narration = ?,
             tax_inclusive = ?, cgst_amount = ?, sgst_amount = ?, igst_amount = ?, grand_total = ?, gst_disabled = ?,
             currency_id = ?, exchange_rate = ?, foreign_total = ?, freight_charge = ?, round_off = ?,
             updated_at = CURRENT_TIMESTAMP
         WHERE id = ?"
    )
    .bind(&invoice.voucher_date).bind(&invoice.supplier_id).bind(&invoice.party_type).bind(&invoice.reference)
    .bind(subtotal).bind(discount_rate).bind(discount_amount)
    .bind(total_tax).bind(total_amount).bind(&invoice.narration)
    .bind(tax_inclusive as i64).bind(total_cgst).bind(total_sgst).bind(total_igst)
    .bind(grand_total).bind(gst_disabled as i64)
    .bind(&invoice.currency_id).bind(exchange_rate).bind(grand_total_foreign)
    .bind(freight_charge).bind(round_off)
    .bind(&voucher_id)
    .execute(&mut *tx).await.map_err(|e| e.to_string())?;

    if let Some(old_id) = &old_party_id {
        if old_id != &invoice.supplier_id {
            let is_cash_or_bank: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM chart_of_accounts WHERE id = ? AND account_group IN ('Cash', 'Bank Account'))",
            )
            .bind(&invoice.supplier_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;

            if is_cash_or_bank {
                // Delete related quick payments
                let related_payment_ids: Vec<String> =
                    sqlx::query_scalar("SELECT id FROM vouchers WHERE created_from_invoice_id = ?")
                        .bind(&voucher_id)
                        .fetch_all(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                for payment_id in &related_payment_ids {
                    sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
                        .bind(payment_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                    sqlx::query("DELETE FROM voucher_items WHERE voucher_id = ?")
                        .bind(payment_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                    sqlx::query("DELETE FROM payment_allocations WHERE payment_voucher_id = ?")
                        .bind(payment_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                    sqlx::query("DELETE FROM vouchers WHERE id = ?")
                        .bind(payment_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;
                }
            } else {
                // Update linked vouchers' party_id and party_type
                sqlx::query(
                    "UPDATE vouchers SET party_id = ?, party_type = ? WHERE created_from_invoice_id = ?"
                )
                .bind(&invoice.supplier_id)
                .bind(&invoice.party_type)
                .bind(&voucher_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                // Update allocations' party_id and party_type
                sqlx::query(
                    "UPDATE payment_allocations SET party_id = ?, party_type = ? WHERE invoice_voucher_id = ?"
                )
                .bind(&invoice.supplier_id)
                .bind(&invoice.party_type)
                .bind(&voucher_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                // Update voucher items' ledger_id in linked vouchers
                sqlx::query(
                    "UPDATE voucher_items SET ledger_id = ? WHERE voucher_id IN (SELECT id FROM vouchers WHERE created_from_invoice_id = ?)"
                )
                .bind(&invoice.supplier_id)
                .bind(&voucher_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                // Update journal entries' account_id in linked vouchers
                sqlx::query(
                    "UPDATE journal_entries SET account_id = ? WHERE voucher_id IN (SELECT id FROM vouchers WHERE created_from_invoice_id = ?) AND account_id = ?"
                )
                .bind(&invoice.supplier_id)
                .bind(&voucher_id)
                .bind(old_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
            }
        }
    }

    // Recalculate invoice payment_status
    let is_cash_or_bank: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM chart_of_accounts WHERE id = ? AND account_group IN ('Cash', 'Bank Account'))",
    )
    .bind(&invoice.supplier_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let new_status = if is_cash_or_bank {
        "paid"
    } else {
        let total_allocated: f64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
        )
        .bind(&voucher_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        if (total_allocated - grand_total).abs() < 0.01 {
            "paid"
        } else if total_allocated > 0.0 {
            "partially_paid"
        } else {
            "unpaid"
        }
    };

    sqlx::query("UPDATE vouchers SET payment_status = ? WHERE id = ?")
        .bind(new_status)
        .bind(&voucher_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    sqlx::query("DELETE FROM voucher_items WHERE voucher_id = ?")
        .bind(&voucher_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Insert items
    for item in &processed_items {
        sqlx::query(
            "INSERT INTO voucher_items (id, voucher_id, item_type, product_id, service_id, description, initial_quantity, count, deduction_per_unit, final_quantity, unit_id, base_quantity, rate, amount, net_amount, tax_rate, tax_amount, discount_percent, discount_amount, invoice_discount_amount, remarks, cgst_rate, sgst_rate, igst_rate, cgst_amount, sgst_amount, igst_amount, hsn_sac_code, gst_slab_id, resolved_gst_rate)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        )
        .bind(&item.id).bind(&voucher_id).bind(&item.item_type).bind(&item.product_id).bind(&item.service_id)
        .bind(&item.description).bind(item.initial_quantity)
        .bind(item.count).bind(item.deduction_per_unit).bind(item.final_quantity).bind(&item.unit_id).bind(item.base_quantity)
        .bind(item.rate).bind(item.amount).bind(item.net_amount).bind(item.tax_rate).bind(item.tax_amount).bind(item.discount_percent).bind(item.discount_amount)
        .bind(item.invoice_discount_amount).bind(&item.remarks).bind(item.cgst_rate).bind(item.sgst_rate).bind(item.igst_rate).bind(item.cgst_amount).bind(item.sgst_amount)
        .bind(item.igst_amount).bind(&item.hsn_sac_code).bind(&item.gst_slab_id).bind(item.resolved_gst_rate)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    // ============= DELETE + REINSERT STOCK MOVEMENTS (IN) =============
    let mut existing_sm_ids =
        crate::db::take_existing_stock_movement_ids(&mut tx, &voucher_id).await?;
    sqlx::query("DELETE FROM stock_movements WHERE voucher_id = ?")
        .bind(&voucher_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    for item in &processed_items {
        if item.item_type == "service" {
            continue;
        } // Services have no stock
        let product_id = item.product_id.as_deref().unwrap_or("");
        let sm_id = crate::db::pop_or_new_stock_movement_id(&mut existing_sm_ids, product_id, "IN");
        let qty = item.base_quantity;
        let rate_per_base = if qty > 0.0 {
            item.net_amount / qty
        } else {
            item.rate
        };
        let amount = item.net_amount;
        sqlx::query(
            "INSERT INTO stock_movements (id, voucher_id, product_id, movement_type, quantity, count, rate, amount, cost_rate, cost_amount) VALUES (?, ?, ?, 'IN', ?, ?, ?, ?, ?, ?)"
        )
        .bind(&sm_id).bind(&voucher_id).bind(&item.product_id)
        .bind(qty).bind(item.count).bind(rate_per_base).bind(amount)
        .bind(rate_per_base).bind(amount)
        .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // ============= CREATE JOURNAL ENTRIES =============

    sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
        .bind(&voucher_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    let party_id = invoice.supplier_id;

    // ============= JOURNAL: SPLIT BY ITEM TYPE =============
    let fx = if is_foreign_currency { exchange_rate } else { 1.0 };
    let product_subtotal = round2(
        processed_items
            .iter()
            .filter(|i| i.item_type != "service")
            .map(|i| round2(i.net_amount * fx))
            .sum::<f64>(),
    );
    let service_subtotal = round2(
        processed_items
            .iter()
            .filter(|i| i.item_type == "service")
            .map(|i| round2(i.net_amount * fx))
            .sum::<f64>(),
    );

    // Group tax — base currency
    let mut tax_ledgers: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for row in &processed_items {
        if row.tax_amount > 0.0 {
            let accounts = crate::commands::tax_utils::resolve_gst_account_names(
                row.resolved_gst_rate,
                is_inter_state,
                true,
            );
            if let Some(cgst_acc) = accounts.cgst_account {
                *tax_ledgers.entry(cgst_acc).or_insert(0.0) += round2(row.cgst_amount * fx);
            }
            if let Some(sgst_acc) = accounts.sgst_account {
                *tax_ledgers.entry(sgst_acc).or_insert(0.0) += round2(row.sgst_amount * fx);
            }
            if let Some(igst_acc) = accounts.igst_account {
                *tax_ledgers.entry(igst_acc).or_insert(0.0) += round2(row.igst_amount * fx);
            }
        }
    }

    // Party entry (Cr supplier) — grand_total in base currency
    sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
        .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&party_id).bind(0.0).bind(grand_total)
        .execute(&mut *tx).await.map_err(|e| e.to_string())?;

    // Dr 1004 Inventory for product lines (base currency)
    if product_subtotal > 0.0 {
        let inventory_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '1004'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(inventory_acc).bind(product_subtotal).bind(0.0)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }
    if service_subtotal > 0.0 {
        let svc_exp_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5011'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(svc_exp_acc).bind(service_subtotal).bind(0.0)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    for (acc_name, amt) in tax_ledgers {
        if amt > 0.0 {
            let acc_id = crate::commands::tax_utils::ensure_gst_account_exists_in_tx(
                &mut tx, &acc_name, false,
            )
            .await?;
            sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
                .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(acc_id).bind(amt).bind(0.0)
                .execute(&mut *tx).await.map_err(|e| e.to_string())?;
        }
    }

    // Dr 5012 Freight Charges for purchase freight (base currency)
    if freight_charge > 0.0 {
        let freight_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5012'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(freight_acc).bind(freight_charge).bind(0.0)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // Dr/Cr 5013 Round Off for purchase round off (base currency)
    if round_off.abs() > 0.0001 {
        let round_off_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5013'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        if round_off > 0.0 {
            sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
                .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&round_off_acc).bind(round_off).bind(0.0)
                .execute(&mut *tx).await.map_err(|e| e.to_string())?;
        } else {
            sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
                .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&round_off_acc).bind(0.0).bind(round_off.abs())
                .execute(&mut *tx).await.map_err(|e| e.to_string())?;
        }
    }

    // Stamp foreign amounts on journal entries
    if is_foreign_currency {
        if let Some(ref cid) = invoice.currency_id {
            let _ = sqlx::query(
                "UPDATE journal_entries 
                 SET foreign_debit = CASE WHEN debit > 0 THEN ROUND(debit / ?, 6) ELSE 0 END,
                     foreign_credit = CASE WHEN credit > 0 THEN ROUND(credit / ?, 6) ELSE 0 END,
                     currency_id = ?,
                     exchange_rate = ?
                 WHERE voucher_id = ?"
            )
            .bind(exchange_rate).bind(exchange_rate).bind(cid).bind(exchange_rate).bind(&voucher_id)
            .execute(&mut *tx).await;
        }
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(voucher_id.to_string())
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct ShipToAddress {
    pub name: Option<String>,
    pub address_line_1: Option<String>,
    pub address_line_2: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub postal_code: Option<String>,
    pub gstin: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct ExportDetails {
    pub country_of_origin: Option<String>,
    pub country_of_destination: Option<String>,
    pub pre_carriage_by: Option<String>,
    pub place_of_receipt: Option<String>,
    pub port_of_loading: Option<String>,
    pub port_of_discharge: Option<String>,
    pub final_destination: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct PackingItemDetail {
    pub item_index: Option<usize>,
    pub product_id: Option<String>,
    pub package_no: Option<String>,
    pub package_size: Option<String>,
    pub units_per_carton: Option<String>,
    pub total_weight: Option<String>,
    pub net_weight: Option<String>,
}

// ============= SALES INVOICE =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct SalesInvoice {
    pub id: String,
    pub voucher_no: String,
    pub voucher_date: String,
    pub customer_id: String,
    pub customer_name: String,
    pub salesperson_id: Option<String>,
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
    pub created_by_name: Option<String>,
    pub tax_inclusive: i64,
    pub gst_disabled: i64,
    pub linked_return_id: Option<String>,
    pub is_margin_scheme_invoice: i64,
    pub metadata: Option<String>,
    pub currency_id: Option<String>,
    pub exchange_rate: Option<f64>,
    pub foreign_currency_code: Option<String>,
    pub foreign_currency_symbol: Option<String>,
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct SalesInvoiceItem {
    pub id: String,
    pub voucher_id: String,
    pub item_type: Option<String>,
    pub product_id: Option<String>,
    pub service_id: Option<String>,
    pub product_code: Option<String>,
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
    pub purchase_cost: f64,
    pub is_margin_scheme: i64,
    pub margin_amount: f64,
}

#[derive(Deserialize)]
pub struct CreateSalesInvoiceItem {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default = "default_item_type")]
    pub item_type: String, // "product" | "service"
    pub product_id: Option<String>, // nullable — None for service lines
    pub service_id: Option<String>, // Some for service lines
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
    /// Purchase cost per unit — used when the invoice is a Margin Scheme invoice.
    /// Auto-filled from WAC on the frontend; user can override.
    #[serde(default)]
    pub purchase_cost: f64,
}

#[derive(Deserialize)]
pub struct CreateSalesInvoice {
    #[serde(default)]
    pub voucher_no: Option<String>,
    /// Foreign currency ID for this invoice. None means base/domestic currency.
    #[serde(default)]
    pub currency_id: Option<String>,
    /// Exchange rate: 1 foreign unit = this many base currency units.
    /// Only used when currency_id is Some and differs from the company base currency.
    #[serde(default)]
    pub exchange_rate: Option<f64>,
    pub customer_id: String,
    pub salesperson_id: Option<String>,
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
    pub items: Vec<CreateSalesInvoiceItem>,
    pub user_id: Option<String>,
    pub tax_inclusive: Option<bool>,
    pub gst_disabled: Option<bool>,
    pub return_items: Option<Vec<CreateSalesReturnItem>>,
    /// When true, this invoice is under GST Margin Scheme (Rule 32(5) CGST Rules).
    /// All items on this invoice are treated as margin-scheme items.
    #[serde(default)]
    pub is_margin_scheme_invoice: bool,
    #[serde(default)]
    pub ship_to: Option<ShipToAddress>,
    #[serde(default)]
    pub export_details: Option<ExportDetails>,
    #[serde(default)]
    pub packing_details: Option<Vec<PackingItemDetail>>,
}

#[tauri::command]
pub async fn get_sales_invoices(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<SalesInvoice>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, SalesInvoice>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            v.party_id as customer_id,
            coa.account_name as customer_name,
            v.salesperson_id,
            v.party_type,
            v.reference,
            v.total_amount,
            ROUND(COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0), 0), 2) as tax_amount,
            COALESCE(v.freight_charge, 0.0) as freight_charge,
            COALESCE(v.round_off, 0.0) as round_off,
            COALESCE(v.grand_total, ROUND(COALESCE(v.subtotal, v.total_amount, 0) - COALESCE(v.discount_amount, 0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0), 0) + COALESCE(v.freight_charge, 0.0) + COALESCE(v.round_off, 0.0), 2)) as grand_total,
            v.discount_rate,
            v.discount_amount,
            v.narration,
            v.status,
            v.created_at,
            v.deleted_at,
            u.full_name as created_by_name,
            COALESCE(v.tax_inclusive, 0) as tax_inclusive,
            COALESCE(v.gst_disabled, 0) as gst_disabled,
            v.linked_return_id,
            COALESCE(v.is_margin_scheme_invoice, 0) as is_margin_scheme_invoice,
            v.metadata,
            v.currency_id,
            v.exchange_rate,
            cur.code as foreign_currency_code,
            cur.symbol as foreign_currency_symbol
         FROM vouchers v
         LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
         LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
         LEFT JOIN users u ON v.created_by = u.id
         LEFT JOIN currencies cur ON v.currency_id = cur.id
         WHERE v.voucher_type = 'sales_invoice' AND v.deleted_at IS NULL
         GROUP BY v.id
         ORDER BY v.voucher_date DESC, v.id DESC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_sales_invoice(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<SalesInvoice, String> {
    let pool = registry.active_pool().await?;
    get_sales_invoice_with_pool(&pool, &id).await
}

#[tauri::command]
pub async fn get_sales_invoice_items(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_id: String,
) -> Result<Vec<SalesInvoiceItem>, String> {
    let pool = registry.active_pool().await?;
    get_sales_invoice_items_with_pool(&pool, &voucher_id).await
}




/// Internal version for use by other modules (e.g., templates.rs)
pub(crate) async fn get_sales_invoice_with_pool(
    pool: &SqlitePool,
    id: &str,
) -> Result<SalesInvoice, String> {
    sqlx::query_as::<_, SalesInvoice>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            v.party_id as customer_id,
            coa.account_name as customer_name,
            v.salesperson_id,
            v.party_type,
            v.reference,
            v.total_amount,
            ROUND(COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0), 0), 2) as tax_amount,
            COALESCE(v.freight_charge, 0.0) as freight_charge,
            COALESCE(v.round_off, 0.0) as round_off,
            COALESCE(v.grand_total, ROUND(COALESCE(v.subtotal, v.total_amount, 0) - COALESCE(v.discount_amount, 0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0), 0) + COALESCE(v.freight_charge, 0.0) + COALESCE(v.round_off, 0.0), 2)) as grand_total,
            v.discount_rate,
            v.discount_amount,
            v.narration,
            v.status,
            v.created_at,
            v.deleted_at,
            u.full_name as created_by_name,
            COALESCE(v.tax_inclusive, 0) as tax_inclusive,
            COALESCE(v.gst_disabled, 0) as gst_disabled,
            v.linked_return_id,
            COALESCE(v.is_margin_scheme_invoice, 0) as is_margin_scheme_invoice,
            v.metadata,
            v.currency_id,
            v.exchange_rate,
            cur.code as foreign_currency_code,
            cur.symbol as foreign_currency_symbol
        FROM vouchers v
        LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
        LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
        LEFT JOIN users u ON v.created_by = u.id
        LEFT JOIN currencies cur ON v.currency_id = cur.id
        WHERE v.id = ? AND v.voucher_type IN ('sales_invoice', 'co_invoice') AND v.deleted_at IS NULL
        GROUP BY v.id",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "Sales invoice not found".to_string())
}

/// Internal version for use by other modules (e.g., templates.rs)
pub(crate) async fn get_sales_invoice_items_with_pool(
    pool: &SqlitePool,
    voucher_id: &str,
) -> Result<Vec<SalesInvoiceItem>, String> {
    sqlx::query_as::<_, SalesInvoiceItem>(
        "SELECT vi.*,
                COALESCE(p.code, s.code, '') as product_code,
                COALESCE(p.name, s.name, vi.description, '') as product_name
         FROM voucher_items vi
         LEFT JOIN products p ON vi.product_id = p.id
         LEFT JOIN services s ON vi.service_id = s.id
         WHERE vi.voucher_id = ?",
    )
    .bind(voucher_id)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())
}

async fn delete_linked_sales_return_hard_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    return_id: &str,
) -> Result<(), String> {
    sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
        .bind(return_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query("DELETE FROM stock_movements WHERE voucher_id = ?")
        .bind(return_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query("DELETE FROM voucher_items WHERE voucher_id = ?")
        .bind(return_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query("DELETE FROM vouchers WHERE id = ? AND voucher_type = 'sales_return'")
        .bind(return_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

async fn create_draft_return_for_sales_invoice_in_tx(
    pool: &SqlitePool,
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    sales_invoice_id: &str,
    sales_invoice_no: &str,
    invoice: &CreateSalesInvoice,
) -> Result<(), String> {
    let return_items = invoice.return_items.clone().unwrap_or_default();
    if return_items.is_empty() {
        return Ok(());
    }

    let existing_return_id: Option<String> = sqlx::query_scalar(
        "SELECT linked_return_id FROM vouchers WHERE id = ? AND voucher_type = 'sales_invoice'",
    )
    .bind(sales_invoice_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| e.to_string())?
    .flatten();

    if let Some(return_id) = existing_return_id.as_deref() {
        delete_linked_sales_return_hard_in_tx(tx, return_id).await?;
    }

    let sales_return = CreateSalesReturn {
        voucher_no: None,
        customer_id: invoice.customer_id.clone(),
        party_type: invoice.party_type.clone(),
        voucher_date: invoice.voucher_date.clone(),
        reference: Some(sales_invoice_no.to_string()),
        narration: Some(format!("Return against Sales Invoice {}", sales_invoice_no)),
        discount_rate: None,
        discount_amount: None,
        freight_charge: None,
        round_off: None,
        items: return_items,
        tax_inclusive: invoice.tax_inclusive,
        gst_disabled: invoice.gst_disabled,
        is_margin_scheme_invoice: invoice.is_margin_scheme_invoice,
        skip_linked_validation: Some(true),
        currency_id: invoice.currency_id.clone(),
        exchange_rate: invoice.exchange_rate,
    };
    let return_id = create_sales_return_in_tx(pool, tx, &sales_return).await?;

    sqlx::query("UPDATE vouchers SET linked_return_id = ? WHERE id = ?")
        .bind(return_id)
        .bind(sales_invoice_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn create_sales_invoice(
    registry: State<'_, Arc<DbRegistry>>,
    invoice: CreateSalesInvoice,
) -> Result<String, String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    let voucher_no = match &invoice.voucher_no {
        Some(v) if !v.trim().is_empty() => {
            let custom_no = v.trim().to_string();
            crate::voucher_seq::sync_voucher_sequence_if_higher_in_tx(&mut tx, "sales_invoice", &custom_no).await?;
            custom_no
        }
        _ => crate::voucher_seq::get_next_voucher_number_in_tx(&mut tx, "sales_invoice").await?,
    };

    let company_state: Option<String> =
        sqlx::query_scalar("SELECT state FROM company_profile ORDER BY id DESC LIMIT 1")
            .fetch_optional(&mut *tx)
            .await
            .ok()
            .flatten();
    let party_state: Option<String> =
        sqlx::query_scalar("SELECT state FROM chart_of_accounts WHERE id = ?")
            .bind(&invoice.customer_id)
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
    let gst_enabled_for_voucher = crate::commands::tax_utils::is_gst_enabled_for_voucher(
        &mut tx,
        "sales_invoice",
    )
    .await;
    let gst_disabled = gst_disabled_by_voucher || !gst_enabled_for_voucher;

    let exchange_rate = invoice.exchange_rate.unwrap_or(1.0).max(0.0001);
    let is_foreign_currency = invoice.currency_id.is_some() && exchange_rate != 1.0;

    let mut prepared_lines = Vec::new();
    for item in &invoice.items {
        let item_id = if item.item_type == "service" {
            item.service_id.as_deref().unwrap_or("")
        } else {
            item.product_id.as_deref().unwrap_or("")
        };
        let mut line = prepare_voucher_line(
            &mut tx,
            &pool,
            "sale",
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
        .await?;
        line.id = item.id.clone();
        // Apply margin scheme: set per-item purchase_cost (WAC fallback if not provided)
        if invoice.is_margin_scheme_invoice {
            line.is_margin_scheme = true;
            line.purchase_cost = if item.purchase_cost > 0.0 {
                item.purchase_cost
            } else if item.item_type != "service" {
                get_product_purchase_cost_rate(&mut tx, item_id).await.unwrap_or(0.0)
            } else {
                0.0
            };
        }
        prepared_lines.push(line);
    }

    let (processed, discount_rate, discount_amount) = finalize_processed_items(
        prepared_lines,
        is_inter_state,
        invoice.discount_rate,
        invoice.discount_amount,
    );
    let processed_items = processed.items;
    let subtotal = processed.subtotal;
    let total_cgst = processed.total_cgst;
    let total_sgst = processed.total_sgst;
    let total_igst = processed.total_igst;
    let total_amount = round2(subtotal - discount_amount);
    let total_tax = round2(total_cgst + total_sgst + total_igst);
    let freight_charge_foreign = invoice.freight_charge.unwrap_or(0.0);
    let round_off_foreign = invoice.round_off.unwrap_or(0.0);
    let grand_total = round2(total_amount + total_tax + freight_charge_foreign + round_off_foreign);
    let subtotal_foreign = subtotal;
    let discount_amount_foreign = discount_amount;
    let total_tax_foreign = total_tax;
    let total_amount_foreign = total_amount;
    let grand_total_foreign = grand_total;

    let subtotal = if is_foreign_currency { round2(subtotal_foreign * exchange_rate) } else { subtotal_foreign };
    let discount_amount = if is_foreign_currency { round2(discount_amount_foreign * exchange_rate) } else { discount_amount_foreign };
    let freight_charge = if is_foreign_currency { round2(freight_charge_foreign * exchange_rate) } else { freight_charge_foreign };
    let round_off = if is_foreign_currency { round2(round_off_foreign * exchange_rate) } else { round_off_foreign };
    let total_tax = if is_foreign_currency { round2(total_tax_foreign * exchange_rate) } else { total_tax_foreign };
    let total_amount = if is_foreign_currency { round2(total_amount_foreign * exchange_rate) } else { total_amount_foreign };
    let total_cgst = if is_foreign_currency { round2(total_cgst * exchange_rate) } else { total_cgst };
    let total_sgst = if is_foreign_currency { round2(total_sgst * exchange_rate) } else { total_sgst };
    let total_igst = if is_foreign_currency { round2(total_igst * exchange_rate) } else { total_igst };
    let grand_total = if is_foreign_currency { round2(grand_total_foreign * exchange_rate) } else { grand_total_foreign };

    let voucher_id = Uuid::now_v7().to_string();
    
    let metadata_obj = serde_json::json!({
        "ship_to": invoice.ship_to,
        "export_details": invoice.export_details,
        "packing_details": invoice.packing_details,
    });
    let metadata_json = metadata_obj.to_string();

    let _ = sqlx::query(
        "INSERT INTO vouchers (id, voucher_no, voucher_type, voucher_date, party_id, salesperson_id, party_type, reference, subtotal, discount_rate, discount_amount, tax_amount, total_amount, narration, status, created_by, tax_inclusive, cgst_amount, sgst_amount, igst_amount, grand_total, is_margin_scheme_invoice, metadata, currency_id, exchange_rate, foreign_total, gst_disabled, freight_charge, round_off)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'posted', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
    )
    .bind(&voucher_id).bind(&voucher_no).bind("sales_invoice").bind(&invoice.voucher_date).bind(&invoice.customer_id)
    .bind(&invoice.salesperson_id).bind(&invoice.party_type).bind(&invoice.reference).bind(subtotal).bind(discount_rate)
    .bind(discount_amount).bind(total_tax).bind(total_amount).bind(&invoice.narration)
    .bind(&invoice.user_id).bind(tax_inclusive as i64).bind(total_cgst).bind(total_sgst).bind(total_igst).bind(grand_total)
    .bind(invoice.is_margin_scheme_invoice as i64).bind(&metadata_json)
    .bind(&invoice.currency_id).bind(exchange_rate).bind(grand_total_foreign)
    .bind(gst_disabled as i64)
    .bind(freight_charge).bind(round_off)
    .execute(&mut *tx).await.map_err(|e| e.to_string())?;

    // Insert items
    for item in &processed_items {
        sqlx::query(
            "INSERT INTO voucher_items (id, voucher_id, item_type, product_id, service_id, description, initial_quantity, count, deduction_per_unit, final_quantity, unit_id, base_quantity, rate, amount, net_amount, tax_rate, tax_amount, discount_percent, discount_amount, invoice_discount_amount, remarks, cgst_rate, sgst_rate, igst_rate, cgst_amount, sgst_amount, igst_amount, hsn_sac_code, gst_slab_id, resolved_gst_rate, is_margin_scheme, purchase_cost, margin_amount)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        )
        .bind(&item.id).bind(&voucher_id).bind(&item.item_type).bind(&item.product_id).bind(&item.service_id)
        .bind(&item.description).bind(item.initial_quantity)
        .bind(item.count).bind(item.deduction_per_unit).bind(item.final_quantity).bind(&item.unit_id).bind(item.base_quantity)
        .bind(item.rate).bind(item.amount).bind(item.net_amount).bind(item.tax_rate).bind(item.tax_amount).bind(item.discount_percent).bind(item.discount_amount)
        .bind(item.invoice_discount_amount).bind(&item.remarks).bind(item.cgst_rate).bind(item.sgst_rate).bind(item.igst_rate).bind(item.cgst_amount).bind(item.sgst_amount)
        .bind(item.igst_amount).bind(&item.hsn_sac_code).bind(&item.gst_slab_id).bind(item.resolved_gst_rate)
        .bind(item.is_margin_scheme as i64).bind(item.purchase_cost).bind(item.margin_amount)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    // ============= INSERT STOCK MOVEMENTS (OUT) =============
    for item in &processed_items {
        if item.item_type == "service" {
            continue;
        } // Services have no stock
        let sm_id = Uuid::now_v7().to_string();
        let qty = item.base_quantity;
        let rate_per_base = if qty > 0.0 {
            item.net_amount / qty
        } else {
            item.rate
        };
        let amount = item.net_amount;
        let product_id = item.product_id.as_deref().unwrap_or("");
        let cost_rate = get_product_purchase_cost_rate(&mut tx, product_id).await?;
        let cost_amount = qty * cost_rate;
        sqlx::query(
            "INSERT INTO stock_movements (id, voucher_id, product_id, movement_type, quantity, count, rate, amount, cost_rate, cost_amount) VALUES (?, ?, ?, 'OUT', ?, ?, ?, ?, ?, ?)"
        )
        .bind(&sm_id).bind(&voucher_id).bind(&item.product_id)
        .bind(qty).bind(item.count).bind(rate_per_base).bind(amount)
        .bind(cost_rate).bind(cost_amount)
        .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // ============= CREATE JOURNAL ENTRIES =============

    let party_id = invoice.customer_id.clone();

    // ============= JOURNAL: SPLIT BY ITEM TYPE =============
    // Use pre-bill-discount net (net_amount + invoice_discount_amount) so that
    // Sales/Service is credited at the gross subtotal and the bill-level discount
    // is captured solely in the Discount Allowed (5007) debit entry.
    // For foreign currency invoices, amounts from processed_items are in foreign currency;
    // multiply by exchange_rate to convert to base currency for GL posting.
    let product_subtotal = round2(
        processed_items
            .iter()
            .filter(|i| i.item_type != "service")
            .map(|i| {
                let fc_amount = i.net_amount + i.invoice_discount_amount;
                if is_foreign_currency { round2(fc_amount * exchange_rate) } else { fc_amount }
            })
            .sum::<f64>(),
    );
    let service_subtotal = round2(
        processed_items
            .iter()
            .filter(|i| i.item_type == "service")
            .map(|i| {
                let fc_amount = i.net_amount + i.invoice_discount_amount;
                if is_foreign_currency { round2(fc_amount * exchange_rate) } else { fc_amount }
            })
            .sum::<f64>(),
    );

    // Group tax — convert to base currency for foreign currency invoices
    let mut tax_ledgers: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for row in &processed_items {
        if row.tax_amount > 0.0 {
            let accounts = crate::commands::tax_utils::resolve_gst_account_names(
                row.resolved_gst_rate,
                is_inter_state,
                false,
            );
            let fx = if is_foreign_currency { exchange_rate } else { 1.0 };
            if let Some(cgst_acc) = accounts.cgst_account {
                *tax_ledgers.entry(cgst_acc).or_insert(0.0) += round2(row.cgst_amount * fx);
            }
            if let Some(sgst_acc) = accounts.sgst_account {
                *tax_ledgers.entry(sgst_acc).or_insert(0.0) += round2(row.sgst_amount * fx);
            }
            if let Some(igst_acc) = accounts.igst_account {
                *tax_ledgers.entry(igst_acc).or_insert(0.0) += round2(row.igst_amount * fx);
            }
        }
    }

    // Party entry (Dr customer) — grand_total is already in base currency
    sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
        .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&party_id).bind(grand_total).bind(0.0)
        .execute(&mut *tx).await.map_err(|e| e.to_string())?;

    // Cr 4001 Sales for product lines (base currency)
    if product_subtotal > 0.0 {
        let sales_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '4001'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(sales_acc).bind(0.0).bind(product_subtotal)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // Cr 4002 Services for service lines (base currency)
    if service_subtotal > 0.0 {
        let svc_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '4002'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(svc_acc).bind(0.0).bind(service_subtotal)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // Discount entry (base currency — discount_amount already converted above)
    if discount_amount > 0.0 {
        let dis_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5007'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(dis_acc).bind(discount_amount).bind(0.0)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // Tax entries (base currency)
    for (acc_name, amt) in tax_ledgers {
        if amt > 0.0 {
            let acc_id = crate::commands::tax_utils::ensure_gst_account_exists_in_tx(
                &mut tx, &acc_name, true,
            )
            .await?;
            sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
                .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(acc_id).bind(0.0).bind(amt)
                .execute(&mut *tx).await.map_err(|e| e.to_string())?;
        }
    }

    // Cr 5012 Freight Charges for sales freight (base currency)
    if freight_charge > 0.0 {
        let freight_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5012'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(freight_acc).bind(0.0).bind(freight_charge)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // Cr/Dr 5013 Round Off for sales round off (base currency)
    if round_off.abs() > 0.0001 {
        let round_off_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5013'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        if round_off > 0.0 {
            sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
                .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&round_off_acc).bind(0.0).bind(round_off)
                .execute(&mut *tx).await.map_err(|e| e.to_string())?;
        } else {
            sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
                .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&round_off_acc).bind(round_off.abs()).bind(0.0)
                .execute(&mut *tx).await.map_err(|e| e.to_string())?;
        }
    }

    // ============= PERPETUAL INVENTORY: COGS & INVENTORY =============
    let total_cogs: f64 = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(cost_amount), 0.0) AS REAL) FROM stock_movements WHERE voucher_id = ? AND movement_type = 'OUT'"
    )
    .bind(&voucher_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    if total_cogs > 0.0 {
        let cogs_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5002'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        let inventory_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '1004'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

        // Dr 5002 Cost of Goods Sold
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration) VALUES (?, ?, ?, ?, 0, 'Cost of Goods Sold')")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&cogs_acc).bind(total_cogs)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;

        // Cr 1004 Inventory
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration) VALUES (?, ?, ?, 0, ?, 'Inventory reduction at cost')")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&inventory_acc).bind(total_cogs)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    if is_foreign_currency {
        if let Some(ref cid) = invoice.currency_id {
            let _ = sqlx::query(
                "UPDATE journal_entries 
                 SET foreign_debit = CASE WHEN debit > 0 THEN ROUND(debit / ?, 6) ELSE 0 END,
                     foreign_credit = CASE WHEN credit > 0 THEN ROUND(credit / ?, 6) ELSE 0 END,
                     currency_id = ?,
                     exchange_rate = ?
                 WHERE voucher_id = ?"
            )
            .bind(exchange_rate)
            .bind(exchange_rate)
            .bind(cid)
            .bind(exchange_rate)
            .bind(&voucher_id)
            .execute(&mut *tx)
            .await;
        }
    }

    create_draft_return_for_sales_invoice_in_tx(&pool, &mut tx, &voucher_id, &voucher_no, &invoice)
        .await?;

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(voucher_id.to_string())
}

#[tauri::command]
pub async fn delete_sales_invoice(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Get all payment/receipt vouchers created from this invoice
    let related_receipt_ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM vouchers WHERE created_from_invoice_id = ?")
            .bind(&id)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;

    // Delete related data for each payment/receipt voucher created from this invoice
    for receipt_id in &related_receipt_ids {
        // Delete journal entries for the receipt
        sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
            .bind(receipt_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;

        // Delete voucher items for the receipt
        sqlx::query("DELETE FROM voucher_items WHERE voucher_id = ?")
            .bind(receipt_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;

        // Delete payment allocations where this receipt voucher is involved
        sqlx::query("DELETE FROM payment_allocations WHERE payment_voucher_id = ?")
            .bind(receipt_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;

        // Delete the receipt voucher itself
        sqlx::query("DELETE FROM vouchers WHERE id = ?")
            .bind(receipt_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    }

    // Delete related journal entries for the invoice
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

    // Delete related payment allocations for the invoice
    sqlx::query("DELETE FROM payment_allocations WHERE invoice_voucher_id = ?")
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

    // Handle voucher deletion sequence decrement and rename to free the unique constraint
    crate::voucher_seq::handle_voucher_deletion_in_tx(&mut tx, &id).await?;

    // Soft delete the voucher
    sqlx::query("UPDATE vouchers SET deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP WHERE id = ? AND voucher_type = 'sales_invoice'")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn update_sales_invoice(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    invoice: CreateSalesInvoice,
) -> Result<String, String> {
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
            .bind(&invoice.customer_id)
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
    let gst_enabled_for_voucher = crate::commands::tax_utils::is_gst_enabled_for_voucher(
        &mut tx,
        "sales_invoice",
    )
    .await;
    let gst_disabled = gst_disabled_by_voucher || !gst_enabled_for_voucher;

    let mut prepared_lines = Vec::new();
    for item in &invoice.items {
        let item_id = if item.item_type == "service" {
            item.service_id.as_deref().unwrap_or("")
        } else {
            item.product_id.as_deref().unwrap_or("")
        };
        let mut line = prepare_voucher_line(
            &mut tx,
            &pool,
            "sale",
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
        .await?;
        line.id = item.id.clone();
        if invoice.is_margin_scheme_invoice {
            line.is_margin_scheme = true;
            line.purchase_cost = if item.purchase_cost > 0.0 {
                item.purchase_cost
            } else if item.item_type != "service" {
                get_product_purchase_cost_rate(&mut tx, item_id).await.unwrap_or(0.0)
            } else {
                0.0
            };
        }
        prepared_lines.push(line);
    }

    let (processed, discount_rate, discount_amount) = finalize_processed_items(
        prepared_lines,
        is_inter_state,
        invoice.discount_rate,
        invoice.discount_amount,
    );
    let processed_items = processed.items;
    let subtotal = processed.subtotal;
    let total_cgst = processed.total_cgst;
    let total_sgst = processed.total_sgst;
    let total_igst = processed.total_igst;
    let total_amount = round2(subtotal - discount_amount);
    let total_tax = round2(total_cgst + total_sgst + total_igst);
    let freight_charge_foreign = invoice.freight_charge.unwrap_or(0.0);
    let round_off_foreign = invoice.round_off.unwrap_or(0.0);
    let grand_total = round2(total_amount + total_tax + freight_charge_foreign + round_off_foreign);

    let exchange_rate = invoice.exchange_rate.unwrap_or(1.0).max(0.0001);
    let is_foreign_currency = invoice.currency_id.is_some() && exchange_rate != 1.0;

    let subtotal_foreign = subtotal;
    let discount_amount_foreign = discount_amount;
    let total_tax_foreign = total_tax;
    let total_amount_foreign = total_amount;
    let grand_total_foreign = grand_total;

    let subtotal = if is_foreign_currency { round2(subtotal_foreign * exchange_rate) } else { subtotal_foreign };
    let discount_amount = if is_foreign_currency { round2(discount_amount_foreign * exchange_rate) } else { discount_amount_foreign };
    let freight_charge = if is_foreign_currency { round2(freight_charge_foreign * exchange_rate) } else { freight_charge_foreign };
    let round_off = if is_foreign_currency { round2(round_off_foreign * exchange_rate) } else { round_off_foreign };
    let total_tax = if is_foreign_currency { round2(total_tax_foreign * exchange_rate) } else { total_tax_foreign };
    let total_amount = if is_foreign_currency { round2(total_amount_foreign * exchange_rate) } else { total_amount_foreign };
    let total_cgst = if is_foreign_currency { round2(total_cgst * exchange_rate) } else { total_cgst };
    let total_sgst = if is_foreign_currency { round2(total_sgst * exchange_rate) } else { total_sgst };
    let total_igst = if is_foreign_currency { round2(total_igst * exchange_rate) } else { total_igst };
    let grand_total = if is_foreign_currency { round2(grand_total_foreign * exchange_rate) } else { grand_total_foreign };

    let voucher_id = id;
    let (voucher_no, old_party_id): (String, Option<String>) = sqlx::query_as(
        "SELECT voucher_no, party_id FROM vouchers WHERE id = ? AND voucher_type = 'sales_invoice'",
    )
    .bind(&voucher_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    let metadata_obj = serde_json::json!({
        "ship_to": invoice.ship_to,
        "export_details": invoice.export_details,
        "packing_details": invoice.packing_details,
    });
    let metadata_json = metadata_obj.to_string();

    let _ = sqlx::query(
        "UPDATE vouchers 
         SET voucher_date = ?, party_id = ?, salesperson_id = ?, party_type = ?, reference = ?, subtotal = ?, 
             discount_rate = ?, discount_amount = ?, tax_amount = ?, total_amount = ?, narration = ?,
             tax_inclusive = ?, cgst_amount = ?, sgst_amount = ?, igst_amount = ?, grand_total = ?, metadata = ?,
             currency_id = ?, exchange_rate = ?, foreign_total = ?, is_margin_scheme_invoice = ?, gst_disabled = ?, freight_charge = ?, round_off = ?,
             updated_at = CURRENT_TIMESTAMP
         WHERE id = ?"
    )
    .bind(&invoice.voucher_date).bind(&invoice.customer_id).bind(&invoice.salesperson_id).bind(&invoice.party_type).bind(&invoice.reference)
    .bind(subtotal).bind(discount_rate).bind(discount_amount)
    .bind(total_tax).bind(total_amount).bind(&invoice.narration)
    .bind(tax_inclusive as i64).bind(total_cgst).bind(total_sgst).bind(total_igst)
    .bind(grand_total).bind(&metadata_json)
    .bind(&invoice.currency_id).bind(exchange_rate).bind(grand_total_foreign)
    .bind(invoice.is_margin_scheme_invoice as i64).bind(gst_disabled as i64)
    .bind(freight_charge).bind(round_off)
    .bind(&voucher_id)
    .execute(&mut *tx).await.map_err(|e| e.to_string())?;

    if let Some(old_id) = &old_party_id {
        if old_id != &invoice.customer_id {
            let is_cash_or_bank: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM chart_of_accounts WHERE id = ? AND account_group IN ('Cash', 'Bank Account'))",
            )
            .bind(&invoice.customer_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;

            if is_cash_or_bank {
                // Delete related quick payments
                let related_receipt_ids: Vec<String> =
                    sqlx::query_scalar("SELECT id FROM vouchers WHERE created_from_invoice_id = ?")
                        .bind(&voucher_id)
                        .fetch_all(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                for receipt_id in &related_receipt_ids {
                    sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
                        .bind(receipt_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                    sqlx::query("DELETE FROM voucher_items WHERE voucher_id = ?")
                        .bind(receipt_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                    sqlx::query("DELETE FROM payment_allocations WHERE payment_voucher_id = ?")
                        .bind(receipt_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                    sqlx::query("DELETE FROM vouchers WHERE id = ?")
                        .bind(receipt_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;
                }
            } else {
                // Update linked vouchers' party_id and party_type
                sqlx::query(
                    "UPDATE vouchers SET party_id = ?, party_type = ? WHERE created_from_invoice_id = ?"
                )
                .bind(&invoice.customer_id)
                .bind(&invoice.party_type)
                .bind(&voucher_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                // Update allocations' party_id and party_type
                sqlx::query(
                    "UPDATE payment_allocations SET party_id = ?, party_type = ? WHERE invoice_voucher_id = ?"
                )
                .bind(&invoice.customer_id)
                .bind(&invoice.party_type)
                .bind(&voucher_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                // Update voucher items' ledger_id in linked vouchers
                sqlx::query(
                    "UPDATE voucher_items SET ledger_id = ? WHERE voucher_id IN (SELECT id FROM vouchers WHERE created_from_invoice_id = ?)"
                )
                .bind(&invoice.customer_id)
                .bind(&voucher_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                // Update journal entries' account_id in linked vouchers
                sqlx::query(
                    "UPDATE journal_entries SET account_id = ? WHERE voucher_id IN (SELECT id FROM vouchers WHERE created_from_invoice_id = ?) AND account_id = ?"
                )
                .bind(&invoice.customer_id)
                .bind(&voucher_id)
                .bind(old_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
            }
        }
    }

    // Recalculate invoice payment_status
    let is_cash_or_bank: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM chart_of_accounts WHERE id = ? AND account_group IN ('Cash', 'Bank Account'))",
    )
    .bind(&invoice.customer_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let new_status = if is_cash_or_bank {
        "paid"
    } else {
        let total_allocated: f64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
        )
        .bind(&voucher_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        if (total_allocated - grand_total).abs() < 0.01 {
            "paid"
        } else if total_allocated > 0.0 {
            "partially_paid"
        } else {
            "unpaid"
        }
    };

    sqlx::query("UPDATE vouchers SET payment_status = ? WHERE id = ?")
        .bind(new_status)
        .bind(&voucher_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    sqlx::query("DELETE FROM voucher_items WHERE voucher_id = ?")
        .bind(&voucher_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Insert items
    for item in &processed_items {
        sqlx::query(
            "INSERT INTO voucher_items (id, voucher_id, item_type, product_id, service_id, description, initial_quantity, count, deduction_per_unit, final_quantity, unit_id, base_quantity, rate, amount, net_amount, tax_rate, tax_amount, discount_percent, discount_amount, invoice_discount_amount, remarks, cgst_rate, sgst_rate, igst_rate, cgst_amount, sgst_amount, igst_amount, hsn_sac_code, gst_slab_id, resolved_gst_rate, is_margin_scheme, purchase_cost, margin_amount)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        )
        .bind(&item.id).bind(&voucher_id).bind(&item.item_type).bind(&item.product_id).bind(&item.service_id)
        .bind(&item.description).bind(item.initial_quantity)
        .bind(item.count).bind(item.deduction_per_unit).bind(item.final_quantity).bind(&item.unit_id).bind(item.base_quantity)
        .bind(item.rate).bind(item.amount).bind(item.net_amount).bind(item.tax_rate).bind(item.tax_amount).bind(item.discount_percent).bind(item.discount_amount)
        .bind(item.invoice_discount_amount).bind(&item.remarks).bind(item.cgst_rate).bind(item.sgst_rate).bind(item.igst_rate).bind(item.cgst_amount).bind(item.sgst_amount)
        .bind(item.igst_amount).bind(&item.hsn_sac_code).bind(&item.gst_slab_id).bind(item.resolved_gst_rate)
        .bind(item.is_margin_scheme as i64).bind(item.purchase_cost).bind(item.margin_amount)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    // ============= DELETE + REINSERT STOCK MOVEMENTS (OUT) =============
    let mut existing_sm_ids =
        crate::db::take_existing_stock_movement_ids(&mut tx, &voucher_id).await?;
    sqlx::query("DELETE FROM stock_movements WHERE voucher_id = ?")
        .bind(&voucher_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    for item in &processed_items {
        if item.item_type == "service" {
            continue;
        } // Services have no stock
        let qty = item.base_quantity;
        let rate_per_base = if qty > 0.0 {
            item.net_amount / qty
        } else {
            item.rate
        };
        let amount = item.net_amount;
        let product_id = item.product_id.as_deref().unwrap_or("");
        let sm_id =
            crate::db::pop_or_new_stock_movement_id(&mut existing_sm_ids, product_id, "OUT");
        let cost_rate = get_product_purchase_cost_rate(&mut tx, product_id).await?;
        let cost_amount = qty * cost_rate;
        sqlx::query(
            "INSERT INTO stock_movements (id, voucher_id, product_id, movement_type, quantity, count, rate, amount, cost_rate, cost_amount) VALUES (?, ?, ?, 'OUT', ?, ?, ?, ?, ?, ?)"
        )
        .bind(&sm_id).bind(&voucher_id).bind(&item.product_id)
        .bind(qty).bind(item.count).bind(rate_per_base).bind(amount)
        .bind(cost_rate).bind(cost_amount)
        .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // ============= CREATE JOURNAL ENTRIES =============

    sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
        .bind(&voucher_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    let party_id = invoice.customer_id.clone();

    // ============= JOURNAL: SPLIT BY ITEM TYPE =============
    // Use pre-bill-discount net (net_amount + invoice_discount_amount) so that
    // Sales/Service is credited at the gross subtotal and the bill-level discount
    // is captured solely in the Discount Allowed (5007) debit entry.
    // For foreign currency invoices, amounts from processed_items are in foreign currency;
    // multiply by exchange_rate to convert to base currency for GL posting.
    let product_subtotal = round2(
        processed_items
            .iter()
            .filter(|i| i.item_type != "service")
            .map(|i| {
                let fc_amount = i.net_amount + i.invoice_discount_amount;
                if is_foreign_currency { round2(fc_amount * exchange_rate) } else { fc_amount }
            })
            .sum::<f64>(),
    );
    let service_subtotal = round2(
        processed_items
            .iter()
            .filter(|i| i.item_type == "service")
            .map(|i| {
                let fc_amount = i.net_amount + i.invoice_discount_amount;
                if is_foreign_currency { round2(fc_amount * exchange_rate) } else { fc_amount }
            })
            .sum::<f64>(),
    );

    // Group tax — convert to base currency for foreign currency invoices
    let mut tax_ledgers: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for row in &processed_items {
        if row.tax_amount > 0.0 {
            let accounts = crate::commands::tax_utils::resolve_gst_account_names(
                row.resolved_gst_rate,
                is_inter_state,
                false,
            );
            let fx = if is_foreign_currency { exchange_rate } else { 1.0 };
            if let Some(cgst_acc) = accounts.cgst_account {
                *tax_ledgers.entry(cgst_acc).or_insert(0.0) += round2(row.cgst_amount * fx);
            }
            if let Some(sgst_acc) = accounts.sgst_account {
                *tax_ledgers.entry(sgst_acc).or_insert(0.0) += round2(row.sgst_amount * fx);
            }
            if let Some(igst_acc) = accounts.igst_account {
                *tax_ledgers.entry(igst_acc).or_insert(0.0) += round2(row.igst_amount * fx);
            }
        }
    }

    // Party entry (Dr customer) — grand_total is already in base currency
    sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
        .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&party_id).bind(grand_total).bind(0.0)
        .execute(&mut *tx).await.map_err(|e| e.to_string())?;

    // Cr 4001 Sales for product lines (base currency)
    if product_subtotal > 0.0 {
        let sales_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '4001'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(sales_acc).bind(0.0).bind(product_subtotal)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }
    // Cr 4002 Services for service lines (base currency)
    if service_subtotal > 0.0 {
        let svc_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '4002'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(svc_acc).bind(0.0).bind(service_subtotal)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // Discount entry (base currency — discount_amount already converted above)
    if discount_amount > 0.0 {
        let dis_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5007'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(dis_acc).bind(discount_amount).bind(0.0)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // Tax entries (base currency)
    for (acc_name, amt) in tax_ledgers {
        if amt > 0.0 {
            let acc_id = crate::commands::tax_utils::ensure_gst_account_exists_in_tx(
                &mut tx, &acc_name, true,
            )
            .await?;
            sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
                .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(acc_id).bind(0.0).bind(amt)
                .execute(&mut *tx).await.map_err(|e| e.to_string())?;
        }
    }

    // Cr 5012 Freight Charges for sales freight (base currency)
    if freight_charge > 0.0 {
        let freight_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5012'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(freight_acc).bind(0.0).bind(freight_charge)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // Cr/Dr 5013 Round Off for sales round off (base currency)
    if round_off.abs() > 0.0001 {
        let round_off_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5013'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        if round_off > 0.0 {
            sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
                .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&round_off_acc).bind(0.0).bind(round_off)
                .execute(&mut *tx).await.map_err(|e| e.to_string())?;
        } else {
            sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit) VALUES (?, ?, ?, ?, ?)")
                .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&round_off_acc).bind(round_off.abs()).bind(0.0)
                .execute(&mut *tx).await.map_err(|e| e.to_string())?;
        }
    }

    // ============= PERPETUAL INVENTORY: COGS & INVENTORY =============
    let total_cogs: f64 = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(cost_amount), 0.0) AS REAL) FROM stock_movements WHERE voucher_id = ? AND movement_type = 'OUT'"
    )
    .bind(&voucher_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    if total_cogs > 0.0 {
        let cogs_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '5002'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        let inventory_acc: String =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '1004'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

        // Dr 5002 Cost of Goods Sold
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration) VALUES (?, ?, ?, ?, 0, 'Cost of Goods Sold')")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&cogs_acc).bind(total_cogs)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;

        // Cr 1004 Inventory
        sqlx::query("INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration) VALUES (?, ?, ?, 0, ?, 'Inventory reduction at cost')")
            .bind(Uuid::now_v7().to_string()).bind(&voucher_id).bind(&inventory_acc).bind(total_cogs)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    if is_foreign_currency {
        if let Some(ref cid) = invoice.currency_id {
            let _ = sqlx::query(
                "UPDATE journal_entries 
                 SET foreign_debit = CASE WHEN debit > 0 THEN ROUND(debit / ?, 6) ELSE 0 END,
                     foreign_credit = CASE WHEN credit > 0 THEN ROUND(credit / ?, 6) ELSE 0 END,
                     currency_id = ?,
                     exchange_rate = ?
                 WHERE voucher_id = ?"
            )
            .bind(exchange_rate)
            .bind(exchange_rate)
            .bind(cid)
            .bind(exchange_rate)
            .bind(&voucher_id)
            .execute(&mut *tx)
            .await;
        }
    }

    create_draft_return_for_sales_invoice_in_tx(&pool, &mut tx, &voucher_id, &voucher_no, &invoice)
        .await?;

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(voucher_id.to_string())
}

// ============= VOUCHER NAVIGATION =============

#[derive(Serialize, sqlx::FromRow)]
pub struct VoucherSummary {
    pub id: String,
    pub voucher_no: String,
    pub voucher_date: String,
    pub party_name: Option<String>,
    pub total_amount: f64,
    pub status: String,
    pub voucher_type: String,
    pub total_debit: Option<f64>,
    pub total_credit: Option<f64>,
    pub currency_id: Option<String>,
    pub exchange_rate: Option<f64>,
    pub foreign_total: Option<f64>,
    pub currency_code: Option<String>,
    pub currency_symbol: Option<String>,
}

#[tauri::command]
pub async fn list_vouchers(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_type: String,
    limit: i64,
    offset: i64,
    search_query: Option<String>,
) -> Result<Vec<VoucherSummary>, String> {
    let pool = registry.active_pool().await?;
    let mut query = String::from(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            CASE
                WHEN v.voucher_type IN ('payment', 'receipt') THEN (
                    SELECT CASE
                        WHEN COUNT(vi.id) = 1
                            THEN (SELECT coa2.account_name FROM chart_of_accounts coa2 WHERE coa2.id = (SELECT vi2.ledger_id FROM voucher_items vi2 WHERE vi2.voucher_id = v.id LIMIT 1))
                        WHEN COUNT(vi.id) > 1
                            THEN 'Multiple Parties'
                        ELSE COALESCE(coa.account_name, 'N/A')
                    END
                    FROM voucher_items vi WHERE vi.voucher_id = v.id
                )
                ELSE COALESCE(coa.account_name, CASE WHEN v.voucher_type = 'journal' THEN 'Journal Entry' WHEN v.voucher_type = 'opening_balance' THEN 'Opening Balance' WHEN v.voucher_type = 'opening_stock' THEN 'Opening Stock' WHEN v.voucher_type = 'stock_journal' THEN 'Stock Journal' WHEN v.voucher_type = 'stock_adjustment' THEN 'Stock Adjustment' ELSE 'N/A' END)
            END as party_name,
            ROUND(
                CASE
                    WHEN v.voucher_type IN ('sales_invoice', 'purchase_invoice', 'sales_return', 'purchase_return')
                        THEN COALESCE(v.subtotal, v.total_amount, 0.0) - COALESCE(v.discount_amount, 0.0) + COALESCE(v.tax_amount, 0.0)
                    ELSE COALESCE(NULLIF(v.grand_total, 0.0), v.total_amount, 0.0)
                END,
                2
            ) as total_amount,
            v.status,
            v.voucher_type,
            CASE 
                WHEN v.voucher_type = 'opening_balance' THEN 
                    (SELECT COALESCE(SUM(debit), 0.0) FROM journal_entries WHERE voucher_id = v.id AND account_id != (SELECT id FROM chart_of_accounts WHERE account_code = '3004' LIMIT 1))
                WHEN v.voucher_type = 'journal' THEN
                    (SELECT COALESCE(SUM(debit), 0.0) FROM journal_entries WHERE voucher_id = v.id)
                ELSE NULL
            END as total_debit,
            CASE 
                WHEN v.voucher_type = 'opening_balance' THEN 
                    (SELECT COALESCE(SUM(credit), 0.0) FROM journal_entries WHERE voucher_id = v.id AND account_id != (SELECT id FROM chart_of_accounts WHERE account_code = '3004' LIMIT 1))
                WHEN v.voucher_type = 'journal' THEN
                    (SELECT COALESCE(SUM(credit), 0.0) FROM journal_entries WHERE voucher_id = v.id)
                ELSE NULL
            END as total_credit,
            v.currency_id,
            v.exchange_rate,
            v.foreign_total,
            cur.code as currency_code,
            cur.symbol as currency_symbol
        FROM vouchers v
        LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
        LEFT JOIN currencies cur ON v.currency_id = cur.id
        WHERE v.voucher_type = ? AND v.deleted_at IS NULL ",
    );

    if let Some(search) = &search_query {
        if !search.is_empty() {
            query.push_str("AND (v.voucher_no LIKE ? OR party_name LIKE ?) ");
        }
    }

    query.push_str("ORDER BY v.voucher_date DESC, v.id DESC LIMIT ? OFFSET ?");

    let search_pattern = search_query
        .as_ref()
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", s));

    let mut q = sqlx::query_as::<_, VoucherSummary>(&query).bind(&voucher_type);

    if let Some(ref p) = search_pattern {
        q = q.bind(p).bind(p);
    }

    q = q.bind(limit).bind(offset);

    q.fetch_all(&pool).await.map_err(|e| e.to_string())
}

/// Returns the ID of the most recently created voucher for a given type.
/// Used in new-mode to enable the "go to last voucher" Previous button.
#[tauri::command]
pub async fn get_last_voucher_id(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_type: String,
) -> Result<Option<String>, String> {
    let pool = registry.active_pool().await?;
    // Use numeric-aware sort: split voucher_no into (non-digit prefix, integer suffix)
    // so that "A-100" sorts after "A-99" rather than before it (lexicographic bug fix).
    sqlx::query_scalar::<_, String>(
        "SELECT id FROM vouchers \
         WHERE voucher_type = ? AND deleted_at IS NULL \
         ORDER BY \
           RTRIM(voucher_no, '0123456789') ASC, \
           CAST(LTRIM(SUBSTR(voucher_no, LENGTH(RTRIM(voucher_no, '0123456789')) + 1), '0') AS INTEGER) DESC, \
           id DESC \
         LIMIT 1",
    )
    .bind(voucher_type)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_previous_voucher_id(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_type: String,
    current_id: String,
) -> Result<Option<String>, String> {
    let pool = registry.active_pool().await?;
    let current_no: Option<String> = sqlx::query_scalar(
        "SELECT voucher_no FROM vouchers WHERE id = ?"
    )
    .bind(&current_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    let current_no = match current_no {
        Some(no) => no,
        None => return Ok(None),
    };

    // Numeric-aware comparison: split voucher_no into (non-digit prefix, integer suffix)
    // so that "A-100" correctly comes after "A-99" (fixes lexicographic ordering bug).
    sqlx::query_scalar::<_, String>(
        "SELECT id FROM vouchers \
         WHERE voucher_type = ? \
           AND deleted_at IS NULL \
           AND ( \
             RTRIM(voucher_no, '0123456789') < RTRIM(?, '0123456789') \
             OR ( \
               RTRIM(voucher_no, '0123456789') = RTRIM(?, '0123456789') \
               AND CAST(LTRIM(SUBSTR(voucher_no, LENGTH(RTRIM(voucher_no, '0123456789')) + 1), '0') AS INTEGER) \
                 < CAST(LTRIM(SUBSTR(?, LENGTH(RTRIM(?, '0123456789')) + 1), '0') AS INTEGER) \
             ) \
             OR (voucher_no = ? AND id < ?) \
           ) \
         ORDER BY \
           RTRIM(voucher_no, '0123456789') DESC, \
           CAST(LTRIM(SUBSTR(voucher_no, LENGTH(RTRIM(voucher_no, '0123456789')) + 1), '0') AS INTEGER) DESC, \
           id DESC \
         LIMIT 1",
    )
    .bind(&voucher_type)
    .bind(&current_no)
    .bind(&current_no)
    .bind(&current_no)
    .bind(&current_no)
    .bind(&current_no)
    .bind(&current_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_next_voucher_id(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_type: String,
    current_id: String,
) -> Result<Option<String>, String> {
    let pool = registry.active_pool().await?;
    let current_no: Option<String> = sqlx::query_scalar(
        "SELECT voucher_no FROM vouchers WHERE id = ?"
    )
    .bind(&current_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    let current_no = match current_no {
        Some(no) => no,
        None => return Ok(None),
    };

    // Numeric-aware comparison: split voucher_no into (non-digit prefix, integer suffix)
    // so that "A-100" correctly comes after "A-99" (fixes lexicographic ordering bug).
    sqlx::query_scalar::<_, String>(
        "SELECT id FROM vouchers \
         WHERE voucher_type = ? \
           AND deleted_at IS NULL \
           AND ( \
             RTRIM(voucher_no, '0123456789') > RTRIM(?, '0123456789') \
             OR ( \
               RTRIM(voucher_no, '0123456789') = RTRIM(?, '0123456789') \
               AND CAST(LTRIM(SUBSTR(voucher_no, LENGTH(RTRIM(voucher_no, '0123456789')) + 1), '0') AS INTEGER) \
                 > CAST(LTRIM(SUBSTR(?, LENGTH(RTRIM(?, '0123456789')) + 1), '0') AS INTEGER) \
             ) \
             OR (voucher_no = ? AND id > ?) \
           ) \
         ORDER BY \
           RTRIM(voucher_no, '0123456789') ASC, \
           CAST(LTRIM(SUBSTR(voucher_no, LENGTH(RTRIM(voucher_no, '0123456789')) + 1), '0') AS INTEGER) ASC, \
           id ASC \
         LIMIT 1",
    )
    .bind(&voucher_type)
    .bind(&current_no)
    .bind(&current_no)
    .bind(&current_no)
    .bind(&current_no)
    .bind(&current_no)
    .bind(&current_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_voucher_by_id(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_type: String,
    id: String,
) -> Result<serde_json::Value, String> {
    let pool = registry.active_pool().await?;
    // Fetch generic voucher data
    let voucher = sqlx::query_as::<_, (String, String, String, Option<String>, Option<String>, f64, String, String, String, String)>(
        "SELECT id, voucher_no, voucher_date, reference, narration, total_amount, status, created_at, party_id, party_type FROM vouchers WHERE id = ? AND voucher_type = ? AND deleted_at IS NULL"
    )
    .bind(&id)
    .bind(&voucher_type)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    if let Some(v) = voucher {
        // Fetch items - basic info
        let items = sqlx::query_as::<_, (String, String, f64, f64, f64)>(
             "SELECT id, description, final_quantity, rate, amount FROM voucher_items WHERE voucher_id = ?"
        )
        .bind(&id)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

        Ok(serde_json::json!({
            "id": v.0,
            "voucher_no": v.1,
            "voucher_date": v.2,
            "reference": v.3,
            "narration": v.4,
            "total_amount": v.5,
            "status": v.6,
            "party_id": v.8,
            "party_type": v.9,
            "items": items.iter().map(|i| serde_json::json!({
                "id": i.0,
                "description": i.1,
                "quantity": i.2,
                "rate": i.3,
                "amount": i.4
            })).collect::<Vec<_>>()
        }))
    } else {
        Err("Voucher not found".to_string())
    }
}

// ============= WHATSAPP SEND =============

#[tauri::command]
pub async fn get_party_phone_for_voucher(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_id: String,
) -> Result<Option<String>, String> {
    let pool = registry.active_pool().await?;
    // Walk: vouchers.party_id → chart_of_accounts.party_id → customers.phone
    let phone = sqlx::query_scalar::<_, Option<String>>(
        r#"
        SELECT c.phone
        FROM vouchers v
        JOIN chart_of_accounts coa ON coa.id = v.party_id
        JOIN customers c ON c.id = coa.party_id
        WHERE v.id = ?
        LIMIT 1
        "#,
    )
    .bind(&voucher_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?
    .flatten();
    Ok(phone)
}

#[tauri::command]
pub async fn open_whatsapp_url(
    app: tauri::AppHandle,
    phone: String,
    message: String,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    // Percent-encode the message text
    let encoded = message
        .replace('%', "%25")
        .replace('&', "%26")
        .replace('+', "%2B")
        .replace('#', "%23")
        .replace(' ', "%20")
        .replace('\n', "%0A")
        .replace('\r', "")
        .replace('"', "%22")
        .replace('\'', "%27");

    // Use wa.me which is the universal WhatsApp link format.
    // It opens WhatsApp Desktop if installed, otherwise WhatsApp Web.
    // Phone must be in E.164 format without the '+' (e.g. 918086046399).
    let url = if phone.trim().is_empty() {
        // No phone: open WhatsApp for user to pick contact
        format!("https://api.whatsapp.com/send?text={}", encoded)
    } else {
        format!("https://wa.me/{}?text={}", phone.trim(), encoded)
    };

    app.opener()
        .open_url(&url, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn save_invoice_pdf(html: String, file_name: String) -> Result<String, String> {
    use std::process::Command;

    // Sanitise file name
    let safe_name: String = file_name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();

    // 1. Write HTML to a temp file
    let temp_dir = std::env::temp_dir();
    let temp_html = temp_dir.join(format!("kola_invoice_{}.html", safe_name));
    std::fs::write(&temp_html, &html).map_err(|e| e.to_string())?;

    // 2. Output PDF path in Downloads
    let downloads =
        dirs::download_dir().ok_or_else(|| "Could not find Downloads folder".to_string())?;
    let pdf_path = downloads.join(format!("Invoice_{}.pdf", safe_name));

    // 3. Find Edge (always present on Windows 10/11 — Tauri uses WebView2/Edge)
    let edge_candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ];
    let edge_exe = edge_candidates
        .iter()
        .find(|p| std::path::Path::new(p).exists())
        .copied()
        .ok_or_else(|| {
            "Microsoft Edge not found. Please install Microsoft Edge to enable PDF export."
                .to_string()
        })?;

    // 4. Build file:/// URL for the temp HTML (Edge requires forward slashes)
    let html_url = format!("file:///{}", temp_html.to_string_lossy().replace('\\', "/"));

    // 5. Run Edge headless — prints the page as PDF
    let _output = Command::new(edge_exe)
        .args([
            "--headless",
            "--disable-gpu",
            "--no-sandbox",
            "--run-all-compositor-stages-before-draw",
            &format!("--print-to-pdf={}", pdf_path.to_string_lossy()),
            "--no-pdf-header-footer",
            &html_url,
        ])
        .output()
        .map_err(|e| format!("Failed to launch Edge: {}", e))?;

    // Small safety margin for file flush
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;

    // 6. Clean up temp HTML
    let _ = std::fs::remove_file(&temp_html);

    if pdf_path.exists() {
        Ok(pdf_path.to_string_lossy().to_string())
    } else {
        Err("PDF generation failed. Try updating Microsoft Edge.".to_string())
    }
}

#[tauri::command]
pub async fn get_recent_ship_to_addresses(
    registry: State<'_, Arc<DbRegistry>>,
    party_id: String,
) -> Result<Vec<ShipToAddress>, String> {
    let pool = registry.active_pool().await?;
    let rows: Vec<(Option<String>,)> = sqlx::query_as(
        "SELECT metadata FROM vouchers 
         WHERE party_id = ? AND metadata IS NOT NULL AND deleted_at IS NULL
         ORDER BY voucher_date DESC, id DESC
         LIMIT 30",
    )
    .bind(&party_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    let mut results: Vec<ShipToAddress> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    for (meta_opt,) in rows {
        if let Some(meta_str) = meta_opt {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&meta_str) {
                if let Some(ship_to_val) = val.get("ship_to") {
                    if !ship_to_val.is_null() {
                        if let Ok(addr) = serde_json::from_value::<ShipToAddress>(ship_to_val.clone()) {
                            let name = addr.name.as_deref().unwrap_or("").trim();
                            let addr1 = addr.address_line_1.as_deref().unwrap_or("").trim();
                            if name.is_empty() && addr1.is_empty() {
                                continue;
                            }
                            let key = format!(
                                "{}:{}:{}:{}:{}",
                                name.to_lowercase(),
                                addr1.to_lowercase(),
                                addr.city.as_deref().unwrap_or("").trim().to_lowercase(),
                                addr.postal_code.as_deref().unwrap_or("").trim().to_lowercase(),
                                addr.gstin.as_deref().unwrap_or("").trim().to_lowercase()
                            );
                            if !seen.contains(&key) {
                                seen.insert(key);
                                results.push(addr);
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(results)
}

#[tauri::command]
pub async fn get_recent_export_details(
    registry: State<'_, Arc<DbRegistry>>,
    party_id: String,
) -> Result<Vec<ExportDetails>, String> {
    let pool = registry.active_pool().await?;
    let rows: Vec<(Option<String>,)> = sqlx::query_as(
        "SELECT metadata FROM vouchers 
         WHERE party_id = ? AND metadata IS NOT NULL AND deleted_at IS NULL
         ORDER BY voucher_date DESC, id DESC
         LIMIT 30",
    )
    .bind(&party_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    let mut results: Vec<ExportDetails> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    for (meta_opt,) in rows {
        if let Some(meta_str) = meta_opt {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&meta_str) {
                if let Some(exp_val) = val.get("export_details") {
                    if !exp_val.is_null() {
                        if let Ok(exp) = serde_json::from_value::<ExportDetails>(exp_val.clone()) {
                            let origin = exp.country_of_origin.as_deref().unwrap_or("").trim();
                            let dest = exp.country_of_destination.as_deref().unwrap_or("").trim();
                            let pre_c = exp.pre_carriage_by.as_deref().unwrap_or("").trim();
                            let place_r = exp.place_of_receipt.as_deref().unwrap_or("").trim();
                            let port_l = exp.port_of_loading.as_deref().unwrap_or("").trim();
                            let port_d = exp.port_of_discharge.as_deref().unwrap_or("").trim();
                            let final_d = exp.final_destination.as_deref().unwrap_or("").trim();

                            if origin.is_empty() && dest.is_empty() && port_l.is_empty() && port_d.is_empty() && pre_c.is_empty() {
                                continue;
                            }
                            let key = format!(
                                "{}:{}:{}:{}:{}:{}:{}",
                                origin.to_lowercase(),
                                dest.to_lowercase(),
                                pre_c.to_lowercase(),
                                place_r.to_lowercase(),
                                port_l.to_lowercase(),
                                port_d.to_lowercase(),
                                final_d.to_lowercase()
                            );
                            if !seen.contains(&key) {
                                seen.insert(key);
                                results.push(exp);
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(results)
}


