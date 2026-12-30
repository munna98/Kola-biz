use crate::company_db::DbRegistry;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::State;
use uuid::Uuid;

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct PaymentAllocation {
    pub id: String,
    pub payment_voucher_id: String,
    pub invoice_voucher_id: String,
    pub allocated_amount: f64,
    pub allocation_date: String,
    pub remarks: Option<String>,
    pub party_id: Option<String>,
    pub party_type: Option<String>,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct CreateAllocation {
    pub payment_voucher_id: String,
    pub invoice_voucher_id: String,
    pub allocated_amount: f64,
    pub allocation_date: String,
    pub remarks: Option<String>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct OutstandingInvoice {
    pub id: String,
    pub voucher_no: String,
    pub voucher_date: String,
    pub party_name: String,
    pub total_amount: f64,
    pub allocated_amount: f64,
    pub outstanding_amount: f64,
}

// Get outstanding invoices for a party
#[tauri::command]
pub async fn get_outstanding_invoices(
    registry: State<'_, Arc<DbRegistry>>,
    party_id: String,
    voucher_type: String, // 'sales_invoice' or 'purchase_invoice'
) -> Result<Vec<OutstandingInvoice>, String> {
    let pool = registry.active_pool().await?;
    let invoices = sqlx::query_as::<_, OutstandingInvoice>(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_date,
            coa.account_name as party_name,
            ROUND(COALESCE(v.subtotal, v.total_amount, 0.0) - COALESCE(v.discount_amount, 0.0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0.0), 0.0), 2) as total_amount,
            COALESCE(
                (SELECT SUM(pa.allocated_amount) 
                 FROM payment_allocations pa 
                 WHERE pa.invoice_voucher_id = v.id), 
                0.0
            ) as allocated_amount,
            ROUND(COALESCE(v.subtotal, v.total_amount, 0.0) - COALESCE(v.discount_amount, 0.0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0.0), 0.0), 2) - COALESCE(
                (SELECT SUM(pa.allocated_amount) 
                 FROM payment_allocations pa 
                 WHERE pa.invoice_voucher_id = v.id), 
                0.0
            ) as outstanding_amount
        FROM vouchers v
        LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
        LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
        WHERE v.voucher_type = ? 
        AND v.party_id = ?
        AND v.deleted_at IS NULL
        AND v.status = 'posted'
        AND v.payment_status IN ('unpaid', 'partially_paid')
        GROUP BY v.id
        HAVING outstanding_amount > 0
        ORDER BY v.voucher_date ASC",
    )
    .bind(&voucher_type)
    .bind(party_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(invoices)
}

// Create allocation
#[tauri::command]
pub async fn create_allocation(
    registry: State<'_, Arc<DbRegistry>>,
    allocation: CreateAllocation,
) -> Result<String, String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Get party info from invoice
    let (party_id, party_type): (String, String) =
        sqlx::query_as("SELECT party_id, party_type FROM vouchers WHERE id = ?")
            .bind(&allocation.invoice_voucher_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;

    let allocation_id = Uuid::now_v7().to_string();

    // Insert allocation with party info
    let _ = sqlx::query(
        "INSERT INTO payment_allocations (id, payment_voucher_id, invoice_voucher_id, allocated_amount, allocation_date, remarks, party_id, party_type)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)"
    )
    .bind(&allocation_id)
    .bind(&allocation.payment_voucher_id)
    .bind(&allocation.invoice_voucher_id)
    .bind(allocation.allocated_amount)
    .bind(&allocation.allocation_date)
    .bind(&allocation.remarks)
    .bind(party_id)
    .bind(&party_type)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Update invoice status
    let total_allocated: f64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
    )
    .bind(&allocation.invoice_voucher_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let invoice_total: f64 = sqlx::query_scalar(
        "SELECT ROUND(COALESCE(v.subtotal, v.total_amount, 0.0) - COALESCE(v.discount_amount, 0.0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0.0), 0.0), 2)
         FROM vouchers v
         LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
         WHERE v.id = ?
         GROUP BY v.id",
    )
    .bind(&allocation.invoice_voucher_id)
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
        .bind(&allocation.invoice_voucher_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(allocation_id)
}

// Get allocations for a payment/receipt
#[tauri::command]
pub async fn get_payment_allocations(
    registry: State<'_, Arc<DbRegistry>>,
    payment_voucher_id: String,
) -> Result<Vec<PaymentAllocation>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, PaymentAllocation>(
        "SELECT * FROM payment_allocations WHERE payment_voucher_id = ? ORDER BY allocation_date",
    )
    .bind(payment_voucher_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

// Get allocations for an invoice
#[tauri::command]
pub async fn get_invoice_allocations(
    registry: State<'_, Arc<DbRegistry>>,
    invoice_voucher_id: String,
) -> Result<Vec<PaymentAllocation>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, PaymentAllocation>(
        "SELECT * FROM payment_allocations WHERE invoice_voucher_id = ? ORDER BY allocation_date",
    )
    .bind(invoice_voucher_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

// Allocation with payment voucher details for display
#[derive(Serialize, sqlx::FromRow)]
pub struct AllocationWithDetails {
    pub id: String,
    pub payment_voucher_id: String,
    pub payment_voucher_no: String,
    pub payment_voucher_date: String,
    pub allocated_amount: f64,
    pub allocation_date: String,
    pub remarks: Option<String>,
    pub payment_method: Option<String>,
    pub payment_account_id: Option<String>, // Added field for editable UI
}

// Get allocations with payment voucher details
#[tauri::command]
pub async fn get_invoice_allocations_with_details(
    registry: State<'_, Arc<DbRegistry>>,
    invoice_voucher_id: String,
) -> Result<Vec<AllocationWithDetails>, String> {
    let pool = registry.active_pool().await?;
    sqlx::query_as::<_, AllocationWithDetails>(
        "SELECT 
            pa.id,
            pa.payment_voucher_id,
            v.voucher_no as payment_voucher_no,
            v.voucher_date as payment_voucher_date,
            pa.allocated_amount,
            pa.allocation_date,
            pa.remarks,
            v.metadata as payment_method,
            je.account_id as payment_account_id
        FROM payment_allocations pa
        JOIN vouchers v ON pa.payment_voucher_id = v.id
        LEFT JOIN (
            SELECT voucher_id, account_id 
            FROM journal_entries 
            WHERE (debit > 0 AND (SELECT voucher_type FROM vouchers WHERE id = voucher_id) = 'receipt') 
               OR (credit > 0 AND (SELECT voucher_type FROM vouchers WHERE id = voucher_id) = 'payment')
        ) je ON v.id = je.voucher_id
        WHERE pa.invoice_voucher_id = ? AND v.deleted_at IS NULL
        ORDER BY pa.allocation_date DESC, pa.id DESC",
    )
    .bind(invoice_voucher_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())
}

// Delete allocation
#[tauri::command]
pub async fn delete_allocation(
    registry: State<'_, Arc<DbRegistry>>,
    id: String,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Get invoice_id and payment_voucher_id before deleting
    let (invoice_id, payment_voucher_id): (String, String) = sqlx::query_as(
        "SELECT invoice_voucher_id, payment_voucher_id FROM payment_allocations WHERE id = ?",
    )
    .bind(&id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Delete allocation
    sqlx::query("DELETE FROM payment_allocations WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // If this payment/receipt voucher was auto-created from this invoice (quick payment)
    // or is a service order's advance receipt, and has no remaining allocations,
    // soft-delete it so it doesn't stay orphaned offline or in cloud.
    let created_from: Option<Option<String>> = sqlx::query_scalar(
        "SELECT created_from_invoice_id FROM vouchers WHERE id = ? AND deleted_at IS NULL",
    )
    .bind(&payment_voucher_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let linked_service_order_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM service_orders WHERE final_invoice_id = ? AND deleted_at IS NULL LIMIT 1",
    )
    .bind(&invoice_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let is_service_advance = if let Some(ref so_id) = linked_service_order_id {
        let so_row: Option<(String, Option<String>)> = sqlx::query_as(
            "SELECT order_no, advance_voucher_id FROM service_orders WHERE id = ?",
        )
        .bind(so_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
        if let Some((order_no, adv_v_id)) = so_row {
            let adv_narr = format!("Advance received for service order {}", order_no);
            adv_v_id.as_deref() == Some(payment_voucher_id.as_str())
                || sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(
                        SELECT 1 FROM vouchers
                        WHERE id = ? AND voucher_type = 'receipt' AND created_from_invoice_id IS NULL
                          AND (reference = ? OR narration = ?)
                    )",
                )
                .bind(&payment_voucher_id)
                .bind(&order_no)
                .bind(&adv_narr)
                .fetch_one(&mut *tx)
                .await
                .unwrap_or(false)
        } else {
            false
        }
    } else {
        false
    };

    if created_from.flatten().as_deref() == Some(invoice_id.as_str()) || is_service_advance {
        let remaining_allocs: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_allocations WHERE payment_voucher_id = ?",
        )
        .bind(&payment_voucher_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        if remaining_allocs == 0 {
            crate::commands::invoices::soft_delete_payment_voucher_in_tx(&mut tx, &payment_voucher_id)
                .await?;
        }
    }

    if let Some(ref so_id) = linked_service_order_id {
        if is_service_advance {
            crate::commands::service_orders::sync_service_order_advance_totals_in_tx(&mut tx, so_id)
                .await?;
        }
    }

    // Recalculate invoice status
    let total_allocated: f64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
    )
    .bind(&invoice_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let invoice_total: f64 = sqlx::query_scalar(
        "SELECT ROUND(COALESCE(v.subtotal, v.total_amount, 0.0) - COALESCE(v.discount_amount, 0.0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0.0), 0.0), 2)
         FROM vouchers v
         LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
         WHERE v.id = ?
         GROUP BY v.id",
    )
    .bind(&invoice_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let status = if invoice_total > 0.0 && total_allocated >= invoice_total - 0.01 {
        "paid"
    } else if total_allocated > 0.0 {
        "partially_paid"
    } else {
        "unpaid"
    };

    sqlx::query("UPDATE vouchers SET payment_status = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
        .bind(status)
        .bind(invoice_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}

// Quick payment - creates payment and allocation in one go
#[derive(Deserialize)]
pub struct QuickPayment {
    pub invoice_id: String,
    pub amount: f64,
    pub payment_account_id: String,
    pub payment_date: String,
    pub payment_method: String,
    pub reference: Option<String>,
    pub remarks: Option<String>,
}

#[tauri::command]
pub async fn create_quick_payment(
    registry: State<'_, Arc<DbRegistry>>,
    payment: QuickPayment,
) -> Result<String, String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Get invoice details
    let invoice: (String, String, String, String, String, Option<String>) = sqlx::query_as(
        "SELECT v.party_id, v.party_type, v.voucher_no, v.voucher_type, coa.account_name, v.narration
             FROM vouchers v
             LEFT JOIN chart_of_accounts coa ON coa.id = v.party_id
             WHERE v.id = ?",
    )
    .bind(&payment.invoice_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Determine payment narration: Use source voucher narration if present, otherwise default to payment remarks
    let final_narration = match &invoice.5 {
        Some(n) if !n.trim().is_empty() => n.trim().to_string(),
        _ => payment.remarks.unwrap_or_else(|| format!("Payment for Invoice {}", invoice.2)),
    };

    // Generate voucher number
    let voucher_type = if invoice.3 == "purchase_invoice" {
        "payment"
    } else if invoice.3 == "sales_invoice" || invoice.3 == "co_invoice" || invoice.3 == "service_invoice" {
        "receipt"
    } else {
        if invoice.1 == "supplier" {
            "payment"
        } else {
            "receipt"
        }
    };
    let voucher_no = crate::voucher_seq::get_next_voucher_number_in_tx(&mut tx, voucher_type).await?;

    let payment_id = Uuid::now_v7().to_string();

    // Create payment/receipt voucher
    let _ = sqlx::query(
        "INSERT INTO vouchers (id, voucher_no, voucher_type, voucher_date, party_id, party_type, reference, total_amount, grand_total, metadata, narration, status, created_from_invoice_id, account_id)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'posted', ?, ?)"
    )
    .bind(&payment_id)
    .bind(&voucher_no)
    .bind(voucher_type)
    .bind(&payment.payment_date)
    .bind(&invoice.0)
    .bind(&invoice.1)
    .bind(&payment.reference)
    .bind(payment.amount)
    .bind(payment.amount)
    .bind(&payment.payment_method)
    .bind(&final_narration)
    .bind(&payment.invoice_id)
    .bind(&payment.payment_account_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let voucher_item_id = Uuid::now_v7().to_string();

    // Keep the voucher row pointed at the affected party ledger so it displays correctly
    // in the payment/receipt item grid when the voucher is loaded later.
    sqlx::query(
        "INSERT INTO voucher_items (id, voucher_id, description, amount, tax_rate, tax_amount, remarks, initial_quantity, count, rate, ledger_id)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
    )
    .bind(&voucher_item_id)
    .bind(&payment_id)
    .bind(&invoice.4)
    .bind(payment.amount)
    .bind(0.0)
    .bind(0.0)
    .bind(format!("Payment for Invoice {}", invoice.2))
    .bind(1.0)
    .bind(1.0)
    .bind(payment.amount)
    .bind(&invoice.0)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Create journal entries
    let je_id_1 = Uuid::now_v7().to_string();
    let je_id_2 = Uuid::now_v7().to_string();

    if voucher_type == "payment" {
        // Credit: Payment account
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, 0, ?, ?)",
        )
        .bind(&je_id_1)
        .bind(&payment_id)
        .bind(&payment.payment_account_id)
        .bind(payment.amount)
        .bind(&final_narration)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        // Debit: Party account
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, ?, 0, ?)",
        )
        .bind(&je_id_2)
        .bind(&payment_id)
        .bind(&invoice.0)
        .bind(payment.amount)
        .bind(&final_narration)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    } else {
        // Debit: Payment account
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, ?, 0, ?)",
        )
        .bind(&je_id_1)
        .bind(&payment_id)
        .bind(&payment.payment_account_id)
        .bind(payment.amount)
        .bind(&final_narration)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        // Credit: Party account
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, 0, ?, ?)",
        )
        .bind(&je_id_2)
        .bind(&payment_id)
        .bind(&invoice.0)
        .bind(payment.amount)
        .bind(&final_narration)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    let allocation_id = Uuid::now_v7().to_string();

    // Create allocation with party info from invoice
    sqlx::query(
        "INSERT INTO payment_allocations (id, payment_voucher_id, invoice_voucher_id, allocated_amount, allocation_date, remarks, party_id, party_type)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)"
    )
    .bind(&allocation_id)
    .bind(&payment_id)
    .bind(&payment.invoice_id)
    .bind(payment.amount)
    .bind(&payment.payment_date)
    .bind(&final_narration)
    .bind(&invoice.0)
    .bind(&invoice.1)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Update invoice status
    let total_allocated: f64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
    )
    .bind(&payment.invoice_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let invoice_total: f64 = sqlx::query_scalar(
        "SELECT ROUND(COALESCE(v.subtotal, v.total_amount, 0.0) - COALESCE(v.discount_amount, 0.0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0.0), 0.0), 2)
         FROM vouchers v
         LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
         WHERE v.id = ?
         GROUP BY v.id",
    )
    .bind(&payment.invoice_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let status = if invoice_total > 0.0 && total_allocated >= invoice_total - 0.01 {
        "paid"
    } else if total_allocated > 0.0 {
        "partially_paid"
    } else {
        "unpaid"
    };

    sqlx::query("UPDATE vouchers SET payment_status = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
        .bind(status)
        .bind(&payment.invoice_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(payment_id)
}

// Update quick payment
#[derive(Deserialize)]
pub struct UpdateQuickPayment {
    pub payment_voucher_id: String,
    pub invoice_id: String,
    pub amount: f64,
    pub payment_account_id: String,
    pub payment_date: String,
    pub payment_method: String,
    pub remarks: Option<String>,
}

#[tauri::command]
pub async fn update_quick_payment(
    registry: State<'_, Arc<DbRegistry>>,
    payment: UpdateQuickPayment,
) -> Result<(), String> {
    let pool = registry.active_pool().await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Get invoice details for party info
    let invoice: (String, String, String, String, String, Option<String>) = sqlx::query_as(
        "SELECT v.party_id, v.party_type, v.voucher_no, v.voucher_type, coa.account_name, v.narration
             FROM vouchers v
             LEFT JOIN chart_of_accounts coa ON coa.id = v.party_id
             WHERE v.id = ?",
    )
    .bind(&payment.invoice_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Determine payment narration: Use source voucher narration if present, otherwise default to payment remarks
    let final_narration = match &invoice.5 {
        Some(n) if !n.trim().is_empty() => n.trim().to_string(),
        _ => payment.remarks.clone().unwrap_or_else(|| format!("Payment for Invoice {}", invoice.2)),
    };

    let voucher_type = if invoice.3 == "purchase_invoice" {
        "payment"
    } else if invoice.3 == "sales_invoice" || invoice.3 == "co_invoice" || invoice.3 == "service_invoice" {
        "receipt"
    } else {
        if invoice.1 == "supplier" {
            "payment"
        } else {
            "receipt"
        }
    };

    // Update payment/receipt voucher
    sqlx::query(
        "UPDATE vouchers 
         SET voucher_date = ?, 
             total_amount = ?, 
             grand_total = ?,
             metadata = ?, 
             narration = ?,
             account_id = ?,
             updated_at = CURRENT_TIMESTAMP
         WHERE id = ?",
    )
    .bind(&payment.payment_date)
    .bind(payment.amount)
    .bind(payment.amount)
    .bind(&payment.payment_method)
    .bind(&final_narration)
    .bind(&payment.payment_account_id)
    .bind(&payment.payment_voucher_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Update voucher item (supports standard quick payments and service order advance/final receipts)
    let vi_updated = sqlx::query(
        "UPDATE voucher_items 
         SET description = ?,
             amount = ?, 
             remarks = ?,
             rate = ?,
             ledger_id = ?
         WHERE voucher_id = ? AND remarks LIKE ?",
    )
    .bind(&invoice.4)
    .bind(payment.amount)
    .bind(format!("Payment for Invoice {}", invoice.2))
    .bind(payment.amount)
    .bind(&invoice.0)
    .bind(&payment.payment_voucher_id)
    .bind("Payment for Invoice%")
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    if vi_updated.rows_affected() == 0 {
        let item_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM voucher_items WHERE voucher_id = ?",
        )
        .bind(&payment.payment_voucher_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        if item_count == 1 {
            sqlx::query(
                "UPDATE voucher_items
                 SET amount = ?,
                     rate = ?,
                     ledger_id = ?
                 WHERE voucher_id = ?",
            )
            .bind(payment.amount)
            .bind(payment.amount)
            .bind(&invoice.0)
            .bind(&payment.payment_voucher_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
    }

    // Create new UUIDs for journal entries since we are re-inserting them
    let je_id_1 = Uuid::now_v7().to_string();
    let je_id_2 = Uuid::now_v7().to_string();

    sqlx::query("DELETE FROM journal_entries WHERE voucher_id = ?")
        .bind(&payment.payment_voucher_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    if voucher_type == "payment" {
        // Credit: Payment account
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, 0, ?, ?)",
        )
        .bind(&je_id_1)
        .bind(&payment.payment_voucher_id)
        .bind(&payment.payment_account_id)
        .bind(payment.amount)
        .bind(&final_narration)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        // Debit: Party account
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, ?, 0, ?)",
        )
        .bind(&je_id_2)
        .bind(&payment.payment_voucher_id)
        .bind(&invoice.0)
        .bind(payment.amount)
        .bind(&final_narration)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    } else {
        // Debit: Payment account
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, ?, 0, ?)",
        )
        .bind(&je_id_1)
        .bind(&payment.payment_voucher_id)
        .bind(&payment.payment_account_id)
        .bind(payment.amount)
        .bind(&final_narration)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        // Credit: Party account
        sqlx::query(
            "INSERT INTO journal_entries (id, voucher_id, account_id, debit, credit, narration)
             VALUES (?, ?, ?, 0, ?, ?)",
        )
        .bind(&je_id_2)
        .bind(&payment.payment_voucher_id)
        .bind(&invoice.0)
        .bind(payment.amount)
        .bind(&final_narration)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    // Update allocation
    sqlx::query(
        "UPDATE payment_allocations 
         SET allocated_amount = ?, 
             allocation_date = ?, 
             remarks = ? 
         WHERE payment_voucher_id = ? AND invoice_voucher_id = ?",
    )
    .bind(payment.amount)
    .bind(&payment.payment_date)
    .bind(&final_narration)
    .bind(&payment.payment_voucher_id)
    .bind(&payment.invoice_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Update invoice status (recalculate)
    let total_allocated: f64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(allocated_amount), 0.0) FROM payment_allocations WHERE invoice_voucher_id = ?"
    )
    .bind(&payment.invoice_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let invoice_total: f64 = sqlx::query_scalar(
        "SELECT ROUND(COALESCE(v.subtotal, v.total_amount, 0.0) - COALESCE(v.discount_amount, 0.0) + COALESCE(v.tax_amount, COALESCE(SUM(vi.tax_amount), 0.0), 0.0), 2)
         FROM vouchers v
         LEFT JOIN voucher_items vi ON v.id = vi.voucher_id
         WHERE v.id = ?
         GROUP BY v.id",
    )
    .bind(&payment.invoice_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let status = if invoice_total > 0.0 && total_allocated >= invoice_total - 0.01 {
        "paid"
    } else if total_allocated > 0.0 {
        "partially_paid"
    } else {
        "unpaid"
    };

    sqlx::query("UPDATE vouchers SET payment_status = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
        .bind(status)
        .bind(&payment.invoice_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // If this invoice belongs to a service order, keep advance totals synced in case an advance receipt was edited
    let linked_service_order_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM service_orders WHERE final_invoice_id = ? AND deleted_at IS NULL LIMIT 1",
    )
    .bind(&payment.invoice_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    if let Some(so_id) = linked_service_order_id {
        crate::commands::service_orders::sync_service_order_advance_totals_in_tx(&mut tx, &so_id)
            .await?;
    }

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(())
}
