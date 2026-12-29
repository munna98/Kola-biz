use crate::company_db::DbRegistry;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::sync::Arc;
use tauri::State;
use uuid::Uuid;

use crate::voucher_seq::get_next_voucher_number;

// ============= PAYMENT COMMANDS =============

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct PaymentVoucher {
    pub id: String,
    pub voucher_no: String,
    pub voucher_date: String,
    pub account_id: String,
    pub account_name: String,
    pub payment_method: String,
    pub reference_number: Option<String>,
    pub total_amount: f64,
    pub tax_amount: f64,
    pub grand_total: f64,
    pub narration: Option<String>,
    pub status: String,
    pub created_at: String,
    pub deleted_at: Option<String>,
    pub created_from_invoice_id: Option<String>,
    pub created_by_name: Option<String>,
    pub currency_id: Option<String>,
    pub exchange_rate: Option<f64>,
    pub foreign_total: Option<f64>,
    pub currency_code: Option<String>,
    pub currency_symbol: Option<String>,
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct PaymentItem {
    pub id: String,
    pub voucher_id: String,
    pub description: String,
    pub amount: f64,
    pub tax_rate: f64,
    pub tax_amount: f64,
    pub remarks: Option<String>,
    pub ledger_id: Option<String>,
    pub product_id: Option<String>,
}

#[derive(Deserialize)]
pub struct AllocationData {
    pub invoice_id: String,
    pub amount: f64,
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct PendingInvoice {
    pub id: String,
    pub voucher_no: String,
    pub voucher_date: String,
    pub voucher_type: String,
    pub total_amount: f64,
    pub pending_amount: f64,
    pub narration: Option<String>,
    pub exchange_rate: Option<f64>,
    pub foreign_total: Option<f64>,
    pub foreign_pending_amount: Option<f64>,
}

#[derive(Deserialize)]
pub struct CreatePaymentItem {
    pub description: String,
    pub account_id: Option<String>,
    pub amount: f64,
    pub tax_rate: f64,
    pub remarks: Option<String>,
    pub allocations: Option<Vec<AllocationData>>,
    pub product_id: Option<String>,
}

#[derive(Deserialize)]
pub struct CreatePayment {
    pub currency_id: Option<String>,
    pub exchange_rate: Option<f64>,
    pub account_id: String,
    pub voucher_date: String,
    pub payment_method: String,
    pub reference_number: Option<String>,
    pub narration: Option<String>,
    pub items: Vec<CreatePaymentItem>,
    pub user_id: Option<String>,
}

#[tauri::command]
pub async fn create_payment(
    registry: State<'_, Arc<DbRegistry>>,
    payment: CreatePayment,
) -> Result<String, String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Generate voucher number
    let voucher_no = get_next_voucher_number(&pool, "payment").await?;

    // Calculate totals
    let mut total_amount = 0.0;
    let mut total_tax = 0.0;

    for item in &payment.items {
        total_amount += item.amount;
        total_tax += item.amount * (item.tax_rate / 100.0);
    }

    let grand_total = total_amount + total_tax;
    let voucher_id = Uuid::now_v7().to_string();

    let exchange_rate = payment.exchange_rate.unwrap_or(1.0).max(0.0001);
    let is_foreign_currency = payment.currency_id.is_some() && exchange_rate != 1.0;

    let foreign_total = grand_total;
    let total_amount = if is_foreign_currency { total_amount * exchange_rate } else { total_amount };
    let grand_total = if is_foreign_currency { grand_total * exchange_rate } else { grand_total };

    // Create voucher
    let _ = sqlx::query(
        "INSERT INTO vouchers (id, voucher_no, voucher_type, voucher_date, party_id, party_type, reference, total_amount, grand_total, metadata, narration, status, account_id, created_by, currency_id, exchange_rate, foreign_total)
         VALUES (?, ?, 'payment', ?, ?, 'account', ?, ?, ?, ?, ?, 'posted', ?, ?, ?, ?, ?)"
    )
    .bind(&voucher_id)
    .bind(&voucher_no)
    .bind(&payment.voucher_date)
    .bind(&payment.account_id)
    .bind(&payment.reference_number)
    .bind(total_amount)
    .bind(grand_total)
    .bind(&payment.payment_method)
    .bind(&payment.narration)
    .bind(&payment.account_id)
    .bind(&payment.user_id)
    .bind(&payment.currency_id)
    .bind(exchange_rate)
    .bind(foreign_total)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let update_cost_enabled: bool = sqlx::query_scalar::<_, String>(
        "SELECT setting_value FROM app_settings WHERE setting_key = 'update_payment_to_product_cost'",
    )
    .fetch_optional(&mut *tx)
    .await
    .ok()
    .flatten()
    .map(|v| v == "true" || v == "\"true\"")
    .unwrap_or(false);

    // Insert items
    for item in &payment.items {
        let tax_amount = item.amount * (item.tax_rate / 100.0);
        let item_id = Uuid::now_v7().to_string();

        sqlx::query(
            "INSERT INTO voucher_items (id, voucher_id, description, amount, tax_rate, tax_amount, remarks, initial_quantity, count, rate, ledger_id, product_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        )
        .bind(&item_id)
        .bind(&voucher_id)
        .bind(&item.description)
        .bind(item.amount)
        .bind(item.tax_rate)
        .bind(tax_amount)
        .bind(&item.remarks)
        .bind(1.0)
        .bind(1.0)
        .bind(item.amount)
        .bind(&item.account_id)
        .bind(&item.product_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        if update_cost_enabled {
            if let Some(prod_id) = &item.product_id {
                if !prod_id.trim().is_empty() {
                    sqlx::query(
                        "UPDATE products SET cost = COALESCE(cost, 0) + ? WHERE id = ?"
                    )
                    .bind(item.amount)
                    .bind(prod_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
                }
            }
        }

        // Insert Allocations
        if let Some(allocations) = &item.allocations {
            for alloc in allocations {
                let alloc_amount_inr = if is_foreign_currency { alloc.amount * exchange_rate } else { alloc.amount };
                let allocation_id = Uuid::now_v7().to_string();
                sqlx::query(
                    "INSERT INTO payment_allocations (id, payment_voucher_id, invoice_voucher_id, allocated_amount, allocation_date, remarks)
                     VALUES (?, ?, ?, ?, ?, '')"
                )
                .bind(&allocation_id)
                .bind(&voucher_id)
                .bind(&alloc.invoice_id)
                .bind(alloc_amount_inr)
                .bind(&payment.voucher_date)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                let invoice_rate: f64 = sqlx::query_scalar(
                    "SELECT COALESCE(exchange_rate, 1.0) FROM vouchers WHERE id = ?"
                )
                .bind(&alloc.invoice_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?
                .unwrap_or(1.0);

                let payment_rate = payment.exchange_rate.unwrap_or(1.0);
                if (payment_rate - invoice_rate).abs() > 0.0001 && payment.currency_id.is_some() {
                    let rate_diff = payment_rate - invoice_rate;
                    let forex_diff_inr = alloc.amount * rate_diff;
                    sqlx::query(
                        "UPDATE payment_allocations SET exchange_rate = ?, forex_difference = ? WHERE payment_voucher_id = ? AND invoice_voucher_id = ?"
                    )
                    .bind(payment_rate)
                    .bind(forex_diff_inr)
                    .bind(&voucher_id)
                    .bind(&alloc.invoice_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;

                    let party_acc_id = if let Some(acc_id) = &item.account_id {
                        Some(acc_id.clone())
                    } else {
                        sqlx::query_scalar(
                            "SELECT id FROM chart_of_accounts WHERE account_name = ? AND is_active = 1",
                        )
                        .bind(&item.description)
                        .fetch_optional(&mut *tx)
                        .await
                        .ok()
                        .flatten()
                    };

                    let forex_je_id1 = Uuid::now_v7().to_string();
                    let forex_je_id2 = Uuid::now_v7().to_string();

                    if rate_diff > 0.0 {
                        // Payment Rate > Invoice Rate = Forex Loss (We paid more INR)
                        sqlx::query(
                            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                             VALUES (?, ?, 'sys_forex_loss', ?, 0, 'Forex Exchange Loss')"
                        )
                        .bind(&forex_je_id1)
                        .bind(&voucher_id)
                        .bind(forex_diff_inr.abs())
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                        if let Some(ref party_id) = party_acc_id {
                            sqlx::query(
                                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                                 VALUES (?, ?, ?, 0, ?, 'Forex Loss Adjustment')"
                            )
                            .bind(&forex_je_id2)
                            .bind(&voucher_id)
                            .bind(party_id)
                            .bind(forex_diff_inr.abs())
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        }
                    } else {
                        // Payment Rate < Invoice Rate = Forex Gain (We paid less INR)
                        sqlx::query(
                            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                             VALUES (?, ?, 'sys_forex_gain', 0, ?, 'Forex Exchange Gain')"
                        )
                        .bind(&forex_je_id1)
                        .bind(&voucher_id)
                        .bind(forex_diff_inr.abs())
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                        if let Some(ref party_id) = party_acc_id {
                            sqlx::query(
                                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                                 VALUES (?, ?, ?, ?, 0, 'Forex Gain Adjustment')"
                            )
                            .bind(&forex_je_id2)
                            .bind(&voucher_id)
                            .bind(party_id)
                            .bind(forex_diff_inr.abs())
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        }
                    }
                }

                // Update invoice status
                let total_allocated: f64 = sqlx::query_scalar(
                    "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
                )
                .bind(&alloc.invoice_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                let invoice_total: f64 = sqlx::query_scalar(
                    "SELECT v.total_amount + COALESCE(SUM(vi.tax_amount), 0.0)
                     FROM vouchers v
                     LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
                     WHERE v.id = ?
                     GROUP BY v.id",
                )
                .bind(&alloc.invoice_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                let status = if (total_allocated - invoice_total).abs() < 0.01 {
                    "paid"
                } else if total_allocated > 0.0 {
                    "partially_paid"
                } else {
                    "unpaid"
                };

                sqlx::query("UPDATE vouchers SET payment_status = ? WHERE id = ?")
                    .bind(status)
                    .bind(&alloc.invoice_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
    }

    // Create journal entries
    let je_id_1 = Uuid::now_v7().to_string();
    let je_narration = payment.narration.clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Payment made".to_string());

    // Credit: Cash/Bank Account (the account user selected to pay from)
    sqlx::query(
        "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, is_manual, narration)
         VALUES (?, ?, ?, 0, ?, 0, ?)",
    )
    .bind(&je_id_1)
    .bind(&voucher_id)
    .bind(&payment.account_id)
    .bind(grand_total)
    .bind(&je_narration)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Debit: Each Payee/Ledger Account from items
    for item in &payment.items {
        // Look up the account
        let payee_account: Option<String> = if let Some(acc_id) = &item.account_id {
            Some(acc_id.clone())
        } else {
            sqlx::query_scalar(
                "SELECT id FROM chart_of_accounts WHERE account_name = ? AND is_active = 1",
            )
            .bind(&item.description)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| e.to_string())?
        };

        if let Some(payee_acc) = payee_account {
            let item_amount_inr = if is_foreign_currency { item.amount * exchange_rate } else { item.amount };
            let je_id_2 = Uuid::now_v7().to_string();
            sqlx::query(
                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, is_manual, narration)
                 VALUES (?, ?, ?, ?, 0, 0, ?)",
            )
            .bind(&je_id_2)
            .bind(&voucher_id)
            .bind(payee_acc)
            .bind(item_amount_inr)
            .bind(&je_narration)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
    }

    // Debit: Tax Account if applicable
    if total_tax > 0.0 {
        let tax_account: Option<String> =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '1005'")
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

        if let Some(tax_acc) = tax_account {
            let je_id_3 = Uuid::now_v7().to_string();
            sqlx::query(
                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, is_manual, narration)
                 VALUES (?, ?, ?, ?, 0, 0, 'Tax on payment')",
            )
            .bind(&je_id_3)
            .bind(&voucher_id)
            .bind(tax_acc)
            .bind(total_tax)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
    }

    // For foreign currency payments, stamp foreign_debit/foreign_credit/currency_id/exchange_rate
    // on all journal entries of this voucher.
    if is_foreign_currency {
        if let Some(ref cid) = payment.currency_id {
            let _ = sqlx::query(
                "UPDATE journal_entries
                 SET foreign_debit  = CASE WHEN debit  > 0 THEN ROUND(debit  / ?, 6) ELSE 0 END,
                     foreign_credit = CASE WHEN credit > 0 THEN ROUND(credit / ?, 6) ELSE 0 END,
                     currency_id    = ?,
                     exchange_rate  = ?
                 WHERE voucher_id = ?
                   AND account_id NOT IN ('sys_forex_gain', 'sys_forex_loss')
                   AND COALESCE(narration, '') NOT LIKE 'Forex %'"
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

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(voucher_id)
}

#[tauri::command]
pub async fn get_payments(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<PaymentVoucher>, String> {
    let pool = registry.active_pool().await?;
    let payments = sqlx::query_as::<_, PaymentVoucher>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            CASE 
                WHEN v.created_from_invoice_id IS NOT NULL THEN COALESCE(v.account_id, je.account_id)
                ELSE v.party_id
            END as account_id,
            CASE 
                WHEN v.created_from_invoice_id IS NOT NULL THEN coa_payment.account_name
                ELSE coa.account_name
            END as account_name,
            COALESCE(v.metadata, '') as payment_method,
            v.reference,
            v.total_amount,
            COALESCE(SUM(vi.tax_amount), 0.0) as tax_amount,
            v.grand_total,
            v.narration,
            v.status,
            v.created_at,
            v.deleted_at,
            v.created_from_invoice_id,
            u.full_name as created_by_name
        FROM vouchers v
        LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
        LEFT JOIN chart_of_accounts coa_payment ON coa_payment.id = (
            COALESCE(
                v.account_id,
                (SELECT account_id FROM journal_entries 
                WHERE voucher_id = v.id AND credit > 0 LIMIT 1)
            )
        )
        LEFT JOIN (
            SELECT voucher_id, account_id 
            FROM journal_entries 
            WHERE credit > 0
        ) je ON v.id = je.voucher_id
        LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
        LEFT JOIN users u ON v.created_by = u.id
        WHERE v.voucher_type = 'payment' AND v.deleted_at IS NULL
        GROUP BY v.id
        ORDER BY v.voucher_date DESC, v.id DESC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(payments)
}

#[tauri::command]
pub async fn get_payment(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<PaymentVoucher, String> {
    let pool = registry.active_pool().await?;
    let payment = sqlx::query_as::<_, PaymentVoucher>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            CASE 
                WHEN v.created_from_invoice_id IS NOT NULL THEN COALESCE(v.account_id, je.account_id)
                ELSE v.party_id
            END as account_id,
            CASE 
                WHEN v.created_from_invoice_id IS NOT NULL THEN coa_payment.account_name
                ELSE coa.account_name
            END as account_name,
            COALESCE(v.metadata, '') as payment_method,
            v.reference as reference_number,
            v.total_amount,
            COALESCE(SUM(vi.tax_amount), 0.0) as tax_amount,
            v.grand_total,
            v.narration,
            v.status,
            v.created_at,
            v.deleted_at,
            v.created_from_invoice_id,
            u.full_name as created_by_name,
            v.currency_id,
            v.exchange_rate,
            v.foreign_total,
            cur.code as currency_code,
            COALESCE(cur.symbol, cur.code) as currency_symbol
        FROM vouchers v
        LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
        LEFT JOIN chart_of_accounts coa_payment ON coa_payment.id = (
            COALESCE(
                v.account_id,
                (SELECT account_id FROM journal_entries 
                WHERE voucher_id = v.id AND credit > 0 LIMIT 1)
            )
        )
        LEFT JOIN (
            SELECT voucher_id, account_id 
            FROM journal_entries 
            WHERE credit > 0
        ) je ON v.id = je.voucher_id
        LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
        LEFT JOIN users u ON v.created_by = u.id
        LEFT JOIN currencies cur ON v.currency_id = cur.id
        WHERE v.id = ? AND v.voucher_type = 'payment' AND v.deleted_at IS NULL
        GROUP BY v.id",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(payment)
}

#[tauri::command]
pub async fn get_payment_items(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_id: String,
) -> Result<Vec<PaymentItem>, String> {
    let pool = registry.active_pool().await?;
    get_payment_items_with_pool(&pool, &voucher_id).await
}

/// Internal version for use by other modules (e.g., templates.rs)
pub(crate) async fn get_payment_items_with_pool(
    pool: &SqlitePool,
    voucher_id: &str,
) -> Result<Vec<PaymentItem>, String> {
    let items = sqlx::query_as::<_, PaymentItem>(
        "SELECT 
            vi.id,
            vi.voucher_id,
            CASE
                WHEN v.created_from_invoice_id IS NOT NULL THEN COALESCE(coa.account_name, NULLIF(vi.description, ''))
                ELSE COALESCE(NULLIF(vi.description, ''), coa.account_name)
            END as description,
            vi.amount,
            vi.tax_rate,
            vi.tax_amount,
            vi.remarks,
            vi.ledger_id,
            vi.product_id
        FROM voucher_items vi
        LEFT JOIN vouchers v ON vi.voucher_id = v.id
        LEFT JOIN chart_of_accounts coa ON vi.ledger_id = coa.id
        WHERE vi.voucher_id = ?",
    )
    .bind(voucher_id)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(items)
}

#[tauri::command]
pub async fn delete_payment(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Reverse product cost updates if setting is enabled
    let update_cost_enabled: bool = sqlx::query_scalar::<_, String>(
        "SELECT setting_value FROM app_settings WHERE setting_key = 'update_payment_to_product_cost'",
    )
    .fetch_optional(&mut *tx)
    .await
    .ok()
    .flatten()
    .map(|v| v == "true" || v == "\"true\"")
    .unwrap_or(false);

    if update_cost_enabled {
        let items_to_reverse: Vec<(Option<String>, f64)> = sqlx::query_as(
            "SELECT product_id, amount FROM voucher_items WHERE voucher_id = ? AND product_id IS NOT NULL AND product_id != ''"
        )
        .bind(&id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        for (prod_id, amount) in items_to_reverse {
            if let Some(p_id) = prod_id {
                sqlx::query(
                    "UPDATE products SET cost = COALESCE(cost, 0) - ? WHERE id = ?"
                )
                .bind(amount)
                .bind(p_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
            }
        }
    }

    // Get affected invoices before deleting allocations
    let affected_invoices: Vec<String> = sqlx::query_scalar(
        "SELECT invoice_voucher_id FROM payment_allocations WHERE payment_voucher_id = ?",
    )
    .bind(&id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Delete allocations
    sqlx::query("DELETE FROM payment_allocations WHERE payment_voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Handle voucher deletion sequence decrement and rename to free the unique constraint
    crate::voucher_seq::handle_voucher_deletion_in_tx(&mut tx, &id).await?;

    // Soft delete voucher
    sqlx::query("UPDATE vouchers SET deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP WHERE id = ? AND voucher_type = 'payment'")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Recalculate status for affected invoices
    for inv_id in affected_invoices {
        let total_allocated: f64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
        )
        .bind(&inv_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        let invoice_total: f64 = sqlx::query_scalar(
            "SELECT v.total_amount + COALESCE(SUM(vi.tax_amount), 0.0)
             FROM vouchers v
             LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
             WHERE v.id = ?
             GROUP BY v.id",
        )
        .bind(&inv_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        let status = if (total_allocated - invoice_total).abs() < 0.01 {
            "paid"
        } else if total_allocated > 0.0 {
            "partially_paid"
        } else {
            "unpaid"
        };

        sqlx::query("UPDATE vouchers SET payment_status = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
            .bind(status)
            .bind(&inv_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    }

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn update_payment(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    payment: CreatePayment,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // 1. Calculate totals
    let mut total_amount = 0.0;
    let mut total_tax = 0.0;

    for item in &payment.items {
        total_amount += item.amount;
        total_tax += item.amount * (item.tax_rate / 100.0);
    }
    let grand_total = total_amount + total_tax;
    let exchange_rate = payment.exchange_rate.unwrap_or(1.0).max(0.0001);
    let is_foreign_currency = payment.currency_id.is_some() && exchange_rate != 1.0;
    let foreign_total = grand_total;
    let total_amount = if is_foreign_currency { total_amount * exchange_rate } else { total_amount };
    let grand_total = if is_foreign_currency { grand_total * exchange_rate } else { grand_total };

    // 2. Update Voucher Master
    sqlx::query(
        "UPDATE vouchers SET 
            voucher_date = ?, 
            party_id = ?, 
            reference = ?, 
            total_amount = ?, 
            grand_total = ?,
            metadata = ?, 
            narration = ?,
            account_id = ?,
            currency_id = ?,
            exchange_rate = ?,
            foreign_total = ?,
            updated_at = CURRENT_TIMESTAMP
         WHERE id = ? AND voucher_type = 'payment'",
    )
    .bind(&payment.voucher_date)
    .bind(&payment.account_id)
    .bind(&payment.reference_number)
    .bind(total_amount)
    .bind(grand_total)
    .bind(&payment.payment_method)
    .bind(&payment.narration)
    .bind(&payment.account_id)
    .bind(&payment.currency_id)
    .bind(exchange_rate)
    .bind(foreign_total)
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // 3. Clear existing Allocations (Reverse effect on invoices)
    // We need to re-calculate status for invoices that were allocated
    let allocated_invoices: Vec<String> = sqlx::query_scalar(
        "SELECT invoice_voucher_id FROM payment_allocations WHERE payment_voucher_id = ?",
    )
    .bind(&id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    sqlx::query("DELETE FROM payment_allocations WHERE payment_voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Recalculate status for affected invoices (from old allocations)
    for inv_id in allocated_invoices {
        let total_allocated: f64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
        )
        .bind(&inv_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        let invoice_total: f64 = sqlx::query_scalar(
            "SELECT v.total_amount + COALESCE(SUM(vi.tax_amount), 0.0)
             FROM vouchers v
             LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
             WHERE v.id = ?
             GROUP BY v.id",
        )
        .bind(&inv_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        let status = if (total_allocated - invoice_total).abs() < 0.01 {
            "paid"
        } else if total_allocated > 0.0 {
            "partially_paid"
        } else {
            "unpaid"
        };

        sqlx::query("UPDATE vouchers SET payment_status = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
            .bind(status)
            .bind(&inv_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    }

    // Reverse old product cost updates if setting is enabled
    let update_cost_enabled: bool = sqlx::query_scalar::<_, String>(
        "SELECT setting_value FROM app_settings WHERE setting_key = 'update_payment_to_product_cost'",
    )
    .fetch_optional(&mut *tx)
    .await
    .ok()
    .flatten()
    .map(|v| v == "true" || v == "\"true\"")
    .unwrap_or(false);

    if update_cost_enabled {
        let items_to_reverse: Vec<(Option<String>, f64)> = sqlx::query_as(
            "SELECT product_id, amount FROM voucher_items WHERE voucher_id = ? AND product_id IS NOT NULL AND product_id != ''"
        )
        .bind(&id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        for (prod_id, amount) in items_to_reverse {
            if let Some(p_id) = prod_id {
                sqlx::query(
                    "UPDATE products SET cost = COALESCE(cost, 0) - ? WHERE id = ?"
                )
                .bind(amount)
                .bind(p_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
            }
        }
    }

    // 4. Delete existing Items and Journal Entries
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

    // 5. Insert New Items & Allocations
    for item in &payment.items {
        let tax_amount = item.amount * (item.tax_rate / 100.0);
        let item_id = Uuid::now_v7().to_string();

        sqlx::query(
            "INSERT INTO voucher_items (id, voucher_id, description, amount, tax_rate, tax_amount, remarks, initial_quantity, count, rate, ledger_id, product_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        )
        .bind(&item_id)
        .bind(&id)
        .bind(&item.description)
        .bind(item.amount)
        .bind(item.tax_rate)
        .bind(tax_amount)
        .bind(&item.remarks)
        .bind(1.0)
        .bind(1.0)
        .bind(item.amount)
        .bind(&item.account_id)
        .bind(&item.product_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        if update_cost_enabled {
            if let Some(prod_id) = &item.product_id {
                if !prod_id.trim().is_empty() {
                    sqlx::query(
                        "UPDATE products SET cost = COALESCE(cost, 0) + ? WHERE id = ?"
                    )
                    .bind(item.amount)
                    .bind(prod_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
                }
            }
        }

        // Insert Allocations
        if let Some(allocations) = &item.allocations {
            for alloc in allocations {
                let alloc_amount_inr = if is_foreign_currency { alloc.amount * exchange_rate } else { alloc.amount };
                let allocation_id = Uuid::now_v7().to_string();
                sqlx::query(
                    "INSERT INTO payment_allocations (id, payment_voucher_id, invoice_voucher_id, allocated_amount, allocation_date, remarks)
                     VALUES (?, ?, ?, ?, ?, '')"
                )
                .bind(&allocation_id)
                .bind(&id)
                .bind(&alloc.invoice_id)
                .bind(alloc_amount_inr)
                .bind(&payment.voucher_date)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                let invoice_rate: f64 = sqlx::query_scalar(
                    "SELECT COALESCE(exchange_rate, 1.0) FROM vouchers WHERE id = ?"
                )
                .bind(&alloc.invoice_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?
                .unwrap_or(1.0);

                let payment_rate = payment.exchange_rate.unwrap_or(1.0);
                if (payment_rate - invoice_rate).abs() > 0.0001 && payment.currency_id.is_some() {
                    let rate_diff = payment_rate - invoice_rate;
                    let forex_diff_inr = alloc.amount * rate_diff;
                    sqlx::query(
                        "UPDATE payment_allocations SET exchange_rate = ?, forex_difference = ? WHERE payment_voucher_id = ? AND invoice_voucher_id = ?"
                    )
                    .bind(payment_rate)
                    .bind(forex_diff_inr)
                    .bind(&id)
                    .bind(&alloc.invoice_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;

                    let party_acc_id = if let Some(acc_id) = &item.account_id {
                        Some(acc_id.clone())
                    } else {
                        sqlx::query_scalar(
                            "SELECT id FROM chart_of_accounts WHERE account_name = ? AND is_active = 1",
                        )
                        .bind(&item.description)
                        .fetch_optional(&mut *tx)
                        .await
                        .ok()
                        .flatten()
                    };

                    let forex_je_id1 = Uuid::now_v7().to_string();
                    let forex_je_id2 = Uuid::now_v7().to_string();

                    if rate_diff > 0.0 {
                        sqlx::query(
                            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                             VALUES (?, ?, 'sys_forex_loss', ?, 0, 'Forex Exchange Loss')"
                        )
                        .bind(&forex_je_id1)
                        .bind(&id)
                        .bind(forex_diff_inr.abs())
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                        if let Some(ref party_id) = party_acc_id {
                            sqlx::query(
                                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                                 VALUES (?, ?, ?, 0, ?, 'Forex Loss Adjustment')"
                            )
                            .bind(&forex_je_id2)
                            .bind(&id)
                            .bind(party_id)
                            .bind(forex_diff_inr.abs())
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        }
                    } else {
                        sqlx::query(
                            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                             VALUES (?, ?, 'sys_forex_gain', 0, ?, 'Forex Exchange Gain')"
                        )
                        .bind(&forex_je_id1)
                        .bind(&id)
                        .bind(forex_diff_inr.abs())
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                        if let Some(ref party_id) = party_acc_id {
                            sqlx::query(
                                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                                 VALUES (?, ?, ?, ?, 0, 'Forex Gain Adjustment')"
                            )
                            .bind(&forex_je_id2)
                            .bind(&id)
                            .bind(party_id)
                            .bind(forex_diff_inr.abs())
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        }
                    }
                }

                // Update invoice status
                let total_allocated: f64 = sqlx::query_scalar(
                    "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
                )
                .bind(&alloc.invoice_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                let invoice_total: f64 = sqlx::query_scalar(
                    "SELECT v.total_amount + COALESCE(SUM(vi.tax_amount), 0.0)
                     FROM vouchers v
                     LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
                     WHERE v.id = ?
                     GROUP BY v.id",
                )
                .bind(&alloc.invoice_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                let status = if (total_allocated - invoice_total).abs() < 0.01 {
                    "paid"
                } else if total_allocated > 0.0 {
                    "partially_paid"
                } else {
                    "unpaid"
                };

                sqlx::query("UPDATE vouchers SET payment_status = ? WHERE id = ?")
                    .bind(status)
                    .bind(&alloc.invoice_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
    }

    // 6. Create New Journal Entries
    // Credit: Cash/Bank Account
    let je_id_1 = Uuid::now_v7().to_string();
    let je_narration = payment.narration.clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Payment updated".to_string());
    sqlx::query(
        "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, is_manual, narration)
         VALUES (?, ?, ?, 0, ?, 0, ?)",
    )
    .bind(&je_id_1)
    .bind(&id)
    .bind(&payment.account_id)
    .bind(grand_total)
    .bind(&je_narration)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Debit: Each Payee/Ledger Account from items
    for item in &payment.items {
        let payee_account: Option<String> = if let Some(acc_id) = &item.account_id {
            Some(acc_id.clone())
        } else {
            sqlx::query_scalar(
                "SELECT id FROM chart_of_accounts WHERE account_name = ? AND is_active = 1",
            )
            .bind(&item.description)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| e.to_string())?
        };

        if let Some(payee_acc) = payee_account {
            let item_amount_inr = if is_foreign_currency { item.amount * exchange_rate } else { item.amount };
            let je_id_2 = Uuid::now_v7().to_string();
            sqlx::query(
                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, is_manual, narration)
                 VALUES (?, ?, ?, ?, 0, 0, ?)",
            )
            .bind(&je_id_2)
            .bind(&id)
            .bind(payee_acc)
            .bind(item_amount_inr)
            .bind(&je_narration)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
    }

    // Debit: Tax Account if applicable
    if total_tax > 0.0 {
        let tax_account: Option<String> =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '1005'")
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

        if let Some(tax_acc) = tax_account {
            let je_id_3 = Uuid::now_v7().to_string();
            sqlx::query(
                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, is_manual, narration)
                 VALUES (?, ?, ?, ?, 0, 0, 'Tax on payment')",
            )
            .bind(&je_id_3)
            .bind(&id)
            .bind(tax_acc)
            .bind(total_tax)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
    }
    // For foreign currency payments, stamp foreign_debit/foreign_credit/currency_id/exchange_rate
    // on all journal entries of this voucher.
    if is_foreign_currency {
        if let Some(ref cid) = payment.currency_id {
            let _ = sqlx::query(
                "UPDATE journal_entries
                 SET foreign_debit  = CASE WHEN debit  > 0 THEN ROUND(debit  / ?, 6) ELSE 0 END,
                     foreign_credit = CASE WHEN credit > 0 THEN ROUND(credit / ?, 6) ELSE 0 END,
                     currency_id    = ?,
                     exchange_rate  = ?
                 WHERE voucher_id = ?
                   AND account_id NOT IN ('sys_forex_gain', 'sys_forex_loss')
                   AND COALESCE(narration, '') NOT LIKE 'Forex %'"
            )
            .bind(exchange_rate)
            .bind(exchange_rate)
            .bind(cid)
            .bind(exchange_rate)
            .bind(&id)
            .execute(&mut *tx)
            .await;
        }
    }

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

// ============= RECEIPT COMMANDS =============

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct ReceiptVoucher {
    pub id: String,
    pub voucher_no: String,
    pub voucher_date: String,
    pub account_id: String,
    pub account_name: String,
    pub receipt_method: String,
    pub reference_number: Option<String>,
    pub total_amount: f64,
    pub tax_amount: f64,
    pub grand_total: f64,
    pub narration: Option<String>,
    pub status: String,
    pub created_at: String,
    pub deleted_at: Option<String>,
    pub created_from_invoice_id: Option<String>,
    pub created_by_name: Option<String>,
    pub currency_id: Option<String>,
    pub exchange_rate: Option<f64>,
    pub foreign_total: Option<f64>,
    pub currency_code: Option<String>,
    pub currency_symbol: Option<String>,
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct ReceiptItem {
    pub id: String,
    pub voucher_id: String,
    pub description: String,
    pub amount: f64,
    pub tax_rate: f64,
    pub tax_amount: f64,
    pub remarks: Option<String>,
    pub ledger_id: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateReceiptItem {
    pub description: String,
    pub account_id: Option<String>,
    pub amount: f64,
    pub tax_rate: f64,
    pub remarks: Option<String>,
    pub allocations: Option<Vec<AllocationData>>,
}

#[derive(Deserialize)]
pub struct CreateReceipt {
    pub currency_id: Option<String>,
    pub exchange_rate: Option<f64>,
    pub account_id: String,
    pub voucher_date: String,
    pub receipt_method: String,
    pub reference_number: Option<String>,
    pub narration: Option<String>,
    pub items: Vec<CreateReceiptItem>,
    pub user_id: Option<String>,
}

#[tauri::command]
pub async fn create_receipt(
    registry: State<'_, Arc<DbRegistry>>,
    receipt: CreateReceipt,
) -> Result<String, String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Generate voucher number
    let voucher_no = get_next_voucher_number(&pool, "receipt").await?;

    // Calculate totals
    let mut total_amount = 0.0;
    let mut total_tax = 0.0;

    for item in &receipt.items {
        total_amount += item.amount;
        total_tax += item.amount * (item.tax_rate / 100.0);
    }

    let grand_total = total_amount + total_tax;
    let voucher_id = Uuid::now_v7().to_string();

    let exchange_rate = receipt.exchange_rate.unwrap_or(1.0).max(0.0001);
    let is_foreign_currency = receipt.currency_id.is_some() && exchange_rate != 1.0;

    let foreign_total = grand_total;
    let total_amount = if is_foreign_currency { total_amount * exchange_rate } else { total_amount };
    let grand_total = if is_foreign_currency { grand_total * exchange_rate } else { grand_total };

    // Create voucher
    let _ = sqlx::query(
        "INSERT INTO vouchers (id, voucher_no, voucher_type, voucher_date, party_id, party_type, reference, total_amount, grand_total, metadata, narration, status, account_id, created_by, currency_id, exchange_rate, foreign_total)
         VALUES (?, ?, 'receipt', ?, ?, 'account', ?, ?, ?, ?, ?, 'posted', ?, ?, ?, ?, ?)"
    )
    .bind(&voucher_id)
    .bind(&voucher_no)
    .bind(&receipt.voucher_date)
    .bind(&receipt.account_id)
    .bind(&receipt.reference_number)
    .bind(total_amount)
    .bind(grand_total)
    .bind(&receipt.receipt_method)
    .bind(&receipt.narration)
    .bind(&receipt.account_id)
    .bind(&receipt.user_id)
    .bind(&receipt.currency_id)
    .bind(exchange_rate)
    .bind(foreign_total)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Insert items
    for item in &receipt.items {
        let tax_amount = item.amount * (item.tax_rate / 100.0);
        let item_id = Uuid::now_v7().to_string();

        sqlx::query(
            "INSERT INTO voucher_items (id, voucher_id, description, amount, tax_rate, tax_amount, remarks, initial_quantity, count, rate, ledger_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        )
        .bind(&item_id)
        .bind(&voucher_id)
        .bind(&item.description)
        .bind(item.amount)
        .bind(item.tax_rate)
        .bind(tax_amount)
        .bind(&item.remarks)
        .bind(1.0)
        .bind(1.0)
        .bind(item.amount)
        .bind(&item.account_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        // Insert Allocations
        if let Some(allocations) = &item.allocations {
            for alloc in allocations {
                let alloc_amount_inr = if is_foreign_currency { alloc.amount * exchange_rate } else { alloc.amount };
                let allocation_id = Uuid::now_v7().to_string();
                sqlx::query(
                    "INSERT INTO payment_allocations (id, payment_voucher_id, invoice_voucher_id, allocated_amount, allocation_date, remarks)
                     VALUES (?, ?, ?, ?, ?, '')"
                )
                .bind(&allocation_id)
                .bind(&voucher_id)
                .bind(&alloc.invoice_id)
                .bind(alloc_amount_inr)
                .bind(&receipt.voucher_date)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                let invoice_rate: f64 = sqlx::query_scalar(
                    "SELECT COALESCE(exchange_rate, 1.0) FROM vouchers WHERE id = ?"
                )
                .bind(&alloc.invoice_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?
                .unwrap_or(1.0);

                let receipt_rate = receipt.exchange_rate.unwrap_or(1.0);
                if (receipt_rate - invoice_rate).abs() > 0.0001 && receipt.currency_id.is_some() {
                    let rate_diff = receipt_rate - invoice_rate;
                    let forex_diff_inr = alloc.amount * rate_diff;
                    sqlx::query(
                        "UPDATE payment_allocations SET exchange_rate = ?, forex_difference = ? WHERE payment_voucher_id = ? AND invoice_voucher_id = ?"
                    )
                    .bind(receipt_rate)
                    .bind(forex_diff_inr)
                    .bind(&voucher_id)
                    .bind(&alloc.invoice_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;

                    let party_acc_id = if let Some(acc_id) = &item.account_id {
                        Some(acc_id.clone())
                    } else {
                        sqlx::query_scalar(
                            "SELECT id FROM chart_of_accounts WHERE account_name = ? AND is_active = 1",
                        )
                        .bind(&item.description)
                        .fetch_optional(&mut *tx)
                        .await
                        .ok()
                        .flatten()
                    };

                    let forex_je_id1 = Uuid::now_v7().to_string();
                    let forex_je_id2 = Uuid::now_v7().to_string();

                    if rate_diff > 0.0 {
                        // Receipt Rate > Invoice Rate = Forex Gain (We received more INR)
                        sqlx::query(
                            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                             VALUES (?, ?, 'sys_forex_gain', 0, ?, 'Forex Exchange Gain')"
                        )
                        .bind(&forex_je_id1)
                        .bind(&voucher_id)
                        .bind(forex_diff_inr.abs())
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                        if let Some(ref party_id) = party_acc_id {
                            sqlx::query(
                                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                                 VALUES (?, ?, ?, ?, 0, 'Forex Gain Adjustment')"
                            )
                            .bind(&forex_je_id2)
                            .bind(&voucher_id)
                            .bind(party_id)
                            .bind(forex_diff_inr.abs())
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        }
                    } else {
                        // Receipt Rate < Invoice Rate = Forex Loss (We received less INR)
                        sqlx::query(
                            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                             VALUES (?, ?, 'sys_forex_loss', ?, 0, 'Forex Exchange Loss')"
                        )
                        .bind(&forex_je_id1)
                        .bind(&voucher_id)
                        .bind(forex_diff_inr.abs())
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                        if let Some(ref party_id) = party_acc_id {
                            sqlx::query(
                                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                                 VALUES (?, ?, ?, 0, ?, 'Forex Loss Adjustment')"
                            )
                            .bind(&forex_je_id2)
                            .bind(&voucher_id)
                            .bind(party_id)
                            .bind(forex_diff_inr.abs())
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        }
                    }
                }

                // Update invoice status
                let total_allocated: f64 = sqlx::query_scalar(
                    "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
                )
                .bind(&alloc.invoice_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                let invoice_total: f64 = sqlx::query_scalar(
                    "SELECT v.total_amount + COALESCE(SUM(vi.tax_amount), 0.0)
                     FROM vouchers v
                     LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
                     WHERE v.id = ?
                     GROUP BY v.id",
                )
                .bind(&alloc.invoice_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                let status = if (total_allocated - invoice_total).abs() < 0.01 {
                    "paid"
                } else if total_allocated > 0.0 {
                    "partially_paid"
                } else {
                    "unpaid"
                };

                sqlx::query("UPDATE vouchers SET payment_status = ? WHERE id = ?")
                    .bind(status)
                    .bind(&alloc.invoice_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
    }

    // Create journal entries
    let je_id_1 = Uuid::now_v7().to_string();
    let je_narration = receipt.narration.clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Receipt received".to_string());

    // Debit: Cash/Bank Account (the account user selected to receive payment)
    sqlx::query(
        "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
         VALUES (?, ?, ?, ?, 0, ?)",
    )
    .bind(&je_id_1)
    .bind(&voucher_id)
    .bind(&receipt.account_id)
    .bind(grand_total)
    .bind(&je_narration)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Credit: Each Payer/Ledger Account from items
    for item in &receipt.items {
        // Look up the account
        let payer_account: Option<String> = if let Some(acc_id) = &item.account_id {
            Some(acc_id.clone())
        } else {
            sqlx::query_scalar(
                "SELECT id FROM chart_of_accounts WHERE account_name = ? AND is_active = 1",
            )
            .bind(&item.description)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| e.to_string())?
        };

        if let Some(payer_acc) = payer_account {
            let item_amount_inr = if is_foreign_currency { item.amount * exchange_rate } else { item.amount };
            let je_id_2 = Uuid::now_v7().to_string();
            sqlx::query(
                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                 VALUES (?, ?, ?, 0, ?, ?)",
            )
            .bind(&je_id_2)
            .bind(&voucher_id)
            .bind(payer_acc)
            .bind(item_amount_inr)
            .bind(&je_narration)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
    }

    // Credit: Tax Account if applicable
    if total_tax > 0.0 {
        let tax_account: Option<String> =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '1005'")
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

        if let Some(tax_acc) = tax_account {
            let je_id_3 = Uuid::now_v7().to_string();
            sqlx::query(
                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                 VALUES (?, ?, ?, 0, ?, 'Tax on receipt')",
            )
            .bind(&je_id_3)
            .bind(&voucher_id)
            .bind(tax_acc)
            .bind(total_tax)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
    }

    // For foreign currency receipts, stamp foreign_debit/foreign_credit/currency_id/exchange_rate
    // on all journal entries of this voucher (same pattern as create_sales_invoice).
    if is_foreign_currency {
        if let Some(ref cid) = receipt.currency_id {
            let _ = sqlx::query(
                "UPDATE journal_entries
                 SET foreign_debit  = CASE WHEN debit  > 0 THEN ROUND(debit  / ?, 6) ELSE 0 END,
                     foreign_credit = CASE WHEN credit > 0 THEN ROUND(credit / ?, 6) ELSE 0 END,
                     currency_id    = ?,
                     exchange_rate  = ?
                 WHERE voucher_id = ?
                   AND account_id NOT IN ('sys_forex_gain', 'sys_forex_loss')
                   AND COALESCE(narration, '') NOT LIKE 'Forex %'"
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

    tx.commit().await.map_err(|e| e.to_string())?;


    Ok(voucher_id)
}

#[tauri::command]
pub async fn get_receipts(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<ReceiptVoucher>, String> {
    let pool = registry.active_pool().await?;
    let receipts = sqlx::query_as::<_, ReceiptVoucher>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            CASE 
                WHEN v.account_id IS NOT NULL THEN v.account_id
                WHEN je.account_id IS NOT NULL THEN je.account_id
                ELSE v.party_id
            END as account_id,
            CASE 
                WHEN coa_payment.account_name IS NOT NULL THEN coa_payment.account_name
                ELSE coa.account_name
            END as account_name,
            COALESCE(v.metadata, '') as receipt_method,
            v.reference,
            v.total_amount,
            COALESCE(SUM(vi.tax_amount), 0.0) as tax_amount,
            v.grand_total,
            v.narration,
            v.status,
            v.created_at,
            v.deleted_at,
            v.created_from_invoice_id,
            u.full_name as created_by_name
        FROM vouchers v
        LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
        LEFT JOIN chart_of_accounts coa_payment ON coa_payment.id = (
            COALESCE(
                v.account_id,
                (SELECT account_id FROM journal_entries 
                WHERE voucher_id = v.id AND debit > 0 LIMIT 1)
            )
        )
        LEFT JOIN (
            SELECT voucher_id, account_id 
            FROM journal_entries 
            WHERE debit > 0
        ) je ON v.id = je.voucher_id
        LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
        LEFT JOIN users u ON v.created_by = u.id
        WHERE v.voucher_type = 'receipt' AND v.deleted_at IS NULL
        GROUP BY v.id
        ORDER BY v.voucher_date DESC, v.id DESC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(receipts)
}

#[tauri::command]
pub async fn get_receipt(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<ReceiptVoucher, String> {
    let pool = registry.active_pool().await?;
    let receipt = sqlx::query_as::<_, ReceiptVoucher>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            CASE 
                WHEN v.account_id IS NOT NULL THEN v.account_id
                WHEN je.account_id IS NOT NULL THEN je.account_id
                ELSE v.party_id
            END as account_id,
            CASE 
                WHEN coa_payment.account_name IS NOT NULL THEN coa_payment.account_name
                ELSE coa.account_name
            END as account_name,
            COALESCE(v.metadata, '') as receipt_method,
            v.reference as reference_number,
            v.total_amount,
            COALESCE(SUM(vi.tax_amount), 0.0) as tax_amount,
            v.grand_total,
            v.narration,
            v.status,
            v.created_at,
            v.deleted_at,
            v.created_from_invoice_id,
            u.full_name as created_by_name,
            v.currency_id,
            v.exchange_rate,
            v.foreign_total,
            cur.code as currency_code,
            COALESCE(cur.symbol, cur.code) as currency_symbol
        FROM vouchers v
        LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
        LEFT JOIN chart_of_accounts coa_payment ON coa_payment.id = (
            COALESCE(
                v.account_id,
                (SELECT account_id FROM journal_entries 
                WHERE voucher_id = v.id AND debit > 0 LIMIT 1)
            )
        )
        LEFT JOIN (
            SELECT voucher_id, account_id 
            FROM journal_entries 
            WHERE debit > 0
        ) je ON v.id = je.voucher_id
        LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
        LEFT JOIN users u ON v.created_by = u.id
        LEFT JOIN currencies cur ON v.currency_id = cur.id
        WHERE v.id = ? AND v.voucher_type = 'receipt' AND v.deleted_at IS NULL
        GROUP BY v.id",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(receipt)
}

#[tauri::command]
pub async fn get_receipt_items(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_id: String,
) -> Result<Vec<ReceiptItem>, String> {
    let pool = registry.active_pool().await?;
    get_receipt_items_with_pool(&pool, &voucher_id).await
}

/// Internal version for use by other modules (e.g., templates.rs)
pub(crate) async fn get_receipt_items_with_pool(
    pool: &SqlitePool,
    voucher_id: &str,
) -> Result<Vec<ReceiptItem>, String> {
    let mut items = sqlx::query_as::<_, ReceiptItem>(
        "SELECT 
            vi.id,
            vi.voucher_id,
            CASE
                WHEN v.created_from_invoice_id IS NOT NULL THEN COALESCE(coa.account_name, NULLIF(vi.description, ''))
                ELSE COALESCE(NULLIF(vi.description, ''), coa.account_name)
            END as description,
            vi.amount,
            vi.tax_rate,
            vi.tax_amount,
            vi.remarks,
            vi.ledger_id
        FROM voucher_items vi
        LEFT JOIN vouchers v ON vi.voucher_id = v.id
        LEFT JOIN chart_of_accounts coa ON vi.ledger_id = coa.id
        WHERE vi.voucher_id = ?",
    )
    .bind(voucher_id)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;

    if items.is_empty() {
        let fallback_items = sqlx::query_as::<_, ReceiptItem>(
            "SELECT 
                je.id as id,
                je.voucher_id,
                COALESCE(coa.account_name, v.narration, 'Receipt') as description,
                je.credit as amount,
                0.0 as tax_rate,
                0.0 as tax_amount,
                je.narration as remarks,
                je.account_id as ledger_id
             FROM journal_entries je
             JOIN vouchers v ON je.voucher_id = v.id
             LEFT JOIN chart_of_accounts coa ON je.account_id = coa.id
             WHERE je.voucher_id = ? AND je.credit > 0",
        )
        .bind(voucher_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default();

        items = fallback_items;
    }

    Ok(items)
}

#[tauri::command]
pub async fn delete_receipt(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Get affected invoices before deleting allocations
    let affected_invoices: Vec<String> = sqlx::query_scalar(
        "SELECT invoice_voucher_id FROM payment_allocations WHERE payment_voucher_id = ?",
    )
    .bind(&id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Delete allocations
    sqlx::query("DELETE FROM payment_allocations WHERE payment_voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Handle voucher deletion sequence decrement and rename to free the unique constraint
    crate::voucher_seq::handle_voucher_deletion_in_tx(&mut tx, &id).await?;

    // Soft delete voucher
    sqlx::query("UPDATE vouchers SET deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP WHERE id = ? AND voucher_type = 'receipt'")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Recalculate status for affected invoices
    for inv_id in affected_invoices {
        let total_allocated: f64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
        )
        .bind(&inv_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        let invoice_total: f64 = sqlx::query_scalar(
            "SELECT v.total_amount + COALESCE(SUM(vi.tax_amount), 0.0)
             FROM vouchers v
             LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
             WHERE v.id = ?
             GROUP BY v.id",
        )
        .bind(&inv_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        let status = if (total_allocated - invoice_total).abs() < 0.01 {
            "paid"
        } else if total_allocated > 0.0 {
            "partially_paid"
        } else {
            "unpaid"
        };

        sqlx::query("UPDATE vouchers SET payment_status = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
            .bind(status)
            .bind(&inv_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    }

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn update_receipt(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    receipt: CreateReceipt,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // 1. Calculate totals
    let mut total_amount = 0.0;
    let mut total_tax = 0.0;

    for item in &receipt.items {
        total_amount += item.amount;
        total_tax += item.amount * (item.tax_rate / 100.0);
    }
    let grand_total = total_amount + total_tax;
    let exchange_rate = receipt.exchange_rate.unwrap_or(1.0).max(0.0001);
    let is_foreign_currency = receipt.currency_id.is_some() && exchange_rate != 1.0;
    let foreign_total = grand_total;
    let total_amount = if is_foreign_currency { total_amount * exchange_rate } else { total_amount };
    let grand_total = if is_foreign_currency { grand_total * exchange_rate } else { grand_total };

    // 2. Update Voucher Master
    sqlx::query(
        "UPDATE vouchers SET 
            voucher_date = ?, 
            party_id = ?, 
            reference = ?, 
            total_amount = ?, 
            grand_total = ?,
            metadata = ?, 
            narration = ?,
            account_id = ?,
            currency_id = ?,
            exchange_rate = ?,
            foreign_total = ?,
            updated_at = CURRENT_TIMESTAMP
         WHERE id = ? AND voucher_type = 'receipt'",
    )
    .bind(&receipt.voucher_date)
    .bind(&receipt.account_id)
    .bind(&receipt.reference_number)
    .bind(total_amount)
    .bind(grand_total)
    .bind(&receipt.receipt_method)
    .bind(&receipt.narration)
    .bind(&receipt.account_id)
    .bind(&receipt.currency_id)
    .bind(exchange_rate)
    .bind(foreign_total)
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // 3. Clear existing Allocations (Reverse effect on invoices)
    let allocated_invoices: Vec<String> = sqlx::query_scalar(
        "SELECT invoice_voucher_id FROM payment_allocations WHERE payment_voucher_id = ?",
    )
    .bind(&id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    sqlx::query("DELETE FROM payment_allocations WHERE payment_voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Recalculate status for effected invoices
    for inv_id in allocated_invoices {
        let total_allocated: f64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
        )
        .bind(&inv_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        let invoice_total: f64 = sqlx::query_scalar(
            "SELECT v.total_amount + COALESCE(SUM(vi.tax_amount), 0.0)
             FROM vouchers v
             LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
             WHERE v.id = ?
             GROUP BY v.id",
        )
        .bind(&inv_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        let status = if (total_allocated - invoice_total).abs() < 0.01 {
            "paid"
        } else if total_allocated > 0.0 {
            "partially_paid"
        } else {
            "unpaid"
        };

        sqlx::query("UPDATE vouchers SET payment_status = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
            .bind(status)
            .bind(&inv_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    }

    // 4. Delete existing Items and Journal Entries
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

    // 5. Insert New Items & Allocations
    for item in &receipt.items {
        let tax_amount = item.amount * (item.tax_rate / 100.0);
        let item_id = Uuid::now_v7().to_string();

        sqlx::query(
            "INSERT INTO voucher_items (id, voucher_id, description, amount, tax_rate, tax_amount, remarks, initial_quantity, count, rate, ledger_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        )
        .bind(&item_id)
        .bind(&id)
        .bind(&item.description)
        .bind(item.amount)
        .bind(item.tax_rate)
        .bind(tax_amount)
        .bind(&item.remarks)
        .bind(1.0)
        .bind(1.0)
        .bind(item.amount)
        .bind(&item.account_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        // Insert Allocations
        if let Some(allocations) = &item.allocations {
            for alloc in allocations {
                let alloc_amount_inr = if is_foreign_currency { alloc.amount * exchange_rate } else { alloc.amount };
                let allocation_id = Uuid::now_v7().to_string();
                sqlx::query(
                    "INSERT INTO payment_allocations (id, payment_voucher_id, invoice_voucher_id, allocated_amount, allocation_date, remarks)
                     VALUES (?, ?, ?, ?, ?, '')"
                )
                .bind(&allocation_id)
                .bind(&id)
                .bind(&alloc.invoice_id)
                .bind(alloc_amount_inr)
                .bind(&receipt.voucher_date)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                let invoice_rate: f64 = sqlx::query_scalar(
                    "SELECT COALESCE(exchange_rate, 1.0) FROM vouchers WHERE id = ?"
                )
                .bind(&alloc.invoice_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?
                .unwrap_or(1.0);

                let receipt_rate = receipt.exchange_rate.unwrap_or(1.0);
                if (receipt_rate - invoice_rate).abs() > 0.0001 && receipt.currency_id.is_some() {
                    let rate_diff = receipt_rate - invoice_rate;
                    let forex_diff_inr = alloc.amount * rate_diff;
                    sqlx::query(
                        "UPDATE payment_allocations SET exchange_rate = ?, forex_difference = ? WHERE payment_voucher_id = ? AND invoice_voucher_id = ?"
                    )
                    .bind(receipt_rate)
                    .bind(forex_diff_inr)
                    .bind(&id)
                    .bind(&alloc.invoice_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;

                    let party_acc_id = if let Some(acc_id) = &item.account_id {
                        Some(acc_id.clone())
                    } else {
                        sqlx::query_scalar(
                            "SELECT id FROM chart_of_accounts WHERE account_name = ? AND is_active = 1",
                        )
                        .bind(&item.description)
                        .fetch_optional(&mut *tx)
                        .await
                        .ok()
                        .flatten()
                    };

                    let forex_je_id1 = Uuid::now_v7().to_string();
                    let forex_je_id2 = Uuid::now_v7().to_string();

                    if rate_diff > 0.0 {
                        sqlx::query(
                            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                             VALUES (?, ?, 'sys_forex_gain', 0, ?, 'Forex Exchange Gain')"
                        )
                        .bind(&forex_je_id1)
                        .bind(&id)
                        .bind(forex_diff_inr.abs())
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                        if let Some(ref party_id) = party_acc_id {
                            sqlx::query(
                                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                                 VALUES (?, ?, ?, ?, 0, 'Forex Gain Adjustment')"
                            )
                            .bind(&forex_je_id2)
                            .bind(&id)
                            .bind(party_id)
                            .bind(forex_diff_inr.abs())
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        }
                    } else {
                        sqlx::query(
                            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                             VALUES (?, ?, 'sys_forex_loss', ?, 0, 'Forex Exchange Loss')"
                        )
                        .bind(&forex_je_id1)
                        .bind(&id)
                        .bind(forex_diff_inr.abs())
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;

                        if let Some(ref party_id) = party_acc_id {
                            sqlx::query(
                                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                                 VALUES (?, ?, ?, 0, ?, 'Forex Loss Adjustment')"
                            )
                            .bind(&forex_je_id2)
                            .bind(&id)
                            .bind(party_id)
                            .bind(forex_diff_inr.abs())
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        }
                    }
                }

                // Update invoice status
                let total_allocated: f64 = sqlx::query_scalar(
                    "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
                )
                .bind(&alloc.invoice_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                let invoice_total: f64 = sqlx::query_scalar(
                    "SELECT v.total_amount + COALESCE(SUM(vi.tax_amount), 0.0)
                     FROM vouchers v
                     LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
                     WHERE v.id = ?
                     GROUP BY v.id",
                )
                .bind(&alloc.invoice_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

                let status = if (total_allocated - invoice_total).abs() < 0.01 {
                    "paid"
                } else if total_allocated > 0.0 {
                    "partially_paid"
                } else {
                    "unpaid"
                };

                sqlx::query("UPDATE vouchers SET payment_status = ? WHERE id = ?")
                    .bind(status)
                    .bind(&alloc.invoice_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
    }

    // 6. Create New Journal Entries
    // Debit: Cash/Bank Account
    let je_id_1 = Uuid::now_v7().to_string();
    let je_narration = receipt.narration.clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Receipt updated".to_string());
    sqlx::query(
        "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
         VALUES (?, ?, ?, ?, 0, ?)",
    )
    .bind(&je_id_1)
    .bind(&id)
    .bind(&receipt.account_id)
    .bind(grand_total)
    .bind(&je_narration)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Credit: Each Payer/Ledger Account from items
    for item in &receipt.items {
        let payer_account: Option<String> = if let Some(acc_id) = &item.account_id {
            Some(acc_id.clone())
        } else {
            sqlx::query_scalar(
                "SELECT id FROM chart_of_accounts WHERE account_name = ? AND is_active = 1",
            )
            .bind(&item.description)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| e.to_string())?
        };

        if let Some(payer_acc) = payer_account {
            let item_amount_inr = if is_foreign_currency { item.amount * exchange_rate } else { item.amount };
            let je_id_2 = Uuid::now_v7().to_string();
            sqlx::query(
                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                 VALUES (?, ?, ?, 0, ?, ?)",
            )
            .bind(&je_id_2)
            .bind(&id)
            .bind(payer_acc)
            .bind(item_amount_inr)
            .bind(&je_narration)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
    }

    // Credit: Tax Account if applicable
    if total_tax > 0.0 {
        let tax_account: Option<String> =
            sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '1005'")
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

        if let Some(tax_acc) = tax_account {
            let je_id_3 = Uuid::now_v7().to_string();
            sqlx::query(
                "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
                 VALUES (?, ?, ?, 0, ?, 'Tax on receipt')",
            )
            .bind(&je_id_3)
            .bind(&id)
            .bind(tax_acc)
            .bind(total_tax)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
    }

    // For foreign currency receipts, stamp foreign_debit/foreign_credit/currency_id/exchange_rate
    // on all journal entries of this voucher.
    if is_foreign_currency {
        if let Some(ref cid) = receipt.currency_id {
            let _ = sqlx::query(
                "UPDATE journal_entries
                 SET foreign_debit  = CASE WHEN debit  > 0 THEN ROUND(debit  / ?, 6) ELSE 0 END,
                     foreign_credit = CASE WHEN credit > 0 THEN ROUND(credit / ?, 6) ELSE 0 END,
                     currency_id    = ?,
                     exchange_rate  = ?
                 WHERE voucher_id = ?
                   AND account_id NOT IN ('sys_forex_gain', 'sys_forex_loss')
                   AND COALESCE(narration, '') NOT LIKE 'Forex %'"
            )
            .bind(exchange_rate)
            .bind(exchange_rate)
            .bind(cid)
            .bind(exchange_rate)
            .bind(&id)
            .execute(&mut *tx)
            .await;
        }
    }

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

// ============= JOURNAL ENTRY COMMANDS =============

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct JournalEntry {
    pub id: String,
    pub voucher_no: String,
    pub voucher_date: String,
    pub reference: Option<String>,
    pub narration: Option<String>,
    pub total_debit: f64,
    pub total_credit: f64,
    pub status: String,
    pub created_at: String,
    pub deleted_at: Option<String>,
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct JournalEntryLine {
    pub id: String,
    pub voucher_id: String,
    pub account_id: String,
    pub account_name: String,
    pub debit: f64,
    pub credit: f64,
    pub narration: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateJournalEntryLine {
    pub account_id: String,
    pub debit: f64,
    pub credit: f64,
    pub narration: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateJournalEntry {
    pub voucher_date: String,
    pub reference: Option<String>,
    pub narration: Option<String>,
    pub lines: Vec<CreateJournalEntryLine>,
    pub user_id: Option<String>,
}

#[tauri::command]
pub async fn create_journal_entry(
    registry: State<'_, Arc<DbRegistry>>,
    entry: CreateJournalEntry,
) -> Result<String, String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Generate voucher number
    let voucher_no = get_next_voucher_number(&pool, "journal").await?;

    // Calculate totals
    let total_debit: f64 = entry.lines.iter().map(|l| l.debit).sum();
    let total_credit: f64 = entry.lines.iter().map(|l| l.credit).sum();

    // Validate balanced entry
    let difference = (total_debit - total_credit).abs();
    if difference > 0.01 {
        return Err("Journal entry must be balanced (debits must equal credits)".to_string());
    }

    // Validate all lines
    for line in &entry.lines {
        if line.debit == 0.0 && line.credit == 0.0 {
            return Err("Each line must have either debit or credit amount".to_string());
        }
        if line.debit > 0.0 && line.credit > 0.0 {
            return Err("Each line cannot have both debit and credit amounts".to_string());
        }
    }

    let voucher_id = Uuid::now_v7().to_string();

    // Create voucher
    let _ = sqlx::query(
        "INSERT INTO vouchers (id, voucher_no, voucher_type, voucher_date, reference, total_amount, narration, status, created_by)
         VALUES (?, ?, 'journal', ?, ?, ?, ?, 'posted', ?)"
    )
    .bind(&voucher_id)
    .bind(&voucher_no)
    .bind(&entry.voucher_date)
    .bind(&entry.reference)
    .bind(total_debit)
    .bind(&entry.narration)
    .bind(&entry.user_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Insert journal entries
    for line in &entry.lines {
        let je_id = Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, is_manual, narration)
             VALUES (?, ?, ?, ?, ?, 1, ?)"
        )
        .bind(&je_id)
        .bind(&voucher_id)
        .bind(&line.account_id)
        .bind(line.debit)
        .bind(line.credit)
        .bind(&line.narration)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(voucher_id)
}

#[tauri::command]
pub async fn get_journal_entries(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<JournalEntry>, String> {
    let pool = registry.active_pool().await?;
    let entries = sqlx::query_as::<_, JournalEntry>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            v.reference,
            v.narration,
            COALESCE(SUM(je.debit), 0.0) as total_debit,
            COALESCE(SUM(je.credit), 0.0) as total_credit,
            v.status,
            v.created_at,
            v.deleted_at,
            u.full_name as created_by_name
        FROM vouchers v
        LEFT JOIN journal_entries je ON v.id = je.voucher_id
        LEFT JOIN users u ON v.created_by = u.id
        WHERE v.voucher_type = 'journal' AND v.deleted_at IS NULL
        GROUP BY v.id, u.full_name
        ORDER BY v.voucher_date DESC, v.created_at DESC, v.id DESC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(entries)
}

#[tauri::command]
pub async fn get_journal_entry(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<JournalEntry, String> {
    let pool = registry.active_pool().await?;
    let entry = sqlx::query_as::<_, JournalEntry>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            v.reference,
            v.narration,
            COALESCE(SUM(je.debit), 0.0) as total_debit,
            COALESCE(SUM(je.credit), 0.0) as total_credit,
            v.status,
            v.created_at,
            v.deleted_at,
            u.full_name as created_by_name
        FROM vouchers v
        LEFT JOIN journal_entries je ON v.id = je.voucher_id
        LEFT JOIN users u ON v.created_by = u.id
        WHERE v.id = ? AND v.voucher_type = 'journal' AND v.deleted_at IS NULL
        GROUP BY v.id",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(entry)
}

#[tauri::command]
pub async fn get_journal_entry_lines(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_id: String,
) -> Result<Vec<JournalEntryLine>, String> {
    let pool = registry.active_pool().await?;
    let lines = sqlx::query_as::<_, JournalEntryLine>(
        "SELECT 
            je.id,
            je.voucher_id,
            je.account_id,
            coa.account_name,
            je.debit,
            je.credit,
            je.narration
        FROM journal_entries je
        LEFT JOIN chart_of_accounts coa ON je.account_id = coa.id
        WHERE je.voucher_id = ?
        ORDER BY je.id ASC",
    )
    .bind(voucher_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(lines)
}

#[tauri::command]
pub async fn delete_journal_entry(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Check if this is a manual journal entry
    let voucher_type: String = sqlx::query_scalar("SELECT voucher_type FROM vouchers WHERE id = ?")
        .bind(&id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    if voucher_type != "journal" {
        return Err("Can only delete manual journal entries".to_string());
    }

    // Handle voucher deletion sequence decrement and rename to free the unique constraint
    crate::voucher_seq::handle_voucher_deletion_in_tx(&mut tx, &id).await?;

    // Soft delete voucher
    sqlx::query("UPDATE vouchers SET deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

// ============= OPENING BALANCE COMMANDS =============

#[derive(Serialize, Deserialize)]
pub struct OpeningBalanceLine {
    pub account_id: String,
    pub account_name: String,
    pub debit: f64,
    pub credit: f64,
    pub narration: String,
}

#[derive(Deserialize)]
pub struct CreateOpeningBalance {
    pub form: serde_json::Value,
    pub lines: Vec<OpeningBalanceLine>,
}

#[tauri::command]
pub async fn create_opening_balance(
    registry: State<'_, Arc<DbRegistry>>,
    entry: CreateOpeningBalance,
) -> Result<String, String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Get next voucher number
    let voucher_no = get_next_voucher_number(&pool, "opening_balance").await?;
    let voucher_id = Uuid::now_v7().to_string();

    // Calculate total amount and identify party_id
    let total_amount: f64 = entry.lines.iter().map(|l| l.debit + l.credit).sum();
    let party_id = if entry.lines.len() == 1 {
        Some(entry.lines[0].account_id.clone())
    } else {
        None
    };

    // Create voucher master record
    let _ = sqlx::query(
        "INSERT INTO vouchers (id, voucher_no, voucher_type, voucher_date, reference, narration, status, party_id, total_amount)
         VALUES (?, ?, 'opening_balance', ?, ?, ?, 'posted', ?, ?)"
    )
    .bind(&voucher_id)
    .bind(&voucher_no)
    .bind(entry.form.get("voucher_date").and_then(|v| v.as_str()).unwrap_or(""))
    .bind(entry.form.get("reference").and_then(|v| v.as_str()).unwrap_or(""))
    .bind(entry.form.get("narration").and_then(|v| v.as_str()).unwrap_or(""))
    .bind(party_id)
    .bind(total_amount)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Find Opening Balance Adjustment account (code 3004)
    let ob_account = sqlx::query_as::<_, (String,)>(
        "SELECT id FROM chart_of_accounts WHERE account_code = '3004' LIMIT 1",
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "Opening Balance Adjustment account not found".to_string())?;

    let ob_account_id = ob_account.0;

    // Insert journal entries for each line - create dual entries
    for line in entry.lines {
        // First entry: user's account with their debit/credit (auto-generated, not manual)
        let je_id_1 = Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration, is_manual)
             VALUES (?, ?, ?, ?, ?, ?, 0)"
        )
        .bind(&je_id_1)
        .bind(&voucher_id)
        .bind(line.account_id)
        .bind(line.debit)
        .bind(line.credit)
        .bind(&line.narration)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        // Second entry: balancing entry in Opening Balance Adjustment account (auto-generated)
        // If user has debit, this is credit (and vice versa)
        let je_id_2 = Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration, is_manual)
             VALUES (?, ?, ?, ?, ?, ?, 0)"
        )
        .bind(&je_id_2)
        .bind(&voucher_id)
        .bind(&ob_account_id)
        .bind(line.credit)  // Reverse: credit becomes debit
        .bind(line.debit)   // Reverse: debit becomes credit
        .bind("Auto-generated balancing entry")
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(voucher_id)
}

#[tauri::command]
pub async fn get_opening_balances(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<serde_json::Value>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, (String, String)>(
        "SELECT v.id, v.voucher_no FROM vouchers v WHERE v.voucher_type = 'opening_balance' AND v.deleted_at IS NULL ORDER BY v.voucher_date DESC"
    )
    .fetch_all(&pool)
    .await
    .map(|rows| rows.into_iter().map(|(id, no)| serde_json::json!({"id": id, "voucher_no": no})).collect())
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_opening_balance(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Handle voucher deletion sequence decrement and rename to free the unique constraint
    crate::voucher_seq::handle_voucher_deletion_in_tx(&mut tx, &id).await?;

    sqlx::query("UPDATE vouchers SET deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP WHERE id = ? AND voucher_type = 'opening_balance'")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

#[derive(Serialize)]
pub struct AccountBalanceInfo {
    pub base_balance: f64,
    pub foreign_balance: f64,
    pub foreign_currency_code: Option<String>,
    pub foreign_currency_symbol: Option<String>,
}

#[tauri::command]
pub async fn get_account_balance_info(
    registry: State<'_, Arc<DbRegistry>>,
    account_id: String,
) -> Result<AccountBalanceInfo, String> {
    let pool = registry.active_pool().await?;

    let base_bal: f64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(je.debit - je.credit), 0.0)
         FROM journal_entries je
         JOIN vouchers v ON je.voucher_id = v.id
         WHERE je.account_id = ? AND v.deleted_at IS NULL"
    )
    .bind(&account_id)
    .fetch_one(&pool)
    .await
    .unwrap_or(0.0);

    let foreign_bal: f64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(je.foreign_debit - je.foreign_credit), 0.0)
         FROM journal_entries je
         JOIN vouchers v ON je.voucher_id = v.id
         WHERE je.account_id = ? AND v.deleted_at IS NULL AND (je.foreign_debit > 0 OR je.foreign_credit > 0)"
    )
    .bind(&account_id)
    .fetch_one(&pool)
    .await
    .unwrap_or(0.0);

    let cur_info: Option<(String, String)> = sqlx::query_as(
        "SELECT cur.code, cur.symbol
         FROM chart_of_accounts coa
         JOIN currencies cur ON coa.currency_id = cur.id
         WHERE coa.id = ?"
    )
    .bind(&account_id)
    .fetch_optional(&pool)
    .await
    .unwrap_or(None);

    let (code, symbol) = match cur_info {
        Some((c, s)) => (Some(c), Some(s)),
        None => (None, None),
    };

    Ok(AccountBalanceInfo {
        base_balance: base_bal,
        foreign_balance: foreign_bal,
        foreign_currency_code: code,
        foreign_currency_symbol: symbol,
    })
}

#[tauri::command]
pub async fn get_account_balance(
    registry: State<'_, Arc<DbRegistry>>,
    account_id: String,
) -> Result<f64, String> {
    let pool = registry.active_pool().await?;
    let result = sqlx::query_as::<_, (f64, f64)>(
        "SELECT 
            COALESCE(SUM(je.debit), 0.0) as total_debit, 
            COALESCE(SUM(je.credit), 0.0) as total_credit 
         FROM journal_entries je
         JOIN vouchers v ON je.voucher_id = v.id
         WHERE je.account_id = ? AND v.deleted_at IS NULL",
    )
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())?;

    let balance = result.0 - result.1;
    Ok(balance)
}

#[tauri::command]
pub async fn get_pending_invoices(
    registry: State<'_, Arc<DbRegistry>>,
    account_id: String,
) -> Result<Vec<PendingInvoice>, String> {
    let pool = registry.active_pool().await?;
    // Fetch pending invoices for the party.
    let invoices = sqlx::query_as::<_, PendingInvoice>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            v.voucher_type,
            ROUND(COALESCE(v.subtotal, v.total_amount, 0.0) - COALESCE(v.discount_amount, 0.0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0.0), 0.0), 2) as total_amount,
            (ROUND(COALESCE(v.subtotal, v.total_amount, 0.0) - COALESCE(v.discount_amount, 0.0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0.0), 0.0), 2) - COALESCE(
                (SELECT SUM(allocated_amount) FROM payment_allocations WHERE invoice_voucher_id = v.id), 0.0
            )) as pending_amount,
            v.narration,
            v.exchange_rate,
            v.foreign_total,
            CASE 
                WHEN v.foreign_total IS NOT NULL AND v.foreign_total > 0 AND v.exchange_rate IS NOT NULL AND v.exchange_rate > 0 THEN
                    ROUND(v.foreign_total - COALESCE(
                        (SELECT SUM(allocated_amount / v.exchange_rate) FROM payment_allocations WHERE invoice_voucher_id = v.id), 0.0
                    ), 2)
                ELSE NULL
            END as foreign_pending_amount
         FROM vouchers v
         LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
         WHERE v.party_id = ? 
           AND v.voucher_type IN ('sales_invoice', 'co_invoice', 'purchase_invoice')
           AND v.deleted_at IS NULL
           AND v.status = 'posted'
         GROUP BY v.id
         HAVING pending_amount > 0.01
         ORDER BY v.voucher_date ASC",
    )
    .bind(account_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(invoices)
}

#[tauri::command]
pub async fn update_journal_entry(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    entry: CreateJournalEntry,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Check if this is a manual journal entry
    let voucher_type: String = sqlx::query_scalar("SELECT voucher_type FROM vouchers WHERE id = ?")
        .bind(&id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    if voucher_type != "journal" {
        return Err("Can only update manual journal entries".to_string());
    }

    // Calculate totals
    let total_debit: f64 = entry.lines.iter().map(|l| l.debit).sum();
    let total_credit: f64 = entry.lines.iter().map(|l| l.credit).sum();

    // Validate balanced entry
    let difference = (total_debit - total_credit).abs();
    if difference > 0.01 {
        return Err("Journal entry must be balanced (debits must equal credits)".to_string());
    }

    // Validate all lines
    for line in &entry.lines {
        if line.debit == 0.0 && line.credit == 0.0 {
            return Err("Each line must have either debit or credit amount".to_string());
        }
        if line.debit > 0.0 && line.credit > 0.0 {
            return Err("Each line cannot have both debit and credit amounts".to_string());
        }
    }

    // Update voucher master
    sqlx::query(
        "UPDATE vouchers SET 
            voucher_date = ?, 
            reference = ?, 
            total_amount = ?, 
            narration = ?,
            updated_at = CURRENT_TIMESTAMP
         WHERE id = ?",
    )
    .bind(&entry.voucher_date)
    .bind(&entry.reference)
    .bind(total_debit)
    .bind(&entry.narration)
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Delete existing journal lines
    sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Insert new journal lines
    for line in &entry.lines {
        let je_id = Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, is_manual, narration)
             VALUES (?, ?, ?, ?, ?, 1, ?)"
        )
        .bind(&je_id)
        .bind(&id)
        .bind(line.account_id.clone())
        .bind(line.debit)
        .bind(line.credit)
        .bind(&line.narration)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn get_opening_balance(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<serde_json::Value, String> {
    let pool = registry.active_pool().await?;
    let voucher = sqlx::query_as::<_, (String, String, String, Option<String>, Option<String>)>(
        "SELECT id, voucher_no, voucher_date, reference, narration 
         FROM vouchers 
         WHERE id = ? AND voucher_type = 'opening_balance' AND deleted_at IS NULL",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(serde_json::json!({
        "id": voucher.0,
        "voucher_no": voucher.1,
        "voucher_date": voucher.2,
        "reference": voucher.3,
        "narration": voucher.4
    }))
}

#[tauri::command]
pub async fn get_opening_balance_lines(
    registry: State<'_, Arc<DbRegistry>>,
    voucher_id: String,
) -> Result<Vec<OpeningBalanceLine>, String> {
    let pool = registry.active_pool().await?;
    // Only fetch the user-facing entries (not the auto-balancing ones)
    // The auto-balancing entry has account_id 3004.

    // Find Opening Balance Adjustment account id
    let ob_account_id: String =
        sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_code = '3004' LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap_or("".to_string()); // empty string won't match anything valid

    let lines = sqlx::query_as::<_, (String, String, f64, f64, String)>(
        "SELECT 
            je.account_id,
            coa.account_name,
            je.debit,
            je.credit,
            je.narration
         FROM journal_entries je
         LEFT JOIN chart_of_accounts coa ON je.account_id = coa.id
         WHERE je.voucher_id = ? AND je.account_id != ?
         ORDER BY je.id ASC",
    )
    .bind(voucher_id)
    .bind(ob_account_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    let result = lines
        .into_iter()
        .map(|row| OpeningBalanceLine {
            account_id: row.0,
            account_name: row.1,
            debit: row.2,
            credit: row.3,
            narration: row.4,
        })
        .collect();

    Ok(result)
}

#[tauri::command]
pub async fn update_opening_balance(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
    entry: CreateOpeningBalance,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Check voucher type
    let voucher_type: String = sqlx::query_scalar("SELECT voucher_type FROM vouchers WHERE id = ?")
        .bind(&id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    if voucher_type != "opening_balance" {
        return Err("Can only update opening balance vouchers".to_string());
    }

    // Calculate total amount and identify party_id
    let total_amount: f64 = entry.lines.iter().map(|l| l.debit + l.credit).sum();
    let party_id = if entry.lines.len() == 1 {
        Some(entry.lines[0].account_id.clone())
    } else {
        None
    };

    // Update voucher master
    sqlx::query(
        "UPDATE vouchers SET 
            voucher_date = ?, 
            reference = ?, 
            narration = ?,
            party_id = ?,
            total_amount = ?,
            updated_at = CURRENT_TIMESTAMP
         WHERE id = ?",
    )
    .bind(
        entry
            .form
            .get("voucher_date")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    )
    .bind(
        entry
            .form
            .get("reference")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    )
    .bind(
        entry
            .form
            .get("narration")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    )
    .bind(party_id)
    .bind(total_amount)
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Find OB Adjustment account
    let ob_account = sqlx::query_as::<_, (String,)>(
        "SELECT id FROM chart_of_accounts WHERE account_code = '3004' LIMIT 1",
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "Opening Balance Adjustment account not found".to_string())?;

    let ob_account_id = ob_account.0;

    // Delete existing journal entries
    sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // Insert new journal entries (dual entry logic)
    for line in entry.lines {
        // User entry
        let je_id_1 = Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration, is_manual)
             VALUES (?, ?, ?, ?, ?, ?, 0)"
        )
        .bind(&je_id_1)
        .bind(&id)
        .bind(&line.account_id)
        .bind(line.debit)
        .bind(line.credit)
        .bind(&line.narration)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        // Balancing entry
        let je_id_2 = Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration, is_manual)
             VALUES (?, ?, ?, ?, ?, ?, 0)"
        )
        .bind(&je_id_2)
        .bind(&id)
        .bind(&ob_account_id)
        .bind(line.credit)
        .bind(line.debit)
        .bind("Auto-generated balancing entry")
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}
