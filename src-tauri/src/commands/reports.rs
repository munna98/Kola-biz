use crate::company_db::DbRegistry;
use chrono;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::State;

// ============= TRIAL BALANCE =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct TrialBalanceRow {
    pub account_code: String,
    pub account_name: String,
    pub debit: f64,
    pub credit: f64,
}

#[tauri::command]
pub async fn get_trial_balance(
    registry: State<'_, Arc<DbRegistry>>,
    from_date: Option<String>,
    to_date: String,
) -> Result<Vec<TrialBalanceRow>, String> {
    let pool = registry.active_pool().await?;
    let date_filter = if let Some(from) = from_date {
        format!(
            "AND v.voucher_date >= '{}' AND v.voucher_date <= '{}'",
            from, to_date
        )
    } else {
        format!("AND v.voucher_date <= '{}'", to_date)
    };

    let query = format!(
        "SELECT 
            coa.account_code,
            coa.account_name,
            COALESCE(SUM(je.debit), 0) as debit,
            COALESCE(SUM(je.credit), 0) as credit
        FROM chart_of_accounts coa
        LEFT JOIN journal_entries je ON coa.id = je.account_id
        LEFT JOIN vouchers v ON je.voucher_id = v.id
        WHERE coa.is_active = 1 AND v.deleted_at IS NULL {}
        GROUP BY coa.id, coa.account_code, coa.account_name
        HAVING debit > 0 OR credit > 0
        ORDER BY coa.account_code ASC",
        date_filter
    );

    sqlx::query_as::<_, TrialBalanceRow>(&query)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())
}

// ============= LEDGER REPORT =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct LedgerEntry {
    pub id: String,
    pub date: String,
    pub voucher_no: String,
    pub voucher_type: String,
    pub narration: String,
    pub debit: f64,
    pub credit: f64,
    pub balance: f64,
    pub foreign_debit: f64,
    pub foreign_credit: f64,
    pub foreign_balance: f64,
    pub currency_code: String,
    pub currency_symbol: String,
}

#[derive(Serialize, Deserialize)]
pub struct LedgerReport {
    pub entries: Vec<LedgerEntry>,
    pub opening_balance: f64,
    pub closing_balance: f64,
    pub foreign_opening_balance: f64,
    pub foreign_closing_balance: f64,
    pub foreign_currency_code: String,
    pub foreign_currency_symbol: String,
}

#[tauri::command]
pub async fn get_ledger_report(
    registry: State<'_, Arc<DbRegistry>>,
    account_id: String,
    from_date: Option<String>,
    to_date: String,
) -> Result<LedgerReport, String> {
    let pool = registry.active_pool().await?;

    // 1. Determine if this is the OB Adjustment account (3004)
    let account_code: String = sqlx::query_scalar(
        "SELECT account_code FROM chart_of_accounts WHERE id = ?"
    )
    .bind(&account_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| format!("Failed to fetch account {}: {}", account_id, e))?;

    let is_ob_adjustment_account = account_code == "3004";

    // For all regular accounts (customers, suppliers, etc.) opening balances are entered
    // as opening_balance vouchers — the coa.opening_balance field is NOT used.
    // We always start from 0 and include ALL voucher types (including opening_balance)
    // in the running sum, which matches get_account_balance_info behaviour.
    // The 3004 account is the balancing side of OB vouchers so it is unchanged.
    let mut running_balance = 0.0_f64;

    // 2. Sum ALL prior transactions (before from_date), including opening_balance vouchers
    if let Some(ref from) = from_date {
        let before_query =
            "SELECT CAST(COALESCE(SUM(je.debit), 0) AS REAL), CAST(COALESCE(SUM(je.credit), 0) AS REAL)
             FROM journal_entries je
             JOIN vouchers v ON je.voucher_id = v.id
             WHERE je.account_id = ? AND v.voucher_date < ? AND v.deleted_at IS NULL";

        let balance_before: Option<(f64, f64)> = sqlx::query_as(before_query)
            .bind(&account_id)
            .bind(from)
            .fetch_optional(&pool)
            .await
            .map_err(|e| e.to_string())?;

        if let Some((dr, cr)) = balance_before {
            running_balance += dr - cr;
        }
    }

    let report_opening_balance = running_balance;

    let date_filter = if let Some(ref from) = from_date {
        format!(
            "AND v.voucher_date >= '{}' AND v.voucher_date <= '{}'",
            from, to_date
        )
    } else {
        format!("AND v.voucher_date <= '{}'", to_date)
    };

    // No longer excluding opening_balance vouchers from the entries list.
    // They are shown as line items in the ledger (dated on the OB voucher date)
    // and are included in the running balance — consistent with get_account_balance_info.
    let ob_voucher_filter = "";

    // --- Foreign currency opening balance (sum of foreign amounts before from_date) ---
    let (foreign_opening_balance, foreign_opening_code, foreign_opening_symbol) =
        if let Some(ref from) = from_date {
            let row: Option<(f64, f64, String, String)> = sqlx::query_as(
                "SELECT 
                    CAST(COALESCE(SUM(je.foreign_debit), 0) AS REAL),
                    CAST(COALESCE(SUM(je.foreign_credit), 0) AS REAL),
                    COALESCE(MAX(cur.code), ''),
                    COALESCE(MAX(cur.symbol), '')
                 FROM journal_entries je
                 JOIN vouchers v ON je.voucher_id = v.id
                 LEFT JOIN currencies cur ON je.currency_id = cur.id
                 WHERE je.account_id = ? AND v.voucher_date < ? AND v.deleted_at IS NULL
                   AND (je.foreign_debit > 0 OR je.foreign_credit > 0)",
            )
            .bind(&account_id)
            .bind(from)
            .fetch_optional(&pool)
            .await
            .map_err(|e| e.to_string())?;

            if let Some((fd, fc, code, sym)) = row {
                (fd - fc, code, sym)
            } else {
                (0.0, String::new(), String::new())
            }
        } else {
            (0.0, String::new(), String::new())
        };

    // 3. Fetch transactions in period
    let query = format!(
        "SELECT 
            v.id,
            v.voucher_date as date,
            v.voucher_no,
            v.voucher_type,
            COALESCE(NULLIF(je.narration, ''), NULLIF(v.narration, ''), '') as narration,
            CAST(je.debit AS REAL) as debit,
            CAST(je.credit AS REAL) as credit,
            0.0 as balance,
            COALESCE(je.foreign_debit, 0) as foreign_debit,
            COALESCE(je.foreign_credit, 0) as foreign_credit,
            0.0 as foreign_balance,
            COALESCE(cur.code, '') as currency_code,
            COALESCE(cur.symbol, '') as currency_symbol
        FROM journal_entries je
        JOIN vouchers v ON je.voucher_id = v.id
        LEFT JOIN currencies cur ON je.currency_id = cur.id
        WHERE je.account_id = ? AND v.deleted_at IS NULL
          {}
          {}
        ORDER BY v.voucher_date ASC, v.id ASC",
        ob_voucher_filter,
        date_filter
    );

    let mut entries: Vec<LedgerEntry> = sqlx::query_as(&query)
        .bind(&account_id)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

    // 4. Compute running INR balance and foreign running balance
    let mut foreign_running = foreign_opening_balance;
    for entry in &mut entries {
        running_balance += entry.debit - entry.credit;
        entry.balance = running_balance;
        foreign_running += entry.foreign_debit - entry.foreign_credit;
        entry.foreign_balance = foreign_running;
    }

    let linked_currency: Option<(String, String)> = sqlx::query_as(
        "SELECT cur.code, COALESCE(cur.symbol, cur.code) as symbol
         FROM chart_of_accounts coa
         LEFT JOIN customers c ON coa.party_id = c.id AND coa.party_type = 'customer'
         LEFT JOIN suppliers s ON coa.party_id = s.id AND coa.party_type = 'supplier'
         JOIN currencies cur ON cur.id = COALESCE(c.currency, s.currency)
         WHERE coa.id = ?"
    )
    .bind(&account_id)
    .fetch_optional(&pool)
    .await
    .unwrap_or(None);

    let (default_code, default_symbol) = match linked_currency {
        Some((code, sym)) => (code, sym),
        None => (String::new(), String::new()),
    };

    // Detect dominant foreign currency
    let (dominant_currency_code, dominant_currency_symbol) = entries
        .iter()
        .find(|e| !e.currency_code.is_empty())
        .map(|e| (e.currency_code.clone(), e.currency_symbol.clone()))
        .unwrap_or_else(|| {
            if !foreign_opening_code.is_empty() {
                (foreign_opening_code, foreign_opening_symbol)
            } else {
                (default_code, default_symbol)
            }
        });

    Ok(LedgerReport {
        entries,
        opening_balance: report_opening_balance,
        closing_balance: running_balance,
        foreign_opening_balance,
        foreign_closing_balance: foreign_running,
        foreign_currency_code: dominant_currency_code,
        foreign_currency_symbol: dominant_currency_symbol,
    })
}

// ============= BALANCE SHEET =============
fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

pub async fn get_stock_value_as_of_date(
    pool: &sqlx::SqlitePool,
    as_of_date: &str,
    is_opening: bool,
) -> Result<f64, String> {
    get_stock_value_for_period(pool, as_of_date, as_of_date, is_opening).await
}

pub async fn get_stock_value_for_period(
    pool: &sqlx::SqlitePool,
    from_date: &str,
    to_date: &str,
    is_opening: bool,
) -> Result<f64, String> {
    let date_condition = if is_opening {
        "v.voucher_date < ? OR (v.voucher_type = 'opening_stock' AND v.voucher_date <= ?)"
    } else {
        "v.voucher_date <= ?"
    };

    let query = format!(
        "SELECT 
            p.id,
            COALESCE(SUM(CASE WHEN sm.movement_type = 'IN' THEN sm.quantity ELSE -sm.quantity END), 0) as net_qty,
            COALESCE(
                (
                    SELECT CASE WHEN SUM(sm_in.quantity) > 0 THEN SUM(sm_in.cost_amount) / SUM(sm_in.quantity) ELSE NULL END
                    FROM stock_movements sm_in
                    JOIN vouchers v_in ON sm_in.voucher_id = v_in.id
                    WHERE sm_in.product_id = p.id
                      AND sm_in.movement_type = 'IN'
                      AND v_in.voucher_type IN ('purchase_invoice', 'opening_stock', 'stock_journal')
                      AND v_in.deleted_at IS NULL
                      AND ({})
                ),
                p.purchase_rate,
                0.0
            ) as unit_cost
        FROM products p
        JOIN stock_movements sm ON p.id = sm.product_id
        JOIN vouchers v ON sm.voucher_id = v.id AND v.deleted_at IS NULL AND ({})
        WHERE p.deleted_at IS NULL
        GROUP BY p.id
        HAVING net_qty != 0",
        date_condition, date_condition
    );

    let rows: Vec<(String, f64, f64)> = if is_opening {
        sqlx::query_as(&query)
            .bind(from_date)
            .bind(to_date)
            .bind(from_date)
            .bind(to_date)
            .fetch_all(pool)
            .await
            .map_err(|e| e.to_string())?
    } else {
        sqlx::query_as(&query)
            .bind(to_date)
            .bind(to_date)
            .fetch_all(pool)
            .await
            .map_err(|e| e.to_string())?
    };

    let mut total_value = 0.0;
    for (_id, qty, cost) in rows {
        total_value += qty * cost;
    }

    Ok(round2(total_value))
}

// ============= BALANCE SHEET =============
#[derive(Serialize, Deserialize)]
pub struct BSAccount {
    pub id: String,
    pub account_name: String,
    pub account_code: String,
    pub account_group: String,
    pub amount: f64,
}

#[derive(Serialize, Deserialize)]
pub struct BalanceSheetData {
    pub groups: Vec<crate::commands::accounts::AccountGroup>,
    pub assets: Vec<BSAccount>,
    pub liabilities: Vec<BSAccount>,
    pub equity: Vec<BSAccount>,
    pub total_assets: f64,
    pub total_liabilities: f64,
    pub total_equity: f64,
}

#[tauri::command]
pub async fn get_balance_sheet(
    registry: State<'_, Arc<DbRegistry>>,
    as_on_date: String,
) -> Result<BalanceSheetData, String> {
    let pool = registry.active_pool().await?;

    let groups = sqlx::query_as::<_, crate::commands::accounts::AccountGroup>(
        "SELECT id, name, account_type, parent_group_id, COALESCE(is_system, 0) as is_system, base_type, is_active, created_at FROM account_groups WHERE is_active = 1"
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    let closing_stock_asset = get_stock_value_as_of_date(&pool, &as_on_date, false).await?;

    let query = "
        SELECT 
            coa.id,
            coa.account_name,
            coa.account_code,
            coa.account_type,
            coa.account_group,
            CAST(COALESCE(coa.opening_balance, 0) AS REAL) as opening_balance,
            COALESCE(coa.opening_balance_type, 'Dr') as opening_balance_type,
            CAST(COALESCE(SUM(je.debit), 0) AS REAL) as total_debit,
            CAST(COALESCE(SUM(je.credit), 0) AS REAL) as total_credit,
            CAST(COALESCE(SUM(CASE WHEN je.voucher_type = 'opening_balance' THEN 1 ELSE 0 END), 0) AS INTEGER) as ob_voucher_count
        FROM chart_of_accounts coa
        LEFT JOIN (
            SELECT je.account_id, je.debit, je.credit, v.voucher_type
            FROM journal_entries je
            JOIN vouchers v ON je.voucher_id = v.id
            WHERE v.deleted_at IS NULL AND v.voucher_date <= ?
        ) je ON coa.id = je.account_id
        WHERE coa.deleted_at IS NULL
        GROUP BY coa.id
    ";

    let rows = sqlx::query_as::<_, (String, String, String, String, String, f64, String, f64, f64, i32)>(query)
        .bind(&as_on_date)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

    let mut assets = Vec::new();
    let mut liabilities = Vec::new();
    let mut equity = Vec::new();
    let mut total_assets = 0.0;
    let mut total_liabilities = 0.0;
    let mut total_equity = 0.0;

    let mut gl_inventory_balance = 0.0;
    let mut gl_net_profit = 0.0;

    for (id, name, code, acc_type, group_name, op_bal, op_type, dr, cr, ob_voucher_count) in rows {
        // If an OB voucher exists in journal_entries for this account, dr/cr already includes the opening balance.
        // So effective op_bal is 0 to avoid double counting coa.opening_balance.
        let effective_op_bal = if ob_voucher_count > 0 { 0.0 } else { op_bal };

        if acc_type == "Income" {
            let inc_op = if op_type == "Cr" { effective_op_bal } else { -effective_op_bal };
            gl_net_profit += cr - dr + inc_op;
            continue;
        } else if acc_type == "Expense" {
            let exp_op = if op_type == "Dr" { effective_op_bal } else { -effective_op_bal };
            gl_net_profit -= dr - cr + exp_op;
            continue;
        }

        let mut balance = if acc_type == "Asset" {
            if op_type == "Dr" {
                dr - cr + effective_op_bal
            } else {
                dr - cr - effective_op_bal
            }
        } else if acc_type == "Liability" || acc_type == "Equity" {
            if op_type == "Cr" {
                cr - dr + effective_op_bal
            } else {
                cr - dr - effective_op_bal
            }
        } else {
            0.0
        };

        // Capture GL Inventory balance before overriding with physical stock value
        if code == "1004" || (acc_type == "Asset" && name == "Inventory") {
            gl_inventory_balance = balance;
            balance = closing_stock_asset;
        }

        // Skip zero balances
        if balance.abs() < 0.01 {
            continue;
        }

        let account = BSAccount {
            id,
            account_name: name,
            account_code: code,
            account_group: group_name,
            amount: round2(balance),
        };

        match acc_type.as_str() {
            "Asset" => {
                total_assets += balance;
                assets.push(account);
            }
            "Liability" => {
                total_liabilities += balance;
                liabilities.push(account);
            }
            "Equity" => {
                total_equity += balance;
                equity.push(account);
            }
            _ => {}
        }
    }

    // Ensure Inventory Asset is present if closing_stock_asset > 0
    if closing_stock_asset >= 0.01 && !assets.iter().any(|a| a.account_code == "1004" || a.account_name == "Inventory") {
        total_assets += closing_stock_asset;
        assets.push(BSAccount {
            id: "INVENTORY_ASSET".to_string(),
            account_name: "Inventory".to_string(),
            account_code: "1004".to_string(),
            account_group: "Inventory".to_string(),
            amount: closing_stock_asset,
        });
    }

    // Calculate Inventory Valuation Delta: delta = closing_stock_asset - gl_inventory_balance
    // Adjust GL Net Profit by delta so Total Assets = Total Liabilities + Total Equity holds mathematically
    let inventory_delta = closing_stock_asset - gl_inventory_balance;
    let net_profit = round2(gl_net_profit + inventory_delta);

    if net_profit.abs() >= 0.01 {
        total_equity += net_profit;
        equity.push(BSAccount {
            id: "NET_PROFIT".to_string(),
            account_name: "Net Profit for the Period".to_string(),
            account_code: "NET_PROFIT".to_string(),
            account_group: "Reserves & Surplus".to_string(),
            amount: net_profit,
        });
    }

    Ok(BalanceSheetData {
        groups,
        assets,
        liabilities,
        equity,
        total_assets: round2(total_assets),
        total_liabilities: round2(total_liabilities),
        total_equity: round2(total_equity),
    })
}

// ============= PROFIT & LOSS =============
#[derive(Serialize, Deserialize)]
pub struct ProfitLossData {
    pub groups: Vec<crate::commands::accounts::AccountGroup>,
    pub income: Vec<PLAccount>,
    pub expenses: Vec<PLAccount>,
    pub direct_expenses: Vec<PLAccount>,
    pub total_income: f64,
    pub total_expenses: f64,
    pub opening_stock: f64,
    pub purchases: f64,
    pub closing_stock: f64,
    pub cogs: f64,
    pub cogs_from_gl: f64,
    pub gross_profit: f64,
    pub net_profit: f64,
}

#[derive(Serialize, Deserialize)]
pub struct PLAccount {
    pub id: String,
    pub account_name: String,
    pub account_code: String,
    pub account_group: String,
    pub amount: f64,
}

fn is_direct_expense_group(group_name: &str, groups: &[crate::commands::accounts::AccountGroup]) -> bool {
    let g_lower = group_name.to_lowercase();
    if g_lower == "purchase accounts" || g_lower == "cost of sales" || g_lower == "direct expenses" {
        return true;
    }
    let mut current_name = group_name;
    while let Some(g) = groups.iter().find(|x| x.name.eq_ignore_ascii_case(current_name)) {
        if let Some(ref parent_id) = g.parent_group_id {
            if let Some(parent) = groups.iter().find(|x| &x.id == parent_id) {
                let p_lower = parent.name.to_lowercase();
                if p_lower == "purchase accounts" || p_lower == "cost of sales" || p_lower == "direct expenses" {
                    return true;
                }
                current_name = &parent.name;
                continue;
            }
        }
        break;
    }
    false
}

#[tauri::command]
pub async fn get_profit_loss(
    registry: State<'_, Arc<DbRegistry>>,
    from_date: String,
    to_date: String,
) -> Result<ProfitLossData, String> {
    let pool = registry.active_pool().await?;

    let groups = sqlx::query_as::<_, crate::commands::accounts::AccountGroup>(
        "SELECT id, name, account_type, parent_group_id, COALESCE(is_system, 0) as is_system, base_type, is_active, created_at FROM account_groups WHERE is_active = 1"
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| e.to_string())?;

    let opening_stock = get_stock_value_for_period(&pool, &from_date, &from_date, true).await?;
    let closing_stock = get_stock_value_for_period(&pool, &to_date, &to_date, false).await?;

    let query = "
        SELECT 
            coa.id,
            coa.account_name,
            coa.account_code,
            coa.account_type,
            coa.account_group,
            CAST(COALESCE(SUM(je.debit), 0) AS REAL) as dr,
            CAST(COALESCE(SUM(je.credit), 0) AS REAL) as cr
        FROM chart_of_accounts coa
        JOIN journal_entries je ON coa.id = je.account_id
        JOIN vouchers v ON je.voucher_id = v.id
        WHERE v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
        AND v.voucher_type != 'opening_balance'
        AND coa.account_type IN ('Income', 'Expense')
        GROUP BY coa.id
    ";

    let rows = sqlx::query_as::<_, (String, String, String, String, String, f64, f64)>(query)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

    let period_purchases_sm: f64 = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(
            CASE 
                WHEN sm.movement_type = 'IN' THEN sm.cost_amount 
                WHEN sm.movement_type = 'OUT' AND v.voucher_type = 'purchase_return' THEN -sm.cost_amount
                ELSE 0.0 
            END
         ), 0.0) AS REAL)
         FROM stock_movements sm
         JOIN vouchers v ON sm.voucher_id = v.id
         WHERE v.voucher_type IN ('purchase', 'purchase_invoice', 'purchase_return')
           AND v.voucher_date >= ? AND v.voucher_date <= ?
           AND v.deleted_at IS NULL"
    )
    .bind(&from_date)
    .bind(&to_date)
    .fetch_one(&pool)
    .await
    .unwrap_or(0.0);

    let period_purchases_vouchers: f64 = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(
            CASE 
                WHEN v.voucher_type IN ('purchase', 'purchase_invoice') THEN v.total_amount
                WHEN v.voucher_type = 'purchase_return' THEN -v.total_amount
                ELSE 0.0
            END
         ), 0.0) AS REAL)
         FROM vouchers v
         WHERE v.voucher_type IN ('purchase', 'purchase_invoice', 'purchase_return')
           AND v.voucher_date >= ? AND v.voucher_date <= ?
           AND v.deleted_at IS NULL"
    )
    .bind(&from_date)
    .bind(&to_date)
    .fetch_one(&pool)
    .await
    .unwrap_or(0.0);

    let period_purchases = if period_purchases_sm > 0.0 {
        period_purchases_sm
    } else {
        period_purchases_vouchers
    };

    let update_cost_enabled: bool = sqlx::query_scalar::<_, String>(
        "SELECT setting_value FROM app_settings WHERE setting_key = 'update_payment_to_product_cost'",
    )
    .fetch_optional(&pool)
    .await
    .ok()
    .flatten()
    .map(|v| v == "true" || v == "\"true\"")
    .unwrap_or(false);

    let mut product_payment_costs: std::collections::HashMap<String, (String, String, String, String, f64)> = std::collections::HashMap::new();

    if update_cost_enabled {
        let pmt_rows = sqlx::query_as::<_, (String, String, String, String, String, f64)>(
            "SELECT 
                COALESCE(NULLIF(vi.ledger_id, ''), NULLIF(coa_fallback.id, ''), NULLIF(coa_desc.id, ''), '') as acc_id,
                COALESCE(NULLIF(coa_direct.account_name, ''), NULLIF(coa_fallback.account_name, ''), NULLIF(coa_desc.account_name, ''), NULLIF(vi.description, ''), 'Direct Expenses') as acc_name,
                COALESCE(NULLIF(coa_direct.account_code, ''), NULLIF(coa_fallback.account_code, ''), NULLIF(coa_desc.account_code, ''), '') as acc_code,
                COALESCE(NULLIF(coa_direct.account_group, ''), NULLIF(coa_fallback.account_group, ''), NULLIF(coa_desc.account_group, ''), 'Direct Expenses') as acc_group,
                COALESCE(NULLIF(coa_direct.account_type, ''), NULLIF(coa_fallback.account_type, ''), NULLIF(coa_desc.account_type, ''), 'Expense') as acc_type,
                CAST(COALESCE(SUM(vi.amount * COALESCE(NULLIF(v.exchange_rate, 0.0), 1.0)), 0.0) AS REAL) as total_amt
             FROM voucher_items vi
             JOIN vouchers v ON vi.voucher_id = v.id
             LEFT JOIN chart_of_accounts coa_direct ON vi.ledger_id = coa_direct.id
             LEFT JOIN chart_of_accounts coa_fallback ON coa_fallback.account_name = vi.description AND coa_fallback.is_active = 1
             LEFT JOIN chart_of_accounts coa_desc ON vi.description = coa_desc.id
             WHERE v.voucher_type = 'payment'
               AND v.voucher_date >= ? AND v.voucher_date <= ?
               AND v.deleted_at IS NULL
               AND vi.product_id IS NOT NULL AND vi.product_id != ''
             GROUP BY COALESCE(NULLIF(vi.ledger_id, ''), NULLIF(coa_fallback.id, ''), NULLIF(coa_desc.id, ''), vi.description)"
        )
        .bind(&from_date)
        .bind(&to_date)
        .fetch_all(&pool)
        .await
        .unwrap_or_default();

        for (acc_id, acc_name, acc_code, acc_group, acc_type, total_amt) in pmt_rows {
            if total_amt.abs() >= 0.01 {
                let key = if !acc_id.is_empty() { acc_id.clone() } else { acc_name.clone() };
                product_payment_costs.insert(key, (acc_name, acc_code, acc_group, acc_type, total_amt));
            }
        }
    }

    let mut income = Vec::new();
    let mut expenses = Vec::new();
    let mut direct_expenses = Vec::new();
    let mut total_income = 0.0;
    let mut gl_purchases = 0.0;
    let mut gl_direct_expenses = 0.0;
    let mut cogs_from_gl = 0.0;
    let mut total_operating_expenses = 0.0;

    for (id, name, code, acc_type, group_name, dr, cr) in rows {
        if acc_type == "Income" {
            let amount = cr - dr;
            if amount.abs() >= 0.01 {
                total_income += amount;
                income.push(PLAccount {
                    id,
                    account_name: name,
                    account_code: code,
                    account_group: group_name,
                    amount: round2(amount),
                });
            }
        } else if code == "5002" {
            let amount = dr - cr;
            cogs_from_gl += amount;
        } else if code == "5001" || code == "5003" || group_name.eq_ignore_ascii_case("purchase accounts") {
            let amount = dr - cr;
            gl_purchases += amount;
        } else if is_direct_expense_group(&group_name, &groups) || code == "6010" {
            let amount = dr - cr;
            gl_direct_expenses += amount;
            if amount.abs() >= 0.01 {
                direct_expenses.push(PLAccount {
                    id: id.clone(),
                    account_name: name.clone(),
                    account_code: code,
                    account_group: group_name,
                    amount: round2(amount),
                });
            }
            if update_cost_enabled {
                if product_payment_costs.contains_key(&id) {
                    product_payment_costs.remove(&id);
                } else if product_payment_costs.contains_key(&name) {
                    product_payment_costs.remove(&name);
                } else {
                    let k_opt = product_payment_costs.iter()
                        .find(|(_, (acc_n, _, _, _, _))| acc_n.eq_ignore_ascii_case(&name))
                        .map(|(k, _)| k.clone());
                    if let Some(k) = k_opt {
                        product_payment_costs.remove(&k);
                    }
                }
            }
        } else {
            let amount = dr - cr;
            let prod_cost = if update_cost_enabled {
                let k_opt = if product_payment_costs.contains_key(&id) {
                    Some(id.clone())
                } else if product_payment_costs.contains_key(&name) {
                    Some(name.clone())
                } else {
                    product_payment_costs.iter()
                        .find(|(_, (acc_n, _, _, _, _))| acc_n.eq_ignore_ascii_case(&name))
                        .map(|(k, _)| k.clone())
                };
                k_opt.and_then(|k| product_payment_costs.remove(&k)).map(|(_, _, _, _, amt)| amt).unwrap_or(0.0)
            } else {
                0.0
            };

            if prod_cost > 0.0 {
                let direct_amt = prod_cost.min(amount.max(0.0));
                let indirect_amt = amount - direct_amt;

                if direct_amt.abs() >= 0.01 {
                    gl_direct_expenses += direct_amt;
                    direct_expenses.push(PLAccount {
                        id: id.clone(),
                        account_name: name.clone(),
                        account_code: code.clone(),
                        account_group: "Direct Expenses".to_string(),
                        amount: round2(direct_amt),
                    });
                }

                if indirect_amt.abs() >= 0.01 {
                    total_operating_expenses += indirect_amt;
                    expenses.push(PLAccount {
                        id,
                        account_name: name,
                        account_code: code,
                        account_group: group_name,
                        amount: round2(indirect_amt),
                    });
                }
            } else {
                if amount.abs() >= 0.01 {
                    total_operating_expenses += amount;
                    expenses.push(PLAccount {
                        id,
                        account_name: name,
                        account_code: code,
                        account_group: group_name,
                        amount: round2(amount),
                    });
                }
            }
        }
    }

    if update_cost_enabled {
        for (acc_id, (acc_name, acc_code, acc_group, _acc_type, total_amt)) in product_payment_costs {
            if total_amt.abs() >= 0.01 {
                gl_direct_expenses += total_amt;
                let target_group = if is_direct_expense_group(&acc_group, &groups) {
                    acc_group
                } else {
                    "Direct Expenses".to_string()
                };
                direct_expenses.push(PLAccount {
                    id: if !acc_id.is_empty() { acc_id } else { acc_name.clone() },
                    account_name: acc_name,
                    account_code: acc_code,
                    account_group: target_group,
                    amount: round2(total_amt),
                });
            }
        }
    }

    let total_purchases = if period_purchases != 0.0 && gl_purchases == 0.0 {
        period_purchases
    } else {
        gl_purchases
    };

    // Calculate COGS and Gross Profit for Trading and Profit & Loss Account:
    // In standard accounting (Trading Account):
    // COGS = Opening Stock + Total Purchases + Direct Expenses - Closing Stock
    // Gross Profit = Total Revenue (Sales) - COGS
    // This guarantees that the Trading Account balances mathematically:
    // Debit Total (Opening + Purchases + Direct Expenses + Gross Profit) == Credit Total (Sales + Closing Stock)
    let cogs = round2((opening_stock + total_purchases + gl_direct_expenses - closing_stock).max(0.0));

    let gross_profit = round2(total_income - cogs);
    let total_expenses = round2(cogs + total_operating_expenses);
    let net_profit = round2(total_income - total_expenses);

    Ok(ProfitLossData {
        groups,
        income,
        expenses,
        direct_expenses,
        total_income: round2(total_income),
        total_expenses: round2(total_expenses),
        opening_stock: round2(opening_stock),
        purchases: round2(total_purchases),
        closing_stock: round2(closing_stock),
        cogs,
        cogs_from_gl: round2(cogs_from_gl),
        gross_profit,
        net_profit,
    })
}

// ============= CASH FLOW =============
#[derive(Serialize, Deserialize, Clone)]
pub struct CashFlowItem {
    #[serde(default)]
    pub key: String,
    pub description: String,
    pub amount: f64,
    #[serde(default)]
    pub count: i64,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct CashAccountBreakdown {
    pub account_id: String,
    pub account_name: String,
    pub account_code: String,
    pub account_group: String,
    pub opening_balance: f64,
    pub net_change: f64,
    pub closing_balance: f64,
    #[serde(default)]
    pub transaction_count: i64,
}

#[derive(Serialize, Deserialize)]
pub struct CashFlowData {
    pub operating_activities: Vec<CashFlowItem>,
    pub investing_activities: Vec<CashFlowItem>,
    pub financing_activities: Vec<CashFlowItem>,
    pub net_operating: f64,
    pub net_investing: f64,
    pub net_financing: f64,
    pub net_change: f64,
    pub opening_cash: f64,
    pub closing_cash: f64,
    pub breakdown: Vec<CashAccountBreakdown>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CashFlowDetailEntry {
    pub id: String,
    pub voucher_id: String,
    pub voucher_no: String,
    pub voucher_type: String,
    pub voucher_date: String,
    pub cash_account_id: String,
    pub cash_account_name: String,
    pub cash_account_group: String,
    pub party_name: Option<String>,
    pub opposing_account: Option<String>,
    pub narration: Option<String>,
    pub flow_type: String,
    pub activity_type: String,
    pub category: String,
    pub category_key: String,
    pub inflow: f64,
    pub outflow: f64,
    pub net_amount: f64,
    pub running_balance: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CashFlowDrilldownResponse {
    pub title: String,
    pub category_key: Option<String>,
    pub account_id: Option<String>,
    pub account_name: Option<String>,
    pub opening_balance: f64,
    pub total_inflow: f64,
    pub total_outflow: f64,
    pub net_change: f64,
    pub closing_balance: f64,
    pub count: usize,
    pub entries: Vec<CashFlowDetailEntry>,
}

#[tauri::command]
pub async fn get_cash_flow(
    registry: State<'_, Arc<DbRegistry>>,
    from_date: String,
    to_date: String,
) -> Result<CashFlowData, String> {
    let pool = registry.active_pool().await?;
    // Get opening date (day before from_date)
    let opening_date_obj =
        chrono::NaiveDate::parse_from_str(&from_date, "%Y-%m-%d").map_err(|e| e.to_string())?;
    let opening_date = (opening_date_obj - chrono::Duration::days(1)).to_string();

    // 1. Calculate Opening Cash & Cash Equivalents (Cash and Bank Accounts)
    let opening_cash_query = "
        SELECT CAST(COALESCE(SUM(je.debit - je.credit), 0) AS REAL)
        FROM journal_entries je
        JOIN vouchers v ON je.voucher_id = v.id
        JOIN chart_of_accounts coa ON je.account_id = coa.id
        WHERE (coa.account_group IN ('Cash', 'Bank Account') OR coa.account_name IN ('Cash', 'Bank Account'))
        AND v.voucher_date <= ? AND v.deleted_at IS NULL
    ";

    let opening_cash: f64 = sqlx::query_scalar(opening_cash_query)
        .bind(&opening_date)
        .fetch_one(&pool)
        .await
        .map_err(|e| e.to_string())?;

    // 2. Calculate Closing Cash & Cash Equivalents (Cash and Bank Accounts)
    let closing_cash_query = "
        SELECT CAST(COALESCE(SUM(je.debit - je.credit), 0) AS REAL)
        FROM journal_entries je
        JOIN vouchers v ON je.voucher_id = v.id
        JOIN chart_of_accounts coa ON je.account_id = coa.id
        WHERE (coa.account_group IN ('Cash', 'Bank Account') OR coa.account_name IN ('Cash', 'Bank Account'))
        AND v.voucher_date <= ? AND v.deleted_at IS NULL
    ";

    let closing_cash: f64 = sqlx::query_scalar(closing_cash_query)
        .bind(&to_date)
        .fetch_one(&pool)
        .await
        .map_err(|e| e.to_string())?;

    let opening_cash = round2(opening_cash);
    let closing_cash = round2(closing_cash);
    let net_change = round2(closing_cash - opening_cash);

    // 3. Operating Activities - Direct Cash / Bank Receipts and Disbursements

    // Cash / Bank received from customers (Cash sales & direct invoice collections)
    let cash_sales_query = "
        SELECT CAST(COALESCE(SUM(je.debit), 0) AS REAL), CAST(COUNT(DISTINCT v.id) AS INTEGER)
        FROM journal_entries je
        JOIN vouchers v ON je.voucher_id = v.id
        JOIN chart_of_accounts coa ON je.account_id = coa.id
        WHERE (coa.account_group IN ('Cash', 'Bank Account') OR coa.account_name IN ('Cash', 'Bank Account'))
        AND v.voucher_type IN ('sales_invoice', 'co_invoice')
        AND v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
    ";

    let (cash_sales, cash_sales_count): (f64, i64) = sqlx::query_as(cash_sales_query)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_one(&pool)
        .await
        .unwrap_or((0.0, 0));

    // Cash / Bank paid for purchases (Direct cash purchase invoices)
    let cash_purchases_query = "
        SELECT CAST(COALESCE(SUM(je.credit), 0) AS REAL), CAST(COUNT(DISTINCT v.id) AS INTEGER)
        FROM journal_entries je
        JOIN vouchers v ON je.voucher_id = v.id
        JOIN chart_of_accounts coa ON je.account_id = coa.id
        WHERE (coa.account_group IN ('Cash', 'Bank Account') OR coa.account_name IN ('Cash', 'Bank Account'))
        AND v.voucher_type = 'purchase_invoice'
        AND v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
    ";

    let (cash_purchases, cash_purchases_count): (f64, i64) = sqlx::query_as(cash_purchases_query)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_one(&pool)
        .await
        .unwrap_or((0.0, 0));

    // Cash / Bank received from debtors (Receipt vouchers)
    let debtor_payment_query = "
        SELECT CAST(COALESCE(SUM(je.debit), 0) AS REAL), CAST(COUNT(DISTINCT v.id) AS INTEGER)
        FROM journal_entries je
        JOIN vouchers v ON je.voucher_id = v.id
        JOIN chart_of_accounts coa ON je.account_id = coa.id
        WHERE (coa.account_group IN ('Cash', 'Bank Account') OR coa.account_name IN ('Cash', 'Bank Account'))
        AND v.voucher_type = 'receipt'
        AND v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
    ";

    let (debtor_payment, debtor_payment_count): (f64, i64) = sqlx::query_as(debtor_payment_query)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_one(&pool)
        .await
        .unwrap_or((0.0, 0));

    // Cash / Bank paid to creditors (Payment vouchers)
    let creditor_payment_query = "
        SELECT CAST(COALESCE(SUM(je.credit), 0) AS REAL), CAST(COUNT(DISTINCT v.id) AS INTEGER)
        FROM journal_entries je
        JOIN vouchers v ON je.voucher_id = v.id
        JOIN chart_of_accounts coa ON je.account_id = coa.id
        WHERE (coa.account_group IN ('Cash', 'Bank Account') OR coa.account_name IN ('Cash', 'Bank Account'))
        AND v.voucher_type = 'payment'
        AND v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
    ";

    let (creditor_payment, creditor_payment_count): (f64, i64) = sqlx::query_as(creditor_payment_query)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_one(&pool)
        .await
        .unwrap_or((0.0, 0));

    // Other operating expenses paid via cash / bank (Journal vouchers)
    let other_expenses_query = "
        SELECT CAST(COALESCE(SUM(je_cash.credit), 0) AS REAL), CAST(COUNT(DISTINCT v.id) AS INTEGER)
        FROM journal_entries je_cash
        JOIN vouchers v ON je_cash.voucher_id = v.id
        JOIN chart_of_accounts coa_cash ON je_cash.account_id = coa_cash.id
        JOIN journal_entries je_exp ON je_exp.voucher_id = v.id
        JOIN chart_of_accounts coa_exp ON je_exp.account_id = coa_exp.id
        WHERE (coa_cash.account_group IN ('Cash', 'Bank Account') OR coa_cash.account_name IN ('Cash', 'Bank Account'))
        AND coa_exp.account_type = 'Expense'
        AND v.voucher_type = 'journal'
        AND v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
    ";

    let (other_expenses, other_expenses_count): (f64, i64) = sqlx::query_as(other_expenses_query)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_one(&pool)
        .await
        .unwrap_or((0.0, 0));

    // Other operating income received via cash / bank (Journal vouchers)
    let other_income_query = "
        SELECT CAST(COALESCE(SUM(je_cash.debit), 0) AS REAL), CAST(COUNT(DISTINCT v.id) AS INTEGER)
        FROM journal_entries je_cash
        JOIN vouchers v ON je_cash.voucher_id = v.id
        JOIN chart_of_accounts coa_cash ON je_cash.account_id = coa_cash.id
        JOIN journal_entries je_inc ON je_inc.voucher_id = v.id
        JOIN chart_of_accounts coa_inc ON je_inc.account_id = coa_inc.id
        WHERE (coa_cash.account_group IN ('Cash', 'Bank Account') OR coa_cash.account_name IN ('Cash', 'Bank Account'))
        AND coa_inc.account_type = 'Income'
        AND v.voucher_type = 'journal'
        AND v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
    ";

    let (other_income, other_income_count): (f64, i64) = sqlx::query_as(other_income_query)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_one(&pool)
        .await
        .unwrap_or((0.0, 0));

    let mut operating_activities = vec![];
    let mut net_operating = 0.0;

    let cash_sales = round2(cash_sales);
    if cash_sales.abs() >= 0.01 {
        operating_activities.push(CashFlowItem {
            key: "cash_sales".to_string(),
            description: "Cash from Sales".to_string(),
            amount: cash_sales,
            count: cash_sales_count,
        });
        net_operating += cash_sales;
    }

    let debtor_payment = round2(debtor_payment);
    if debtor_payment.abs() >= 0.01 {
        operating_activities.push(CashFlowItem {
            key: "debtor_receipts".to_string(),
            description: "Cash received from Debtors".to_string(),
            amount: debtor_payment,
            count: debtor_payment_count,
        });
        net_operating += debtor_payment;
    }

    let cash_purchases = round2(cash_purchases);
    if cash_purchases.abs() >= 0.01 {
        operating_activities.push(CashFlowItem {
            key: "cash_purchases".to_string(),
            description: "Cash paid for Purchases".to_string(),
            amount: -cash_purchases,
            count: cash_purchases_count,
        });
        net_operating -= cash_purchases;
    }

    let creditor_payment = round2(creditor_payment);
    if creditor_payment.abs() >= 0.01 {
        operating_activities.push(CashFlowItem {
            key: "creditor_payments".to_string(),
            description: "Cash paid to Creditors".to_string(),
            amount: -creditor_payment,
            count: creditor_payment_count,
        });
        net_operating -= creditor_payment;
    }

    let other_expenses = round2(other_expenses);
    if other_expenses.abs() >= 0.01 {
        operating_activities.push(CashFlowItem {
            key: "other_expenses".to_string(),
            description: "Other Operating Expenses".to_string(),
            amount: -other_expenses,
            count: other_expenses_count,
        });
        net_operating -= other_expenses;
    }

    let other_income = round2(other_income);
    if other_income.abs() >= 0.01 {
        operating_activities.push(CashFlowItem {
            key: "other_income".to_string(),
            description: "Other Operating Income".to_string(),
            amount: other_income,
            count: other_income_count,
        });
        net_operating += other_income;
    }

    // 4. Investing Activities - Cash / Bank transactions involving Fixed Assets or Investments
    let investing_query = "
        SELECT CAST(COALESCE(SUM(je_cash.debit - je_cash.credit), 0) AS REAL), CAST(COUNT(DISTINCT v.id) AS INTEGER)
        FROM journal_entries je_cash
        JOIN vouchers v ON je_cash.voucher_id = v.id
        JOIN chart_of_accounts coa_cash ON je_cash.account_id = coa_cash.id
        JOIN journal_entries je_asset ON je_asset.voucher_id = v.id
        JOIN chart_of_accounts coa_asset ON je_asset.account_id = coa_asset.id
        WHERE (coa_cash.account_group IN ('Cash', 'Bank Account') OR coa_cash.account_name IN ('Cash', 'Bank Account'))
        AND coa_asset.account_type = 'Asset'
        AND coa_asset.account_group NOT IN ('Cash', 'Bank Account', 'Accounts Receivable', 'Inventory', 'Tax Receivable')
        AND coa_asset.account_name NOT IN ('Cash', 'Bank Account', 'Accounts Receivable', 'Inventory')
        AND v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
    ";

    let (raw_investing, investing_count): (f64, i64) = sqlx::query_as(investing_query)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_one(&pool)
        .await
        .unwrap_or((0.0, 0));

    let net_investing = round2(raw_investing);
    let mut investing_activities = vec![];
    if net_investing.abs() >= 0.01 {
        let desc = if net_investing > 0.0 {
            "Cash from Sale of Fixed Assets / Investments".to_string()
        } else {
            "Capital Expenditure / Purchase of Assets".to_string()
        };
        investing_activities.push(CashFlowItem {
            key: "investing".to_string(),
            description: desc,
            amount: net_investing,
            count: investing_count,
        });
    }

    // 5. Financing Activities - Cash / Bank transactions involving Equity, Loans, or Dividends
    let financing_query = "
        SELECT CAST(COALESCE(SUM(je_cash.debit - je_cash.credit), 0) AS REAL), CAST(COUNT(DISTINCT v.id) AS INTEGER)
        FROM journal_entries je_cash
        JOIN vouchers v ON je_cash.voucher_id = v.id
        JOIN chart_of_accounts coa_cash ON je_cash.account_id = coa_cash.id
        JOIN journal_entries je_fin ON je_fin.voucher_id = v.id
        JOIN chart_of_accounts coa_fin ON je_fin.account_id = coa_fin.id
        WHERE (coa_cash.account_group IN ('Cash', 'Bank Account') OR coa_cash.account_name IN ('Cash', 'Bank Account'))
        AND coa_fin.account_type IN ('Liability', 'Equity')
        AND coa_fin.account_group NOT IN ('Accounts Payable', 'Current Liabilities', 'Tax Payable', 'Duties & Taxes')
        AND coa_fin.account_name NOT IN ('Accounts Payable', 'Accounts Receivable')
        AND v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
    ";

    let (raw_financing, financing_count): (f64, i64) = sqlx::query_as(financing_query)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_one(&pool)
        .await
        .unwrap_or((0.0, 0));

    let net_financing = round2(raw_financing);
    let mut financing_activities = vec![];
    if net_financing.abs() >= 0.01 {
        let desc = if net_financing > 0.0 {
            "Proceeds from Loans / Capital Introduced".to_string()
        } else {
            "Repayment of Loans / Capital Withdrawn".to_string()
        };
        financing_activities.push(CashFlowItem {
            key: "financing".to_string(),
            description: desc,
            amount: net_financing,
            count: financing_count,
        });
    }

    // 6. Reconciliation: Ensure Operating + Investing + Financing exactly ties to Net Change in Cash
    let sum_activities = round2(net_operating + net_investing + net_financing);
    let discrepancy = round2(net_change - sum_activities);
    if discrepancy.abs() >= 0.01 {
        let discrepancy_count: i64 = sqlx::query_scalar("
            SELECT CAST(COUNT(DISTINCT v.id) AS INTEGER)
            FROM journal_entries je
            JOIN vouchers v ON je.voucher_id = v.id
            JOIN chart_of_accounts coa ON je.account_id = coa.id
            WHERE (coa.account_group IN ('Cash', 'Bank Account') OR coa.account_name IN ('Cash', 'Bank Account'))
            AND v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
            AND v.voucher_type NOT IN ('sales_invoice', 'co_invoice', 'receipt', 'purchase_invoice', 'payment')
        ")
        .bind(&from_date)
        .bind(&to_date)
        .fetch_one(&pool)
        .await
        .unwrap_or(1);

        operating_activities.push(CashFlowItem {
            key: "adjustments".to_string(),
            description: "Other Cash Flow / Working Capital Adjustments".to_string(),
            amount: discrepancy,
            count: discrepancy_count,
        });
        net_operating = round2(net_operating + discrepancy);
    }

    // 7. Breakdown of Cash & Cash Equivalents by Account (Cash in Hand vs Bank Accounts)
    let breakdown_query = "
        SELECT 
            coa.id,
            coa.account_name,
            coa.account_code,
            COALESCE(coa.account_group, 'Cash') as account_group,
            CAST(COALESCE(SUM(CASE WHEN v.voucher_date <= ? THEN je.debit - je.credit ELSE 0 END), 0) AS REAL) as opening_balance,
            CAST(COALESCE(SUM(CASE WHEN v.voucher_date >= ? AND v.voucher_date <= ? THEN je.debit - je.credit ELSE 0 END), 0) AS REAL) as net_change,
            CAST(COALESCE(SUM(CASE WHEN v.voucher_date <= ? THEN je.debit - je.credit ELSE 0 END), 0) AS REAL) as closing_balance,
            CAST(COUNT(DISTINCT CASE WHEN v.voucher_date >= ? AND v.voucher_date <= ? THEN v.id ELSE NULL END) AS INTEGER) as transaction_count
        FROM chart_of_accounts coa
        LEFT JOIN journal_entries je ON coa.id = je.account_id
        LEFT JOIN vouchers v ON je.voucher_id = v.id AND v.deleted_at IS NULL
        WHERE (coa.account_group IN ('Cash', 'Bank Account') OR coa.account_name IN ('Cash', 'Bank Account'))
          AND coa.deleted_at IS NULL
        GROUP BY coa.id, coa.account_name, coa.account_code, coa.account_group
        ORDER BY coa.account_group ASC, coa.account_name ASC
    ";

    let breakdown_rows: Vec<(String, String, String, String, f64, f64, f64, i64)> = sqlx::query_as(breakdown_query)
        .bind(&opening_date)
        .bind(&from_date)
        .bind(&to_date)
        .bind(&to_date)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

    let mut breakdown: Vec<CashAccountBreakdown> = breakdown_rows
        .iter()
        .filter(|(_, _, _, _, op, chg, cl, cnt)| op.abs() >= 0.005 || chg.abs() >= 0.005 || cl.abs() >= 0.005 || *cnt > 0)
        .map(|(id, name, code, group, op, chg, cl, cnt)| CashAccountBreakdown {
            account_id: id.clone(),
            account_name: name.clone(),
            account_code: code.clone(),
            account_group: group.clone(),
            opening_balance: round2(*op),
            net_change: round2(*chg),
            closing_balance: round2(*cl),
            transaction_count: *cnt,
        })
        .collect();

    if breakdown.is_empty() {
        breakdown = breakdown_rows
            .into_iter()
            .map(|(id, name, code, group, op, chg, cl, cnt)| CashAccountBreakdown {
                account_id: id,
                account_name: name,
                account_code: code,
                account_group: group,
                opening_balance: round2(op),
                net_change: round2(chg),
                closing_balance: round2(cl),
                transaction_count: cnt,
            })
            .collect();
    }

    Ok(CashFlowData {
        operating_activities,
        investing_activities,
        financing_activities,
        net_operating: round2(net_operating),
        net_investing,
        net_financing,
        net_change,
        opening_cash,
        closing_cash,
        breakdown,
    })
}

#[tauri::command]
pub async fn get_cash_flow_drilldown(
    registry: State<'_, Arc<DbRegistry>>,
    from_date: String,
    to_date: String,
    category_key: Option<String>,
    account_id: Option<String>,
) -> Result<CashFlowDrilldownResponse, String> {
    let pool = registry.active_pool().await?;
    let opening_date_obj =
        chrono::NaiveDate::parse_from_str(&from_date, "%Y-%m-%d").map_err(|e| e.to_string())?;
    let opening_date = (opening_date_obj - chrono::Duration::days(1)).to_string();

    // 1. Fetch account info if filtering by specific account
    let target_account_name = if let Some(ref acc_id) = account_id {
        sqlx::query_scalar::<_, String>("SELECT account_name FROM chart_of_accounts WHERE id = ?")
            .bind(acc_id)
            .fetch_optional(&pool)
            .await
            .unwrap_or(None)
    } else {
        None
    };

    // 2. Calculate Opening Balance for the relevant scope
    let opening_balance: f64 = if let Some(ref acc_id) = account_id {
        sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(je.debit - je.credit), 0) AS REAL)
             FROM journal_entries je
             JOIN vouchers v ON je.voucher_id = v.id
             WHERE je.account_id = ? AND v.voucher_date <= ? AND v.deleted_at IS NULL"
        )
        .bind(acc_id)
        .bind(&opening_date)
        .fetch_one(&pool)
        .await
        .unwrap_or(0.0)
    } else if category_key.is_some() && category_key.as_deref() != Some("all") {
        0.0
    } else {
        sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(je.debit - je.credit), 0) AS REAL)
             FROM journal_entries je
             JOIN vouchers v ON je.voucher_id = v.id
             JOIN chart_of_accounts coa ON je.account_id = coa.id
             WHERE (coa.account_group IN ('Cash', 'Bank Account') OR coa.account_name IN ('Cash', 'Bank Account'))
             AND v.voucher_date <= ? AND v.deleted_at IS NULL"
        )
        .bind(&opening_date)
        .fetch_one(&pool)
        .await
        .unwrap_or(0.0)
    };

    // 3. Title determination
    let title = if let Some(ref acc_name) = target_account_name {
        format!("{} — Cash Movement Statement", acc_name)
    } else {
        match category_key.as_deref() {
            Some("cash_sales") => "Cash from Sales".to_string(),
            Some("debtor_receipts") => "Cash received from Debtors".to_string(),
            Some("cash_purchases") => "Cash paid for Purchases".to_string(),
            Some("creditor_payments") => "Cash paid to Creditors".to_string(),
            Some("other_expenses") => "Other Operating Expenses".to_string(),
            Some("other_income") => "Other Operating Income".to_string(),
            Some("investing") => "Cash Flow from Investing Activities".to_string(),
            Some("financing") => "Cash Flow from Financing Activities".to_string(),
            Some("adjustments") => "Other Cash Flow / Adjustments".to_string(),
            _ => "All Cash Flow Movements".to_string(),
        }
    };

    // 4. Fetch all cash journal entries in the period
    #[derive(sqlx::FromRow)]
    struct RawCashJe {
        je_id: String,
        voucher_id: String,
        voucher_no: String,
        voucher_type: String,
        voucher_date: String,
        cash_account_id: String,
        cash_account_name: String,
        cash_account_group: String,
        party_name: Option<String>,
        narration: Option<String>,
        debit: f64,
        credit: f64,
    }

    let raw_cash_query = "
        SELECT 
            je.id as je_id,
            v.id as voucher_id,
            v.voucher_no,
            v.voucher_type,
            v.voucher_date,
            coa_cash.id as cash_account_id,
            coa_cash.account_name as cash_account_name,
            COALESCE(coa_cash.account_group, 'Cash') as cash_account_group,
            CASE 
                WHEN v.party_type = 'customer' THEN (SELECT name FROM customers WHERE id = v.party_id)
                WHEN v.party_type = 'supplier' THEN (SELECT name FROM suppliers WHERE id = v.party_id)
                ELSE NULL
            END as party_name,
            COALESCE(NULLIF(je.narration, ''), NULLIF(v.narration, ''), '') as narration,
            CAST(je.debit AS REAL) as debit,
            CAST(je.credit AS REAL) as credit
        FROM journal_entries je
        JOIN vouchers v ON je.voucher_id = v.id
        JOIN chart_of_accounts coa_cash ON je.account_id = coa_cash.id
        WHERE (coa_cash.account_group IN ('Cash', 'Bank Account') OR coa_cash.account_name IN ('Cash', 'Bank Account'))
          AND v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
          AND (je.debit > 0 OR je.credit > 0)
        ORDER BY v.voucher_date ASC, v.id ASC, je.id ASC
    ";

    let raw_entries: Vec<RawCashJe> = sqlx::query_as(raw_cash_query)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

    // 5. Fetch all other journal entries in these vouchers to identify opposing accounts
    #[derive(sqlx::FromRow, Clone)]
    struct RawOtherJe {
        voucher_id: String,
        account_id: String,
        account_name: String,
        account_type: String,
        account_group: String,
    }

    let raw_other_query = "
        SELECT 
            je_other.voucher_id,
            coa_other.id as account_id,
            coa_other.account_name,
            coa_other.account_type,
            COALESCE(coa_other.account_group, '') as account_group
        FROM journal_entries je_other
        JOIN chart_of_accounts coa_other ON je_other.account_id = coa_other.id
        JOIN vouchers v ON je_other.voucher_id = v.id
        WHERE v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
        ORDER BY je_other.voucher_id, je_other.id
    ";

    let other_rows: Vec<RawOtherJe> = sqlx::query_as(raw_other_query)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_all(&pool)
        .await
        .unwrap_or_default();

    let mut others_by_voucher: std::collections::HashMap<String, Vec<RawOtherJe>> = std::collections::HashMap::new();
    for row in other_rows {
        others_by_voucher.entry(row.voucher_id.clone()).or_default().push(row);
    }

    // 6. Categorize each cash journal entry
    let mut all_details = Vec::new();

    for je in raw_entries {
        let others = others_by_voucher.get(&je.voucher_id);
        let mut non_cash_others = Vec::new();
        let mut cash_others = Vec::new();
        if let Some(list) = others {
            for o in list {
                if o.account_id != je.cash_account_id {
                    let is_cash_equiv = o.account_group == "Cash"
                        || o.account_group == "Bank Account"
                        || o.account_name == "Cash"
                        || o.account_name == "Bank Account";
                    if is_cash_equiv {
                        cash_others.push(o);
                    } else {
                        non_cash_others.push(o);
                    }
                }
            }
        }

        let is_inflow = je.debit > 0.0;
        let inflow = round2(je.debit);
        let outflow = round2(je.credit);
        let net_amount = round2(inflow - outflow);
        let flow_type = if is_inflow { "inflow".to_string() } else { "outflow".to_string() };

        let (category_key_str, category_str, activity_type_str, mut opposing_acc) = match je.voucher_type.as_str() {
            "sales_invoice" | "co_invoice" => {
                let name = je.party_name.as_deref().unwrap_or("Sales");
                ("cash_sales", "Cash from Sales", "operating", format!("Sales ({})", name))
            },
            "receipt" => {
                let name = je.party_name.as_deref().unwrap_or("Debtor");
                ("debtor_receipts", "Cash received from Debtors", "operating", format!("Receipt ({})", name))
            },
            "purchase_invoice" => {
                let name = je.party_name.as_deref().unwrap_or("Purchases");
                ("cash_purchases", "Cash paid for Purchases", "operating", format!("Purchases ({})", name))
            },
            "payment" => {
                let name = je.party_name.as_deref().unwrap_or("Creditor / Expense");
                ("creditor_payments", "Cash paid to Creditors", "operating", format!("Payment ({})", name))
            },
            "journal" => {
                if let Some(exp) = non_cash_others.iter().find(|o| o.account_type == "Expense") {
                    ("other_expenses", "Other Operating Expenses", "operating", exp.account_name.clone())
                } else if let Some(inc) = non_cash_others.iter().find(|o| o.account_type == "Income") {
                    ("other_income", "Other Operating Income", "operating", inc.account_name.clone())
                } else if let Some(ast) = non_cash_others.iter().find(|o| {
                    o.account_type == "Asset"
                        && !["Cash", "Bank Account", "Accounts Receivable", "Inventory", "Tax Receivable"].contains(&o.account_group.as_str())
                        && !["Cash", "Bank Account", "Accounts Receivable", "Inventory"].contains(&o.account_name.as_str())
                }) {
                    let desc = if is_inflow { "Cash from Sale of Fixed Assets / Investments" } else { "Capital Expenditure / Purchase of Assets" };
                    ("investing", desc, "investing", ast.account_name.clone())
                } else if let Some(fin) = non_cash_others.iter().find(|o| {
                    ["Liability", "Equity"].contains(&o.account_type.as_str())
                        && !["Accounts Payable", "Current Liabilities", "Tax Payable", "Duties & Taxes"].contains(&o.account_group.as_str())
                        && !["Accounts Payable", "Accounts Receivable"].contains(&o.account_name.as_str())
                }) {
                    let desc = if is_inflow { "Proceeds from Loans / Capital Introduced" } else { "Repayment of Loans / Capital Withdrawn" };
                    ("financing", desc, "financing", fin.account_name.clone())
                } else if !cash_others.is_empty() {
                    let target_names = cash_others.iter().map(|c| c.account_name.as_str()).collect::<Vec<_>>().join(", ");
                    ("transfer", "Cash & Bank Transfer", "transfer", format!("Transfer: {}", target_names))
                } else {
                    let others_str = if !non_cash_others.is_empty() {
                        non_cash_others.iter().map(|o| o.account_name.as_str()).collect::<Vec<_>>().join(", ")
                    } else {
                        "General Adjustment".to_string()
                    };
                    ("adjustments", "Other Cash Flow / Adjustments", "operating", others_str)
                }
            },
            "sales_return" => {
                let name = je.party_name.as_deref().unwrap_or("Customer");
                ("adjustments", "Sales Return Cash Refund", "operating", format!("Sales Return ({})", name))
            },
            "purchase_return" => {
                let name = je.party_name.as_deref().unwrap_or("Supplier");
                ("adjustments", "Purchase Return Cash Refund", "operating", format!("Purchase Return ({})", name))
            },
            _ => {
                let others_str = if !non_cash_others.is_empty() {
                    non_cash_others.iter().map(|o| o.account_name.as_str()).collect::<Vec<_>>().join(", ")
                } else if !cash_others.is_empty() {
                    cash_others.iter().map(|o| o.account_name.as_str()).collect::<Vec<_>>().join(", ")
                } else {
                    je.voucher_type.clone()
                };
                ("adjustments", "Other Cash Flow / Adjustments", "operating", others_str)
            }
        };

        if opposing_acc.is_empty() && !non_cash_others.is_empty() {
            opposing_acc = non_cash_others[0].account_name.clone();
        }

        all_details.push(CashFlowDetailEntry {
            id: je.je_id,
            voucher_id: je.voucher_id,
            voucher_no: je.voucher_no,
            voucher_type: je.voucher_type,
            voucher_date: je.voucher_date,
            cash_account_id: je.cash_account_id,
            cash_account_name: je.cash_account_name,
            cash_account_group: je.cash_account_group,
            party_name: je.party_name,
            opposing_account: Some(opposing_acc),
            narration: je.narration,
            flow_type,
            activity_type: activity_type_str.to_string(),
            category: category_str.to_string(),
            category_key: category_key_str.to_string(),
            inflow,
            outflow,
            net_amount,
            running_balance: None,
        });
    }

    // 7. Filter entries by account_id and/or category_key
    let mut filtered_entries: Vec<CashFlowDetailEntry> = all_details
        .into_iter()
        .filter(|e| {
            if let Some(ref acc_id) = account_id {
                if &e.cash_account_id != acc_id {
                    return false;
                }
            }
            if let Some(ref cat_key) = category_key {
                if cat_key != "all" && &e.category_key != cat_key {
                    return false;
                }
            }
            true
        })
        .collect();

    // 8. Compute running balance
    let mut running = opening_balance;
    for entry in &mut filtered_entries {
        running = round2(running + entry.net_amount);
        entry.running_balance = Some(running);
    }

    let total_inflow = round2(filtered_entries.iter().map(|e| e.inflow).sum());
    let total_outflow = round2(filtered_entries.iter().map(|e| e.outflow).sum());
    let net_change = round2(total_inflow - total_outflow);
    let closing_balance = round2(opening_balance + net_change);
    let count = filtered_entries.len();

    Ok(CashFlowDrilldownResponse {
        title,
        category_key,
        account_id,
        account_name: target_account_name,
        opening_balance: round2(opening_balance),
        total_inflow,
        total_outflow,
        net_change,
        closing_balance,
        count,
        entries: filtered_entries,
    })
}

// ============= DAY BOOK =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct DayBookEntry {
    pub voucher_id: String,
    pub voucher_no: String,
    pub voucher_type: String,
    pub voucher_date: String,
    pub party_name: Option<String>,
    pub account_name: String,
    pub debit: f64,
    pub credit: f64,
    pub narration: String,
}

#[tauri::command]
pub async fn get_day_book(
    registry: State<'_, Arc<DbRegistry>>,
    from_date: String,
    to_date: String,
    detailed: Option<bool>,
) -> Result<Vec<DayBookEntry>, String> {
    let pool = registry.active_pool().await?;
    let query = if detailed.unwrap_or(false) {
        "
            SELECT 
                v.id as voucher_id,
                v.voucher_no,
                v.voucher_type,
                v.voucher_date,
                CASE 
                    WHEN v.party_type = 'customer' THEN (SELECT name FROM customers WHERE id = v.party_id)
                    WHEN v.party_type = 'supplier' THEN (SELECT name FROM suppliers WHERE id = v.party_id)
                    ELSE NULL
                END as party_name,
                coa.account_name,
                CAST(je.debit AS REAL) as debit,
                CAST(je.credit AS REAL) as credit,
                COALESCE(NULLIF(je.narration, ''), NULLIF(v.narration, ''), '') as narration
            FROM journal_entries je
            JOIN vouchers v ON je.voucher_id = v.id
            JOIN chart_of_accounts coa ON je.account_id = coa.id
            WHERE v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
            ORDER BY v.voucher_date ASC, v.id ASC, je.id ASC
        "
    } else {
        "
            SELECT 
                v.id as voucher_id,
                v.voucher_no,
                v.voucher_type,
                v.voucher_date,
                CASE 
                    WHEN v.party_type = 'customer' THEN (SELECT name FROM customers WHERE id = v.party_id)
                    WHEN v.party_type = 'supplier' THEN (SELECT name FROM suppliers WHERE id = v.party_id)
                    ELSE NULL
                END as party_name,
                COALESCE(
                    party_coa.account_name,
                    CASE 
                        WHEN COUNT(DISTINCT coa.account_name) = 1 THEN MAX(coa.account_name)
                        ELSE ''
                    END
                ) as account_name,
                CAST(ROUND(
                    CASE
                        WHEN v.voucher_type IN ('sales_invoice', 'co_invoice', 'receipt', 'purchase_return') THEN SUM(je.debit)
                        WHEN v.voucher_type IN ('purchase_invoice', 'payment', 'sales_return') THEN 0
                        ELSE SUM(je.debit)
                    END
                , 2) AS REAL) as debit,
                CAST(ROUND(
                    CASE
                        WHEN v.voucher_type IN ('sales_invoice', 'co_invoice', 'receipt', 'purchase_return') THEN 0
                        WHEN v.voucher_type IN ('purchase_invoice', 'payment', 'sales_return') THEN SUM(je.credit)
                        ELSE SUM(je.credit)
                    END
                , 2) AS REAL) as credit,
                COALESCE(v.narration, '') as narration
            FROM journal_entries je
            JOIN vouchers v ON je.voucher_id = v.id
            JOIN chart_of_accounts coa ON je.account_id = coa.id
            LEFT JOIN chart_of_accounts party_coa ON v.party_id = party_coa.id
            WHERE v.voucher_date >= ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
            GROUP BY v.id, v.voucher_no, v.voucher_type, v.voucher_date, v.party_type, v.party_id, v.narration, party_coa.account_name
            ORDER BY v.voucher_date ASC, v.id ASC
        "
    };

    sqlx::query_as::<_, DayBookEntry>(query)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())
}

// ============= TRANSACTION REPORT =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct Transaction {
    pub id: String,
    pub voucher_no: String,
    pub voucher_type: String,
    pub voucher_date: String,
    pub party_id: Option<String>,
    pub party_name: Option<String>,
    pub amount: f64,
    pub narration: Option<String>,
    pub created_at: String,
}

#[tauri::command]
pub async fn get_transaction_report(
    registry: State<'_, Arc<DbRegistry>>,
    from_date: String,
    to_date: String,
    voucher_type: Option<String>,
    party_id: Option<String>,
) -> Result<Vec<Transaction>, String> {
    let pool = registry.active_pool().await?;
    let mut checklist = Vec::new();

    let mut query_str = String::from(
        "SELECT 
            v.id,
            v.voucher_no,
            v.voucher_type,
            v.voucher_date,
            v.party_id,
            CASE
                WHEN v.voucher_type IN ('payment', 'receipt') THEN (
                    SELECT CASE
                        WHEN COUNT(vi.id) = 1
                            THEN (SELECT coa2.account_name FROM chart_of_accounts coa2 WHERE coa2.id = (SELECT vi2.ledger_id FROM voucher_items vi2 WHERE vi2.voucher_id = v.id LIMIT 1))
                        WHEN COUNT(vi.id) > 1
                            THEN 'Multiple Parties'
                        ELSE coa.account_name
                    END
                    FROM voucher_items vi WHERE vi.voucher_id = v.id
                )
                ELSE coa.account_name
            END as party_name,
            COALESCE(v.grand_total, v.total_amount, 0.0) as amount,
            v.narration,
            v.created_at
        FROM vouchers v
        LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
        WHERE v.deleted_at IS NULL 
        AND v.voucher_date >= ? AND v.voucher_date <= ?",
    );

    checklist.push(from_date);
    checklist.push(to_date);

    if let Some(vt) = voucher_type {
        query_str.push_str(" AND v.voucher_type = ?");
        checklist.push(vt);
    }

    if let Some(pid) = party_id {
        query_str.push_str(" AND v.party_id = ?");
        checklist.push(pid);
    }

    query_str.push_str(" ORDER BY v.voucher_date DESC, v.created_at DESC");

    let mut query = sqlx::query_as::<_, Transaction>(&query_str);

    for param in checklist {
        query = query.bind(param);
    }

    query.fetch_all(&pool).await.map_err(|e| e.to_string())
}

// ============= PRODUCT / VOUCHER ITEMS TRANSACTION REPORT =============
#[derive(Serialize, Deserialize, sqlx::FromRow, Clone)]
pub struct ProductTransactionRow {
    pub voucher_id: String,
    pub voucher_no: String,
    pub voucher_type: String,
    pub voucher_date: String,
    pub party_name: Option<String>,
    pub product_id: String,
    pub product_name: String,
    pub product_code: String,
    pub unit_symbol: String,
    pub quantity: f64,
    pub rate: f64,
    pub amount: f64,
    pub net_amount: f64,
    pub description: Option<String>,
}

#[tauri::command]
pub async fn get_product_transaction_report(
    registry: State<'_, Arc<DbRegistry>>,
    from_date: String,
    to_date: String,
    voucher_type: Option<String>,
    party_id: Option<String>,
    product_id: Option<String>,
) -> Result<Vec<ProductTransactionRow>, String> {
    let pool = registry.active_pool().await?;
    let mut checklist: Vec<String> = Vec::new();

    let vt_ref = voucher_type.as_deref().unwrap_or("all");

    let query_str = if vt_ref == "payment" {
        checklist.push(from_date);
        checklist.push(to_date);

        let mut q = String::from(
            "SELECT
                v.id as voucher_id,
                v.voucher_no,
                v.voucher_type,
                v.voucher_date,
                coa_bank.account_name as party_name,
                COALESCE(vi.ledger_id, '') as product_id,
                COALESCE(coa_item.account_name, vi.description, 'Payment') as product_name,
                '' as product_code,
                '' as unit_symbol,
                0.0 as quantity,
                0.0 as rate,
                CAST(COALESCE(vi.amount, 0) AS REAL) as amount,
                CAST(COALESCE(vi.net_amount, vi.amount, 0) AS REAL) as net_amount,
                COALESCE(NULLIF(vi.description, ''), vi.remarks, '') as description
            FROM voucher_items vi
            JOIN vouchers v ON vi.voucher_id = v.id
            LEFT JOIN chart_of_accounts coa_bank ON v.party_id = coa_bank.id
            LEFT JOIN chart_of_accounts coa_item ON vi.ledger_id = coa_item.id
            WHERE v.voucher_type = 'payment'
              AND v.deleted_at IS NULL
              AND v.voucher_date >= ? AND v.voucher_date <= ?"
        );

        if let Some(pid) = party_id {
            q.push_str(" AND (v.party_id = ? OR vi.ledger_id = ?)");
            checklist.push(pid.clone());
            checklist.push(pid);
        }

        if let Some(prod_id) = product_id {
            q.push_str(" AND (vi.ledger_id = ? OR vi.product_id = ?)");
            checklist.push(prod_id.clone());
            checklist.push(prod_id);
        }

        q.push_str(" ORDER BY v.voucher_date DESC, v.created_at DESC, vi.id ASC");
        q
    } else if vt_ref == "receipt" {
        checklist.push(from_date);
        checklist.push(to_date);

        let mut q = String::from(
            "SELECT
                v.id as voucher_id,
                v.voucher_no,
                v.voucher_type,
                v.voucher_date,
                coa_bank.account_name as party_name,
                COALESCE(vi.ledger_id, '') as product_id,
                COALESCE(coa_item.account_name, vi.description, 'Receipt') as product_name,
                '' as product_code,
                '' as unit_symbol,
                0.0 as quantity,
                0.0 as rate,
                CAST(COALESCE(vi.amount, 0) AS REAL) as amount,
                CAST(COALESCE(vi.net_amount, vi.amount, 0) AS REAL) as net_amount,
                COALESCE(NULLIF(vi.description, ''), vi.remarks, '') as description
            FROM voucher_items vi
            JOIN vouchers v ON vi.voucher_id = v.id
            LEFT JOIN chart_of_accounts coa_bank ON v.party_id = coa_bank.id
            LEFT JOIN chart_of_accounts coa_item ON vi.ledger_id = coa_item.id
            WHERE v.voucher_type = 'receipt'
              AND v.deleted_at IS NULL
              AND v.voucher_date >= ? AND v.voucher_date <= ?"
        );

        if let Some(pid) = party_id {
            q.push_str(" AND (v.party_id = ? OR vi.ledger_id = ?)");
            checklist.push(pid.clone());
            checklist.push(pid);
        }

        if let Some(prod_id) = product_id {
            q.push_str(" AND (vi.ledger_id = ? OR vi.product_id = ?)");
            checklist.push(prod_id.clone());
            checklist.push(prod_id);
        }

        q.push_str(" ORDER BY v.voucher_date DESC, v.created_at DESC, vi.id ASC");
        q
    } else if vt_ref == "journal" || vt_ref == "opening_balance" {
        checklist.push(from_date);
        checklist.push(to_date);

        let mut q = format!(
            "SELECT
                v.id as voucher_id,
                v.voucher_no,
                v.voucher_type,
                v.voucher_date,
                coa_v.account_name as party_name,
                COALESCE(je.account_id, '') as product_id,
                COALESCE(coa_je.account_name, 'Journal Entry') as product_name,
                '' as product_code,
                '' as unit_symbol,
                0.0 as quantity,
                0.0 as rate,
                CAST(CASE WHEN je.debit > 0 THEN je.debit ELSE je.credit END AS REAL) as amount,
                CAST(CASE WHEN je.debit > 0 THEN je.debit ELSE je.credit END AS REAL) as net_amount,
                COALESCE(je.narration, v.narration, '') as description
            FROM journal_entries je
            JOIN vouchers v ON je.voucher_id = v.id
            LEFT JOIN chart_of_accounts coa_v ON v.party_id = coa_v.id
            LEFT JOIN chart_of_accounts coa_je ON je.account_id = coa_je.id
            WHERE v.voucher_type = '{}'
              AND v.deleted_at IS NULL
              AND v.voucher_date >= ? AND v.voucher_date <= ?",
            vt_ref
        );

        if let Some(pid) = party_id {
            q.push_str(" AND (v.party_id = ? OR je.account_id = ?)");
            checklist.push(pid.clone());
            checklist.push(pid);
        }

        if let Some(prod_id) = product_id {
            q.push_str(" AND je.account_id = ?");
            checklist.push(prod_id);
        }

        q.push_str(" ORDER BY v.voucher_date DESC, v.created_at DESC, je.id ASC");
        q
    } else {
        // Product vouchers (sales_invoice, co_invoice, purchase_invoice, sales_return, purchase_return)
        checklist.push(from_date);
        checklist.push(to_date);

        let mut q = String::from(
            "SELECT
                v.id as voucher_id,
                v.voucher_no,
                v.voucher_type,
                v.voucher_date,
                COALESCE(
                    coa.account_name,
                    (SELECT name FROM customers WHERE id = v.party_id),
                    (SELECT name FROM suppliers WHERE id = v.party_id)
                ) as party_name,
                COALESCE(p.id, vi.product_id, vi.service_id, '') as product_id,
                COALESCE(p.name, (SELECT name FROM services WHERE id = vi.service_id), vi.description, 'Item') as product_name,
                COALESCE(p.code, '') as product_code,
                COALESCE(
                    (SELECT symbol FROM units WHERE id = vi.unit_id),
                    (SELECT symbol FROM units WHERE id = p.unit_id),
                    ''
                ) as unit_symbol,
                CAST(COALESCE(vi.base_quantity, vi.initial_quantity, 0) AS REAL) as quantity,
                CAST(vi.rate AS REAL) as rate,
                CAST(vi.amount AS REAL) as amount,
                CAST(COALESCE(vi.net_amount, vi.amount, 0) AS REAL) as net_amount,
                COALESCE(vi.description, '') as description
            FROM voucher_items vi
            JOIN vouchers v ON vi.voucher_id = v.id
            LEFT JOIN products p ON vi.product_id = p.id
            LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
            WHERE v.deleted_at IS NULL
              AND v.voucher_date >= ? AND v.voucher_date <= ?"
        );

        if let Some(vt) = voucher_type {
            if vt != "all" {
                q.push_str(" AND v.voucher_type = ?");
                checklist.push(vt);
            }
        }

        if let Some(pid) = party_id {
            q.push_str(" AND v.party_id = ?");
            checklist.push(pid);
        }

        if let Some(prod_id) = product_id {
            q.push_str(" AND (vi.product_id = ? OR vi.service_id = ?)");
            checklist.push(prod_id.clone());
            checklist.push(prod_id);
        }

        q.push_str(" ORDER BY v.voucher_date DESC, v.created_at DESC, p.name ASC, vi.id ASC");
        q
    };

    let mut query = sqlx::query_as::<_, ProductTransactionRow>(&query_str);

    for param in checklist {
        query = query.bind(param);
    }

    query.fetch_all(&pool).await.map_err(|e| e.to_string())
}

// ============= SALES & RETURNS REPORT =============
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct SalesReturnReportRow {
    pub id: String,
    pub voucher_no: String,
    pub voucher_type: String,
    pub voucher_date: String,
    pub party_name: Option<String>,
    pub reference: Option<String>,
    pub amount: f64,
}

#[tauri::command]
pub async fn get_sales_return_report(
    registry: State<'_, Arc<DbRegistry>>,
    from_date: String,
    to_date: String,
) -> Result<Vec<SalesReturnReportRow>, String> {
    let pool = registry.active_pool().await?;
    let query = "
        SELECT
            v.id,
            v.voucher_no,
            v.voucher_type,
            v.voucher_date,
            coa.account_name as party_name,
            v.reference,
            CAST(COALESCE(v.grand_total, v.total_amount, 0.0) AS REAL) as amount
        FROM vouchers v
        LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
        WHERE v.voucher_type IN ('sales_invoice', 'sales_return')
          AND v.voucher_date >= ?
          AND v.voucher_date <= ?
          AND v.deleted_at IS NULL
        ORDER BY v.voucher_date ASC, v.created_at ASC, v.id ASC
    ";

    sqlx::query_as::<_, SalesReturnReportRow>(query)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())
}

// ============= PARTY OUTSTANDING =============
#[derive(Serialize, Deserialize)]
pub struct PartyOutstanding {
    pub party_id: String,
    pub party_name: String,
    pub total_invoices: i64,
    pub total_amount: f64,
    pub paid_amount: f64,
    pub outstanding_amount: f64,
    pub oldest_invoice_date: Option<String>,
    pub days_outstanding: Option<i64>,
}

#[tauri::command]
pub async fn get_party_outstanding(
    registry: State<'_, Arc<DbRegistry>>,
    party_type: String,
    as_on_date: String,
) -> Result<Vec<PartyOutstanding>, String> {
    let pool = registry.active_pool().await?;
    let (account_group, _voucher_type, _code_prefix) = if party_type == "customer" {
        ("Accounts Receivable", "sales_invoice", "1003-")
    } else {
        ("Accounts Payable", "purchase_invoice", "2001-")
    };

    let query = format!(
        "
        SELECT 
            coa.id as party_id,
            coa.account_name as party_name,
            COALESCE(v_stats.total_invoices, 0) as total_invoices,
            -- Total Charge (Opening + Incremental Increases)
            CAST(
                CASE 
                    WHEN coa.account_type = 'Asset' THEN 
                        (CASE WHEN coa.opening_balance_type = 'Dr' THEN coa.opening_balance ELSE 0 END) +
                        COALESCE(je_stats.total_debit, 0)
                    ELSE 
                        (CASE WHEN coa.opening_balance_type = 'Cr' THEN coa.opening_balance ELSE 0 END) +
                        COALESCE(je_stats.total_credit, 0)
                END
            AS REAL) as total_charge,
            -- Total Payment/Reductions (Opening + Incremental Decreases)
            CAST(
                CASE 
                    WHEN coa.account_type = 'Asset' THEN 
                        (CASE WHEN coa.opening_balance_type = 'Cr' THEN coa.opening_balance ELSE 0 END) +
                        COALESCE(je_stats.total_credit, 0)
                    ELSE 
                        (CASE WHEN coa.opening_balance_type = 'Dr' THEN coa.opening_balance ELSE 0 END) +
                        COALESCE(je_stats.total_debit, 0)
                END
            AS REAL) as total_payment,
            -- Ledger Balance (Outstanding)
            CAST(
                CASE 
                    WHEN coa.account_type = 'Asset' THEN 
                        (CASE WHEN coa.opening_balance_type = 'Dr' THEN coa.opening_balance ELSE -coa.opening_balance END) +
                        COALESCE(je_stats.net_dr_cr, 0)
                    ELSE 
                        (CASE WHEN coa.opening_balance_type = 'Cr' THEN coa.opening_balance ELSE -coa.opening_balance END) +
                        COALESCE(je_stats.net_cr_dr, 0)
                END
            AS REAL) as outstanding_amount,
            v_stats.oldest_invoice_date
        FROM chart_of_accounts coa
        LEFT JOIN (
            SELECT 
                je.account_id,
                SUM(debit) as total_debit,
                SUM(credit) as total_credit,
                SUM(debit - credit) as net_dr_cr,
                SUM(credit - debit) as net_cr_dr
            FROM journal_entries je
            JOIN vouchers v ON je.voucher_id = v.id
            WHERE v.voucher_date <= ? AND v.deleted_at IS NULL
            GROUP BY je.account_id
        ) je_stats ON coa.id = je_stats.account_id
        LEFT JOIN (
            SELECT 
                v.party_id,
                v.party_type,
                COUNT(v.id) as total_invoices,
                SUM(COALESCE(v.grand_total, v.total_amount, 0.0)) as total_amount,
                MIN(v.voucher_date) as oldest_invoice_date
            FROM vouchers v
            WHERE v.voucher_type IN ('sales_invoice', 'co_invoice') AND v.party_type = ? AND v.voucher_date <= ? AND v.deleted_at IS NULL
            GROUP BY v.party_id, v.party_type
        ) v_stats ON (
            coa.id = v_stats.party_id AND v_stats.party_type = ?
        )
        WHERE coa.account_group = ? AND coa.deleted_at IS NULL
        GROUP BY coa.id
        HAVING ABS(outstanding_amount) > 0.01
        ORDER BY party_name ASC
    "
    );

    let rows =
        sqlx::query_as::<_, (String, String, i64, f64, f64, f64, Option<String>)>(query.as_str())
            .bind(&as_on_date)
            .bind(&party_type)
            .bind(&as_on_date)
            .bind(&party_type)
            .bind(account_group)
            .fetch_all(&pool)
            .await
            .map_err(|e| e.to_string())?;

    let today = chrono::Local::now().naive_local().date();

    Ok(rows
        .into_iter()
        .map(
            |(id, name, count, total_charge, total_payment, outstanding, oldest_date)| {
                let days = oldest_date.as_ref().and_then(|d| {
                    chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d")
                        .ok()
                        .map(|date| (today - date).num_days())
                });

                PartyOutstanding {
                    party_id: id,
                    party_name: name,
                    total_invoices: count,
                    total_amount: total_charge,
                    paid_amount: total_payment,
                    outstanding_amount: outstanding,
                    oldest_invoice_date: oldest_date,
                    days_outstanding: days,
                }
            },
        )
        .collect())
}

#[derive(Serialize, Deserialize)]
pub struct InvoiceDetail {
    pub voucher_no: String,
    pub voucher_date: String,
    pub total_amount: f64,
    pub paid_amount: f64,
    pub outstanding_amount: f64,
    pub days_outstanding: i64,
}

#[tauri::command]
pub async fn get_party_invoice_details(
    registry: State<'_, Arc<DbRegistry>>,
    party_id: String, // This is coa.id
    party_type: String,
    as_on_date: String,
) -> Result<Vec<InvoiceDetail>, String> {
    let pool = registry.active_pool().await?;
    let (_voucher_type, code_prefix) = if party_type == "customer" {
        ("sales_invoice", "1003-")
    } else {
        ("purchase_invoice", "2001-")
    };

    let query = format!(
        "
        SELECT 
            v.voucher_no,
            v.voucher_date,
            CAST(COALESCE(v.grand_total, v.total_amount, 0.0) AS REAL) as total_amount,
            CAST(COALESCE((
                SELECT SUM(allocated_amount) FROM payment_allocations 
                WHERE invoice_voucher_id = v.id AND allocation_date <= ?
            ), 0) AS REAL) as paid_amount
        FROM vouchers v
        JOIN chart_of_accounts coa ON coa.account_code = '{}' || v.party_id
        WHERE coa.id = ? AND v.party_type = ? AND v.voucher_type IN ('sales_invoice', 'co_invoice')
        AND v.voucher_date <= ? AND v.deleted_at IS NULL
        GROUP BY v.id
        HAVING (total_amount - paid_amount) > 0.01
    ",
        code_prefix
    );

    let rows = sqlx::query_as::<_, (String, String, f64, f64)>(query.as_str())
        .bind(&as_on_date)
        .bind(party_id)
        .bind(&party_type)
        .bind(&as_on_date)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

    let today = chrono::Local::now().naive_local().date();

    Ok(rows
        .into_iter()
        .map(|(no, date, total, paid)| {
            let days = chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d")
                .ok()
                .map(|d| (today - d).num_days())
                .unwrap_or(0);

            InvoiceDetail {
                voucher_no: no,
                voucher_date: date,
                total_amount: total,
                paid_amount: paid,
                outstanding_amount: total - paid,
                days_outstanding: days,
            }
        })
        .collect())
}

// ============= SINGLE PRODUCT STOCK QTY =============

#[tauri::command]
pub async fn get_product_stock_qty(
    registry: State<'_, Arc<DbRegistry>>,
    product_id: String,
) -> Result<f64, String> {
    let pool = registry.active_pool().await?;

    let qty: Option<f64> = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(
            CASE
                WHEN sm.movement_type = 'IN' THEN sm.quantity
                WHEN sm.movement_type = 'OUT' THEN -sm.quantity
                ELSE 0
            END
        ), 0) AS REAL)
         FROM stock_movements sm
         JOIN vouchers v ON sm.voucher_id = v.id
         WHERE sm.product_id = ? AND v.deleted_at IS NULL",
    )
    .bind(&product_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(qty.unwrap_or(0.0))
}

// ============= STOCK REPORT =============
#[derive(Serialize, Deserialize)]
pub struct StockSummary {
    pub product_id: String,
    pub product_code: String,
    pub product_name: String,
    pub group_name: Option<String>,
    pub unit_symbol: String,
    pub current_stock: f64,
    pub average_rate: f64,
    pub sales_rate: f64,
    pub stock_value: f64,
    pub last_purchase_date: Option<String>,
    pub last_sale_date: Option<String>,
}

#[tauri::command]
pub async fn get_stock_report(
    registry: State<'_, Arc<DbRegistry>>,
    group_id: Option<String>,
    as_on_date: String,
) -> Result<Vec<StockSummary>, String> {
    let pool = registry.active_pool().await?;
    let group_filter = if group_id.is_some() {
        "AND p.group_id = ?"
    } else {
        ""
    };

    let query = format!(
        "
        SELECT 
            p.id as product_id,
            p.code as product_code,
            p.name as product_name,
            pg.name as group_name,
            u.symbol as unit_symbol,
            CAST(COALESCE(SUM(
                CASE 
                    WHEN v.id IS NOT NULL AND sm.movement_type = 'IN' THEN sm.quantity
                    WHEN v.id IS NOT NULL AND sm.movement_type = 'OUT' THEN -sm.quantity
                    ELSE 0
                END
            ), 0) AS REAL) as current_stock,
            CAST(COALESCE(
                (SELECT
                    SUM(CASE
                        WHEN sm2.movement_type = 'IN' THEN COALESCE(sm2.cost_amount, sm2.amount)
                        WHEN sm2.movement_type = 'OUT' THEN -COALESCE(sm2.cost_amount, sm2.amount)
                        ELSE 0
                    END) / NULLIF(SUM(CASE
                        WHEN sm2.movement_type = 'IN' THEN sm2.quantity
                        WHEN sm2.movement_type = 'OUT' THEN -sm2.quantity
                        ELSE 0
                    END), 0)
                 FROM stock_movements sm2
                 JOIN vouchers v2 ON sm2.voucher_id = v2.id
                 WHERE sm2.product_id = p.id 
                 AND v2.voucher_date <= ?
                 AND v2.deleted_at IS NULL),
                0
            ) AS REAL) as average_rate,
            CAST(COALESCE(p.sales_rate, 0) AS REAL) as sales_rate,
            (
                SELECT MAX(v.voucher_date)
                FROM stock_movements sm3
                JOIN vouchers v ON sm3.voucher_id = v.id
                WHERE sm3.product_id = p.id
                AND sm3.movement_type = 'IN'
                AND v.voucher_date <= ?
                AND v.deleted_at IS NULL
            ) as last_purchase_date,
            (
                SELECT MAX(v.voucher_date)
                FROM stock_movements sm4
                JOIN vouchers v ON sm4.voucher_id = v.id
                WHERE sm4.product_id = p.id
                AND sm4.movement_type = 'OUT'
                AND v.voucher_date <= ?
                AND v.deleted_at IS NULL
            ) as last_sale_date
        FROM products p
        LEFT JOIN product_groups pg ON p.group_id = pg.id
        JOIN units u ON p.unit_id = u.id
        LEFT JOIN stock_movements sm ON p.id = sm.product_id
        LEFT JOIN vouchers v ON sm.voucher_id = v.id AND v.voucher_date <= ? AND v.deleted_at IS NULL
        WHERE p.deleted_at IS NULL
        AND COALESCE(p.is_master, 0) = 0 {}
        GROUP BY p.id
        ORDER BY p.name ASC
        ",
        group_filter
    );

    let mut q = sqlx::query_as::<
        _,
        (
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
        ),
    >(query.as_str())
    .bind(&as_on_date)
    .bind(&as_on_date)
    .bind(&as_on_date)
    .bind(&as_on_date);

    if let Some(ref gid) = group_id {
        q = q.bind(gid);
    }

    let rows = q
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

    Ok(rows
        .into_iter()
        .map(
            |(id, code, name, group, unit, stock, avg_rate, sales_rate, last_purchase, last_sale)| {
                StockSummary {
                    product_id: id,
                    product_code: code,
                    product_name: name,
                    group_name: group,
                    unit_symbol: unit,
                    current_stock: stock,
                    average_rate: avg_rate,
                    sales_rate,
                    stock_value: stock * avg_rate,
                    last_purchase_date: last_purchase,
                    last_sale_date: last_sale,
                }
            },
        )
        .collect())
}

#[derive(Serialize, Deserialize)]
pub struct StockMovement {
    pub voucher_id: String,
    pub date: String,
    pub voucher_no: String,
    pub voucher_type: String,
    pub movement_type: String,
    pub quantity: f64,
    pub rate: f64,
    pub amount: f64,
    pub balance: f64,
    pub party_name: Option<String>,
}

#[tauri::command]
pub async fn get_stock_movements(
    registry: State<'_, Arc<DbRegistry>>,
    product_id: String,
    from_date: Option<String>,
    to_date: String,
) -> Result<Vec<StockMovement>, String> {
    let pool = registry.active_pool().await?;
    let date_filter = if let Some(ref from) = from_date {
        format!(
            "AND v.voucher_date >= '{}' AND v.voucher_date <= '{}'",
            from, to_date
        )
    } else {
        format!("AND v.voucher_date <= '{}'", to_date)
    };

    // Get opening balance if from_date is specified
    let mut opening_balance = 0.0;
    if let Some(ref from) = from_date {
        let balance: Option<f64> = sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(
                CASE 
                    WHEN sm.movement_type = 'IN' THEN sm.quantity
                    WHEN sm.movement_type = 'OUT' THEN -sm.quantity
                    ELSE 0
                END
            ), 0) AS REAL)
             FROM stock_movements sm
             JOIN vouchers v ON sm.voucher_id = v.id
             WHERE sm.product_id = ? AND v.voucher_date < ? AND v.deleted_at IS NULL",
        )
        .bind(&product_id)
        .bind(from)
        .fetch_optional(&pool)
        .await
        .map_err(|e| e.to_string())?;

        opening_balance = balance.unwrap_or(0.0);
    }

    let query = format!(
        "SELECT 
            v.id as voucher_id,
            v.voucher_date as date,
            v.voucher_no,
            v.voucher_type,
            sm.movement_type,
            CAST(sm.quantity AS REAL) as quantity,
            CAST(sm.rate AS REAL) as rate,
            CAST(sm.amount AS REAL) as amount,
            coa.account_name as party_name
        FROM stock_movements sm
        JOIN vouchers v ON sm.voucher_id = v.id
        LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
        WHERE sm.product_id = ? AND v.deleted_at IS NULL {}
        ORDER BY v.voucher_date ASC, v.id ASC",
        date_filter
    );

    let movements: Vec<(
        String,
        String,
        String,
        String,
        String,
        f64,
        f64,
        f64,
        Option<String>,
    )> = sqlx::query_as(query.as_str())
        .bind(product_id)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

    let mut running_balance = opening_balance;
    let result = movements
        .into_iter()
        .map(
            |(voucher_id, date, voucher_no, voucher_type, movement_type, qty, rate, amt, party)| {
                if movement_type == "IN" {
                    running_balance += qty;
                } else {
                    running_balance -= qty;
                }

                StockMovement {
                    voucher_id,
                    date,
                    voucher_no,
                    voucher_type,
                    movement_type,
                    quantity: qty,
                    rate,
                    amount: amt,
                    balance: running_balance,
                    party_name: party,
                }
            },
        )
        .collect();

    Ok(result)
}

// ============= DASHBOARD =============
#[derive(Serialize, Deserialize)]
pub struct DashboardMetrics {
    pub total_revenue: f64,
    pub total_expenses: f64,
    pub net_profit: f64,
    pub profit_margin: f64,
    pub stock_value: f64,
    pub cash_balance: f64,
    pub receivables: f64,
    pub payables: f64,
    pub revenue_growth: f64,
    pub profit_growth: f64,
}

#[tauri::command]
pub async fn get_dashboard_metrics(
    registry: State<'_, Arc<DbRegistry>>,
    from_date: String,
    to_date: String,
) -> Result<DashboardMetrics, String> {
    let pool = registry.active_pool().await?;
    // Get revenue (credits - debits for Income accounts)
    let revenue: Option<f64> = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(je.credit - je.debit), 0.0) AS REAL)
         FROM journal_entries je
         JOIN chart_of_accounts coa ON je.account_id = coa.id
         JOIN vouchers v ON je.voucher_id = v.id
         WHERE coa.account_type = 'Income'
         AND v.voucher_date >= ? AND v.voucher_date <= ?
         AND v.deleted_at IS NULL",
    )
    .bind(&from_date)
    .bind(&to_date)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    // Get expenses (debits - credits for Expense accounts)
    let expenses: Option<f64> = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(je.debit - je.credit), 0.0) AS REAL)
         FROM journal_entries je
         JOIN chart_of_accounts coa ON je.account_id = coa.id
         JOIN vouchers v ON je.voucher_id = v.id
         WHERE coa.account_type = 'Expense'
         AND v.voucher_date >= ? AND v.voucher_date <= ?
         AND v.deleted_at IS NULL",
    )
    .bind(&from_date)
    .bind(&to_date)
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    let total_revenue = revenue.unwrap_or(0.0);
    let total_expenses = expenses.unwrap_or(0.0);

    // Get stock value using stored inventory cost (same as Stock Report)
    let stock_value: Option<f64> = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(
            COALESCE((
                SELECT SUM(CASE
                    WHEN sm.movement_type = 'IN' THEN COALESCE(sm.cost_amount, sm.amount)
                    WHEN sm.movement_type = 'OUT' THEN -COALESCE(sm.cost_amount, sm.amount)
                    ELSE 0
                END)
                FROM stock_movements sm
                JOIN vouchers v ON sm.voucher_id = v.id
                WHERE sm.product_id = p.id AND v.deleted_at IS NULL
            ), 0)
        ), 0) AS REAL)
         FROM products p
         WHERE p.deleted_at IS NULL
         AND COALESCE(p.is_master, 0) = 0",
    )
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    // Get cash balance (sum of cash/bank accounts)
    let cash_balance: Option<f64> = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(
            COALESCE((SELECT SUM(je.debit - je.credit)
                      FROM journal_entries je
                      JOIN vouchers v ON je.voucher_id = v.id
                      WHERE je.account_id = coa.id AND v.deleted_at IS NULL), 
                      CASE WHEN coa.opening_balance_type = 'Dr' THEN coa.opening_balance ELSE -coa.opening_balance END)
        ), 0) AS REAL)
         FROM chart_of_accounts coa
         WHERE coa.account_group IN ('Cash', 'Bank Account', 'Bank Accounts')
         AND coa.deleted_at IS NULL",
    )
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    // Get receivables
    let receivables: Option<f64> = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(
            COALESCE((SELECT SUM(je.debit - je.credit)
                      FROM journal_entries je
                      JOIN vouchers v ON je.voucher_id = v.id
                      WHERE je.account_id = coa.id AND v.deleted_at IS NULL), 
                      CASE WHEN coa.opening_balance_type = 'Dr' THEN coa.opening_balance ELSE -coa.opening_balance END)
        ), 0) AS REAL)
         FROM chart_of_accounts coa
         WHERE coa.account_group = 'Accounts Receivable'
         AND coa.deleted_at IS NULL",
    )
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    // Get payables
    let payables: Option<f64> = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(
            COALESCE((SELECT SUM(je.credit - je.debit)
                      FROM journal_entries je
                      JOIN vouchers v ON je.voucher_id = v.id
                      WHERE je.account_id = coa.id AND v.deleted_at IS NULL), 
                      CASE WHEN coa.opening_balance_type = 'Cr' THEN coa.opening_balance ELSE -coa.opening_balance END)
        ), 0) AS REAL)
         FROM chart_of_accounts coa
         WHERE coa.account_group = 'Accounts Payable'
         AND coa.deleted_at IS NULL",
    )
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    // Calculate previous period for growth
    let prev_from =
        chrono::NaiveDate::parse_from_str(&from_date, "%Y-%m-%d").map_err(|e| e.to_string())?;
    let prev_to =
        chrono::NaiveDate::parse_from_str(&to_date, "%Y-%m-%d").map_err(|e| e.to_string())?;
    let period_days = (prev_to - prev_from).num_days();
    let prev_period_from = prev_from - chrono::Duration::days(period_days);
    let prev_period_to = prev_to - chrono::Duration::days(period_days);

    let prev_revenue: Option<f64> = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(je.credit - je.debit), 0.0) AS REAL)
         FROM journal_entries je
         JOIN chart_of_accounts coa ON je.account_id = coa.id
         JOIN vouchers v ON je.voucher_id = v.id
         WHERE coa.account_type = 'Income'
         AND v.voucher_date >= ? AND v.voucher_date <= ?
         AND v.deleted_at IS NULL",
    )
    .bind(prev_period_from.to_string())
    .bind(prev_period_to.to_string())
    .fetch_optional(&pool)
    .await
    .map_err(|e| e.to_string())?;

    let revenue_growth = if let Some(prev_rev) = prev_revenue {
        if prev_rev > 0.0 {
            ((total_revenue - prev_rev) / prev_rev) * 100.0
        } else {
            0.0
        }
    } else {
        0.0
    };

    let net_profit = total_revenue - total_expenses;
    let profit_margin = if total_revenue > 0.0 {
        (net_profit / total_revenue) * 100.0
    } else {
        0.0
    };
    let profit_growth = revenue_growth; // Simplified for now

    Ok(DashboardMetrics {
        total_revenue,
        total_expenses,
        net_profit,
        profit_margin,
        stock_value: stock_value.unwrap_or(0.0),
        cash_balance: cash_balance.unwrap_or(0.0),
        receivables: receivables.unwrap_or(0.0),
        payables: payables.unwrap_or(0.0),
        revenue_growth,
        profit_growth,
    })
}

#[derive(Serialize, Deserialize)]
pub struct RevenueTrend {
    pub date: String,
    pub revenue: f64,
    pub expenses: f64,
}

#[tauri::command]
pub async fn get_revenue_trend(
    registry: State<'_, Arc<DbRegistry>>,
    days: i32,
) -> Result<Vec<RevenueTrend>, String> {
    let pool = registry.active_pool().await?;
    let end_date = chrono::Local::now().naive_local().date();
    let start_date = end_date - chrono::Duration::days(days as i64);

    let mut trends = Vec::new();
    let mut current_date = start_date;

    while current_date <= end_date {
        let date_str = current_date.to_string();

        let revenue: Option<f64> = sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(je.credit - je.debit), 0.0) AS REAL)
             FROM journal_entries je
             JOIN chart_of_accounts coa ON je.account_id = coa.id
             JOIN vouchers v ON je.voucher_id = v.id
             WHERE coa.account_type = 'Income'
             AND v.voucher_date = ?
             AND v.deleted_at IS NULL",
        )
        .bind(&date_str)
        .fetch_optional(&pool)
        .await
        .map_err(|e| e.to_string())?;

        let expenses: Option<f64> = sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(je.debit - je.credit), 0.0) AS REAL)
             FROM journal_entries je
             JOIN chart_of_accounts coa ON je.account_id = coa.id
             JOIN vouchers v ON je.voucher_id = v.id
             WHERE coa.account_type = 'Expense'
             AND v.voucher_date = ?
             AND v.deleted_at IS NULL",
        )
        .bind(&date_str)
        .fetch_optional(&pool)
        .await
        .map_err(|e| e.to_string())?;

        trends.push(RevenueTrend {
            date: date_str,
            revenue: revenue.unwrap_or(0.0),
            expenses: expenses.unwrap_or(0.0),
        });

        current_date += chrono::Duration::days(1);
    }

    Ok(trends)
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct TopProduct {
    pub product_name: String,
    pub total_quantity: f64,
    pub total_revenue: f64,
}

#[tauri::command]
pub async fn get_top_products(
    registry: State<'_, Arc<DbRegistry>>,
    limit: i32,
    from_date: String,
    to_date: String,
) -> Result<Vec<TopProduct>, String> {
    let pool = registry.active_pool().await?;
    let query = "
        SELECT
            COALESCE(parent.name, p.name) as product_name,
            CAST(SUM(sm.quantity) AS REAL) as total_quantity,
            CAST(SUM(sm.amount * COALESCE(v.exchange_rate, 1.0)) AS REAL) as total_revenue
        FROM stock_movements sm
        JOIN products p ON sm.product_id = p.id
        LEFT JOIN products parent ON p.parent_product_id = parent.id
        JOIN vouchers v ON sm.voucher_id = v.id
        WHERE sm.movement_type = 'OUT'
        AND v.voucher_type IN ('sales_invoice', 'co_invoice')
        AND v.voucher_date >= ? AND v.voucher_date <= ?
        AND v.deleted_at IS NULL
        AND p.deleted_at IS NULL
        AND (parent.id IS NULL OR parent.deleted_at IS NULL)
        GROUP BY COALESCE(parent.id, p.id), COALESCE(parent.name, p.name)
        ORDER BY total_revenue DESC
        LIMIT ?
    ";

    sqlx::query_as::<_, TopProduct>(query)
        .bind(&from_date)
        .bind(&to_date)
        .bind(limit)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())
}

#[derive(Serialize, Deserialize)]
pub struct CashFlowSummary {
    pub date: String,
    pub inflows: f64,
    pub outflows: f64,
}

#[tauri::command]
pub async fn get_cash_flow_summary(
    registry: State<'_, Arc<DbRegistry>>,
    days: i32,
) -> Result<Vec<CashFlowSummary>, String> {
    let pool = registry.active_pool().await?;
    let end_date = chrono::Local::now().naive_local().date();
    let start_date = end_date - chrono::Duration::days(days as i64);

    let mut summary = Vec::new();
    let mut current_date = start_date;

    while current_date <= end_date {
        let date_str = current_date.to_string();

        // Inflows: Cash received from customers (Cash sales) + Payments from debtors + Other inflows
        let cash_inflows: f64 = sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(je.debit), 0) AS REAL)
             FROM journal_entries je
             JOIN vouchers v ON je.voucher_id = v.id
             JOIN chart_of_accounts coa ON je.account_id = coa.id
             WHERE coa.account_name = 'Cash'
             AND (
                (v.voucher_type IN ('sales_invoice', 'co_invoice'))
                OR (v.voucher_type = 'receipt')
                OR (v.voucher_type = 'journal' AND je.debit > 0)
             )
             AND v.voucher_date = ?
             AND v.deleted_at IS NULL",
        )
        .bind(&date_str)
        .fetch_optional(&pool)
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or(0.0);

        // Outflows: Cash paid for purchases + Payments to creditors + Other cash expenses
        let cash_outflows: f64 = sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(je.credit), 0) AS REAL)
             FROM journal_entries je
             JOIN vouchers v ON je.voucher_id = v.id
             JOIN chart_of_accounts coa ON je.account_id = coa.id
             WHERE coa.account_name = 'Cash'
             AND (
                (v.voucher_type = 'purchase_invoice')
                OR (v.voucher_type = 'payment')
                OR (v.voucher_type = 'journal' AND je.credit > 0)
             )
             AND v.voucher_date = ?
             AND v.deleted_at IS NULL",
        )
        .bind(&date_str)
        .fetch_optional(&pool)
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or(0.0);

        summary.push(CashFlowSummary {
            date: date_str,
            inflows: cash_inflows,
            outflows: cash_outflows,
        });

        current_date += chrono::Duration::days(1);
    }

    Ok(summary)
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct StockAlert {
    pub product_id: String,
    pub product_name: String,
    pub current_stock: f64,
    pub unit_symbol: String,
}

#[tauri::command]
pub async fn get_stock_alerts(
    registry: State<'_, Arc<DbRegistry>>,
    threshold: f64,
) -> Result<Vec<StockAlert>, String> {
    let pool = registry.active_pool().await?;
    let query = "
        SELECT
            p.id as product_id,
            p.name as product_name,
            CAST(COALESCE(SUM(
                CASE
                    WHEN v.id IS NOT NULL AND sm.movement_type = 'IN' THEN sm.quantity
                    WHEN v.id IS NOT NULL AND sm.movement_type = 'OUT' THEN -sm.quantity
                    ELSE 0
                END
            ), 0) AS REAL) as current_stock,
            u.symbol as unit_symbol
        FROM products p
        JOIN units u ON p.unit_id = u.id
        LEFT JOIN products moved_product
            ON moved_product.deleted_at IS NULL
           AND (moved_product.id = p.id OR moved_product.parent_product_id = p.id)
        LEFT JOIN stock_movements sm ON moved_product.id = sm.product_id
        LEFT JOIN vouchers v ON sm.voucher_id = v.id AND v.deleted_at IS NULL
        WHERE p.deleted_at IS NULL
        AND p.parent_product_id IS NULL
        AND COALESCE(p.is_master, 0) = 0
        GROUP BY p.id
        HAVING current_stock < ? AND current_stock >= 0
        ORDER BY current_stock ASC
        LIMIT 10
    ";

    sqlx::query_as::<_, StockAlert>(query)
        .bind(threshold)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct RecentActivity {
    pub voucher_id: String,
    pub voucher_no: String,
    pub voucher_type: String,
    pub voucher_date: String,
    pub created_at: String,
    pub party_name: Option<String>,
    pub amount: f64,
}

#[tauri::command]
pub async fn get_recent_activity(
    registry: State<'_, Arc<DbRegistry>>,
    limit: i32,
) -> Result<Vec<RecentActivity>, String> {
    let pool = registry.active_pool().await?;
    let query = "
        SELECT
            v.id as voucher_id,
            v.voucher_no,
            v.voucher_type,
            v.voucher_date,
            v.created_at,
            CASE
                WHEN v.voucher_type IN ('payment', 'receipt') THEN (
                    SELECT CASE
                        WHEN COUNT(vi.id) = 1
                            THEN COALESCE(
                                (SELECT coa2.account_name FROM chart_of_accounts coa2 WHERE coa2.id = (SELECT vi2.ledger_id FROM voucher_items vi2 WHERE vi2.voucher_id = v.id LIMIT 1)),
                                (SELECT vi3.description FROM voucher_items vi3 WHERE vi3.voucher_id = v.id LIMIT 1)
                            )
                        WHEN COUNT(vi.id) > 1
                            THEN 'Multiple Parties'
                        ELSE coa.account_name
                    END
                    FROM voucher_items vi WHERE vi.voucher_id = v.id
                )
                ELSE coa.account_name
            END as party_name,
            CAST(COALESCE(v.grand_total, v.total_amount, 0.0) AS REAL) as amount
        FROM vouchers v
        LEFT JOIN chart_of_accounts coa ON v.party_id = coa.id
        WHERE v.deleted_at IS NULL
        ORDER BY v.created_at DESC, v.id DESC
        LIMIT ?
    ";

    sqlx::query_as::<_, RecentActivity>(query)
        .bind(limit)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct ProductGroupData {
    pub group_name: String,
    pub product_count: i64,
    pub total_stock_value: f64,
}

#[tauri::command]
pub async fn get_product_groups_distribution(
    registry: State<'_, Arc<DbRegistry>>,
) -> Result<Vec<ProductGroupData>, String> {
    let pool = registry.active_pool().await?;
    let query = "
        SELECT 
            COALESCE(pg.name, 'Ungrouped') as group_name,
            COUNT(DISTINCT p.id) as product_count,
            CAST(COALESCE(SUM(
                (SELECT COALESCE(SUM(CASE
                    WHEN sm.movement_type = 'IN' THEN COALESCE(sm.cost_amount, sm.amount)
                    WHEN sm.movement_type = 'OUT' THEN -COALESCE(sm.cost_amount, sm.amount)
                    ELSE 0
                 END), 0) FROM stock_movements sm
                 JOIN vouchers v ON sm.voucher_id = v.id
                 WHERE sm.product_id = p.id
                 AND v.deleted_at IS NULL)
            ), 0) AS REAL) as total_stock_value
        FROM products p
        LEFT JOIN product_groups pg ON p.group_id = pg.id
        WHERE p.deleted_at IS NULL
        AND COALESCE(p.is_master, 0) = 0
        GROUP BY pg.id, pg.name
        ORDER BY total_stock_value DESC
    ";

    sqlx::query_as::<_, ProductGroupData>(query)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())
}

// ============= PRODUCT PROFIT REPORT =============

#[derive(Serialize, Deserialize)]
pub struct ProductProfitRow {
    pub product_id: String,
    pub product_code: String,
    pub product_name: String,
    pub group_name: Option<String>,
    pub base_unit_symbol: String,
    pub qty_sold: f64,
    pub total_revenue: f64,
    pub total_cost: f64,
    pub gross_profit: f64,
    pub margin_percent: f64,
    pub avg_selling_price: f64,
    pub avg_cost_price: f64,
    pub units_sold_text: Option<String>,
    pub purchase_cost: f64,
    pub total_expense: f64,
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct ProductProfitInvoiceRow {
    pub voucher_id: String,
    pub voucher_no: String,
    pub voucher_type: String,
    pub voucher_date: String,
    pub party_name: String,
    pub qty_sold: f64,
    pub unit_symbol: String,
    pub rate: f64,
    pub total_revenue: f64,
    pub cost_rate: f64,
    pub total_cost: f64,
    pub gross_profit: f64,
    pub margin_percent: f64,
}

#[tauri::command]
pub async fn get_product_profit_report(
    registry: State<'_, Arc<DbRegistry>>,
    from_date: String,
    to_date: String,
    group_id: Option<String>,
) -> Result<Vec<ProductProfitRow>, String> {
    let pool = registry.active_pool().await?;
    
    let update_cost_enabled: bool = sqlx::query_scalar::<_, String>(
        "SELECT setting_value FROM app_settings WHERE setting_key = 'update_payment_to_product_cost'",
    )
    .fetch_optional(&pool)
    .await
    .ok()
    .flatten()
    .map(|v| v == "true" || v == "\"true\"")
    .unwrap_or(false);

    // 1. Build and execute main profit query using product cost (p.cost) when set/updated, falling back to sm.cost_amount
    // Revenue uses vi.net_amount (net after item-level and bill-level discounts)
    let mut query_str = String::from("
        SELECT
            p.id as product_id,
            p.code as product_code,
            p.name as product_name,
            pg.name as group_name,
            u.symbol as base_unit_symbol,
            -- Net qty sold (sales OUT minus returns IN)
            CAST(COALESCE(SUM(
                CASE
                    WHEN sm.movement_type = 'OUT' THEN sm.quantity
                    WHEN sm.movement_type = 'IN' THEN -sm.quantity
                    ELSE 0
                END
            ), 0) AS REAL) as qty_sold,
            -- Total net revenue (after item-level and bill-level discounts)
            CAST(COALESCE(SUM(
                CASE
                    WHEN sm.movement_type = 'OUT' THEN COALESCE(vi.net_amount, sm.amount) * COALESCE(v.exchange_rate, 1.0)
                    WHEN sm.movement_type = 'IN' THEN -COALESCE(vi.net_amount, sm.amount) * COALESCE(v.exchange_rate, 1.0)
                    ELSE 0
                END
            ), 0) AS REAL) as total_revenue,
            -- Total cost (using p.cost when set/updated via payment/master, falling back to sm.cost_rate/cost_amount)
            CAST(COALESCE(SUM(
                CASE
                    WHEN sm.movement_type = 'OUT' THEN sm.quantity * COALESCE(NULLIF(p.cost, 0), sm.cost_rate, 0)
                    WHEN sm.movement_type = 'IN' THEN -sm.quantity * COALESCE(NULLIF(p.cost, 0), sm.cost_rate, 0)
                    ELSE 0
                END
            ), 0) AS REAL) as total_cost,
            -- Base purchase cost (using p.purchase_rate, falling back to sm.cost_rate)
            CAST(COALESCE(SUM(
                CASE
                    WHEN sm.movement_type = 'OUT' THEN sm.quantity * COALESCE(NULLIF(p.purchase_rate, 0), sm.cost_rate, 0)
                    WHEN sm.movement_type = 'IN' THEN -sm.quantity * COALESCE(NULLIF(p.purchase_rate, 0), sm.cost_rate, 0)
                    ELSE 0
                END
            ), 0) AS REAL) as base_purchase_cost,
            CAST(COALESCE(p.purchase_rate, 0) AS REAL) as product_purchase_rate,
            CAST(COALESCE(p.cost, 0) AS REAL) as product_cost,
            -- Lifetime cumulative expense on this product from payment vouchers
            (
                SELECT CAST(COALESCE(SUM(vi_exp.amount), 0) AS REAL)
                FROM voucher_items vi_exp
                JOIN vouchers v_exp ON vi_exp.voucher_id = v_exp.id
                WHERE v_exp.voucher_type = 'payment'
                  AND v_exp.deleted_at IS NULL
                  AND vi_exp.product_id = p.id
            ) as total_expense
        FROM stock_movements sm
        JOIN vouchers v ON sm.voucher_id = v.id
        JOIN products p ON sm.product_id = p.id
        LEFT JOIN product_groups pg ON p.group_id = pg.id
        JOIN units u ON p.unit_id = u.id
        LEFT JOIN voucher_items vi ON sm.voucher_id = vi.voucher_id AND sm.product_id = vi.product_id AND vi.item_type != 'service'
        WHERE (
            (v.voucher_type = 'sales_invoice' AND sm.movement_type = 'OUT')
            OR (v.voucher_type = 'sales_return' AND sm.movement_type = 'IN')
        )
          AND v.voucher_date >= ? AND v.voucher_date <= ?
          AND v.deleted_at IS NULL
          AND p.deleted_at IS NULL
    ");

    if group_id.is_some() {
        query_str.push_str(" AND p.group_id = ?");
    }

    query_str.push_str(" GROUP BY p.id ORDER BY total_revenue DESC");

    let mut query = sqlx::query_as::<_, (String, String, String, Option<String>, String, f64, f64, f64, f64, f64, f64, f64)>(&query_str)
        .bind(&from_date)
        .bind(&to_date);

    if let Some(ref gid) = group_id {
        query = query.bind(gid);
    }

    let rows = query.fetch_all(&pool).await.map_err(|e| e.to_string())?;

    Ok(rows
        .into_iter()
        .map(|(prod_id, prod_code, prod_name, grp_name, base_unit, qty, rev, cost, base_purchase_cost, product_purchase_rate, product_cost, total_expense)| {
            let (purchase_cost, final_total_cost, total_expense_val) = if update_cost_enabled {
                let base_cost = if base_purchase_cost > 0.0 {
                    base_purchase_cost
                } else if product_purchase_rate > 0.0 {
                    product_purchase_rate * if qty > 0.0 { qty } else { 1.0 }
                } else if product_cost > total_expense {
                    (product_cost - total_expense) * if qty > 0.0 { qty } else { 1.0 }
                } else {
                    cost
                };
                let combined_cost = base_cost + total_expense;
                (base_cost, combined_cost, total_expense)
            } else {
                let base_cost = if base_purchase_cost > 0.0 {
                    base_purchase_cost
                } else if product_purchase_rate > 0.0 {
                    product_purchase_rate * if qty > 0.0 { qty } else { 1.0 }
                } else {
                    cost
                };
                (base_cost, cost, total_expense)
            };

            let gross = rev - final_total_cost;
            let margin = if rev != 0.0 { (gross / rev) * 100.0 } else { 0.0 };
            let avg_sell = if qty != 0.0 { rev / qty } else { 0.0 };
            let avg_cost = if qty != 0.0 { final_total_cost / qty } else { 0.0 };

            // Base unit display only
            let units_sold_text = format!("{} {}", qty, base_unit);

            ProductProfitRow {
                product_id: prod_id,
                product_code: prod_code,
                product_name: prod_name,
                group_name: grp_name,
                base_unit_symbol: base_unit,
                qty_sold: qty,
                total_revenue: rev,
                total_cost: final_total_cost,
                gross_profit: gross,
                margin_percent: margin,
                avg_selling_price: avg_sell,
                avg_cost_price: avg_cost,
                units_sold_text: Some(units_sold_text),
                purchase_cost,
                total_expense: total_expense_val,
            }
        })
        .collect())
}

#[tauri::command]
pub async fn get_product_profit_invoices(
    registry: State<'_, Arc<DbRegistry>>,
    product_id: String,
    from_date: String,
    to_date: String,
) -> Result<Vec<ProductProfitInvoiceRow>, String> {
    let pool = registry.active_pool().await?;

    let update_cost_enabled: bool = sqlx::query_scalar::<_, String>(
        "SELECT setting_value FROM app_settings WHERE setting_key = 'update_payment_to_product_cost'",
    )
    .fetch_optional(&pool)
    .await
    .ok()
    .flatten()
    .map(|v| v == "true" || v == "\"true\"")
    .unwrap_or(false);

    let cost_rate_expr = if update_cost_enabled {
        "COALESCE(NULLIF(p.purchase_rate, 0), sm.cost_rate, 0)"
    } else {
        "COALESCE(NULLIF(p.cost, 0), sm.cost_rate, 0)"
    };

    let query = format!("
        SELECT
            v.id as voucher_id,
            v.voucher_no,
            v.voucher_type,
            v.voucher_date,
            COALESCE(
                (SELECT name FROM customers WHERE id = v.party_id),
                (SELECT name FROM suppliers WHERE id = v.party_id),
                (SELECT account_name FROM chart_of_accounts WHERE id = v.party_id),
                (SELECT account_name FROM chart_of_accounts WHERE id = v.account_id),
                'Cash/Bank Account'
            ) as party_name,
            CAST(CASE WHEN sm.movement_type = 'OUT' THEN sm.quantity ELSE -sm.quantity END AS REAL) as qty_sold,
            u.symbol as unit_symbol,
            CAST(COALESCE(vi.rate, sm.rate) AS REAL) as rate,
            CAST(CASE WHEN sm.movement_type = 'OUT' THEN COALESCE(vi.net_amount, sm.amount) * COALESCE(v.exchange_rate, 1.0) ELSE -COALESCE(vi.net_amount, sm.amount) * COALESCE(v.exchange_rate, 1.0) END AS REAL) as total_revenue,
            CAST({cost_rate_expr} AS REAL) as cost_rate,
            CAST(CASE WHEN sm.movement_type = 'OUT' THEN sm.quantity * {cost_rate_expr} ELSE -sm.quantity * {cost_rate_expr} END AS REAL) as total_cost
        FROM stock_movements sm
        JOIN vouchers v ON sm.voucher_id = v.id
        JOIN products p ON sm.product_id = p.id
        JOIN units u ON p.unit_id = u.id
        LEFT JOIN voucher_items vi ON sm.voucher_id = vi.voucher_id AND sm.product_id = vi.product_id AND vi.item_type != 'service'
        WHERE sm.product_id = ?
          AND (
            (v.voucher_type = 'sales_invoice' AND sm.movement_type = 'OUT')
            OR (v.voucher_type = 'sales_return' AND sm.movement_type = 'IN')
          )
          AND v.voucher_date >= ? AND v.voucher_date <= ?
          AND v.deleted_at IS NULL
        ORDER BY v.voucher_date DESC, v.voucher_no DESC
    ");

    let rows = sqlx::query_as::<_, (String, String, String, String, String, f64, String, f64, f64, f64, f64)>(&query)
        .bind(&product_id)
        .bind(&from_date)
        .bind(&to_date)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

    Ok(rows
        .into_iter()
        .map(|(v_id, v_no, v_type, v_date, p_name, qty, unit, rate, rev, cost_rate, cost)| {
            let gross = rev - cost;
            let margin = if rev != 0.0 { (gross / rev) * 100.0 } else { 0.0 };
            ProductProfitInvoiceRow {
                voucher_id: v_id,
                voucher_no: v_no,
                voucher_type: v_type,
                voucher_date: v_date,
                party_name: p_name,
                qty_sold: qty,
                unit_symbol: unit,
                rate,
                total_revenue: rev,
                cost_rate,
                total_cost: cost,
                gross_profit: gross,
                margin_percent: margin,
            }
        })
        .collect())
}

// ============= EXPENSE REPORT =============

#[derive(Serialize, Deserialize)]
pub struct ExpenseReportRow {
    pub group_key: String,
    pub group_label: String,
    pub voucher_count: i64,
    pub total_amount: f64,
}

#[tauri::command]
pub async fn get_expense_report(
    registry: State<'_, Arc<DbRegistry>>,
    from_date: String,
    to_date: String,
    group_by: String,        // "day" | "account" | "group" | "product"
    product_id: Option<String>,
    account_id: Option<String>,
) -> Result<Vec<ExpenseReportRow>, String> {
    let pool = registry.active_pool().await?;

    let mut params: Vec<String> = Vec::new();
    let mut extra_where = String::new();

    if let Some(ref pid) = product_id {
        extra_where.push_str(" AND vi.product_id = ?");
        params.push(pid.clone());
    }
    if let Some(ref aid) = account_id {
        extra_where.push_str(" AND coa.id = ?");
        params.push(aid.clone());
    }

    let (select_key, group_clause, order_clause) = match group_by.as_str() {
        "day" => (
            "v.voucher_date AS group_key, v.voucher_date AS group_label",
            "v.voucher_date",
            "v.voucher_date ASC",
        ),
        "product" => (
            "COALESCE(p.code || ' - ' || p.name, '__none__') AS group_key, COALESCE(p.code || ' - ' || p.name, '__none__') AS group_label",
            "COALESCE(p.id, '__none__')",
            "total_amount DESC",
        ),
        "group" => (
            "COALESCE(coa.account_group, 'Other Expenses') AS group_key, COALESCE(coa.account_group, 'Other Expenses') AS group_label",
            "COALESCE(coa.account_group, 'Other Expenses')",
            "total_amount DESC",
        ),
        _ => (
            // default: account
            "coa.account_name AS group_key, coa.account_name AS group_label",
            "coa.id",
            "total_amount DESC",
        ),
    };

    // For product grouping: exclude rows with no product_id
    let product_filter = if group_by == "product" {
        " AND vi.product_id IS NOT NULL AND vi.product_id != ''"
    } else {
        ""
    };

    let query_str = format!(
        "SELECT
            {select_key},
            CAST(COUNT(DISTINCT v.id) AS INTEGER) AS voucher_count,
            CAST(COALESCE(SUM(vi.amount), 0) AS REAL) AS total_amount
         FROM voucher_items vi
         JOIN vouchers v ON vi.voucher_id = v.id
         JOIN chart_of_accounts coa ON COALESCE(vi.ledger_id, v.party_id, v.account_id) = coa.id
         LEFT JOIN products p ON vi.product_id = p.id
         WHERE v.voucher_type = 'payment'
           AND (coa.account_type = 'Expense' OR coa.account_group IN ('Operating Expenses', 'Financial Expenses', 'Direct Expenses', 'Indirect Expenses', 'Discounts', 'Purchase Accounts'))
           AND v.voucher_date >= ?
           AND v.voucher_date <= ?
           AND v.deleted_at IS NULL
           {product_filter}
           {extra_where}
         GROUP BY {group_clause}
         ORDER BY {order_clause}",
    );

    let mut query = sqlx::query_as::<_, (String, String, i64, f64)>(&query_str)
        .bind(&from_date)
        .bind(&to_date);

    for p in &params {
        query = query.bind(p);
    }

    let rows = query.fetch_all(&pool).await.map_err(|e| e.to_string())?;

    Ok(rows
        .into_iter()
        .map(|(key, label, count, amount)| ExpenseReportRow {
            group_key: key,
            group_label: label,
            voucher_count: count,
            total_amount: amount,
        })
        .collect())
}

// -------- Entry-level detail (used when a specific product is selected OR to expand a group row) --------

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct ExpenseDetail {
    pub voucher_no: String,
    pub voucher_date: String,
    pub account_name: String,
    pub product_name: Option<String>,
    pub amount: f64,
    pub narration: Option<String>,
}

#[tauri::command]
pub async fn get_expense_report_details(
    registry: State<'_, Arc<DbRegistry>>,
    from_date: String,
    to_date: String,
    product_id: Option<String>,   // filter to a specific product
    account_id: Option<String>,   // filter to a specific expense ledger
    group_by: Option<String>,     // when expanding a group row: "day"|"account"|"group"|"product"
    group_value: Option<String>,  // the group key value to filter on
) -> Result<Vec<ExpenseDetail>, String> {
    let pool = registry.active_pool().await?;

    let mut params: Vec<String> = Vec::new();
    let mut extra_where = String::new();

    // Specific product filter (entry-level product view)
    if let Some(ref pid) = product_id {
        extra_where.push_str(" AND vi.product_id = ?");
        params.push(pid.clone());
    }

    // Specific account filter
    if let Some(ref aid) = account_id {
        extra_where.push_str(" AND coa.id = ?");
        params.push(aid.clone());
    }

    // Group-row expansion filters
    if let (Some(gb), Some(gv)) = (&group_by, &group_value) {
        match gb.as_str() {
            "day" => {
                extra_where.push_str(" AND v.voucher_date = ?");
                params.push(gv.clone());
            }
            "account" => {
                extra_where.push_str(" AND coa.account_name = ?");
                params.push(gv.clone());
            }
            "group" => {
                extra_where.push_str(" AND COALESCE(coa.account_group, 'Other Expenses') = ?");
                params.push(gv.clone());
            }
            "product" => {
                extra_where.push_str(" AND p.code || ' - ' || p.name = ?");
                params.push(gv.clone());
            }
            _ => {}
        }
    }

    let query_str = if product_id.is_some() {
        format!(
            "SELECT
                v.voucher_no,
                v.voucher_date,
                coa.account_name,
                p.code || ' - ' || p.name AS product_name,
                CAST(vi.amount AS REAL) AS amount,
                COALESCE(vi.remarks, v.narration, '') AS narration
             FROM voucher_items vi
             JOIN vouchers v ON vi.voucher_id = v.id
             JOIN chart_of_accounts coa ON COALESCE(vi.ledger_id, v.party_id, v.account_id) = coa.id
             LEFT JOIN products p ON vi.product_id = p.id
             WHERE v.voucher_type = 'payment'
               AND (coa.account_type = 'Expense' OR coa.account_group IN ('Operating Expenses', 'Financial Expenses', 'Direct Expenses', 'Indirect Expenses', 'Discounts', 'Purchase Accounts'))
               AND v.deleted_at IS NULL
               {extra_where}
             ORDER BY v.voucher_date ASC, v.created_at ASC"
        )
    } else {
        format!(
            "SELECT
                v.voucher_no,
                v.voucher_date,
                coa.account_name,
                p.code || ' - ' || p.name AS product_name,
                CAST(vi.amount AS REAL) AS amount,
                COALESCE(vi.remarks, v.narration, '') AS narration
             FROM voucher_items vi
             JOIN vouchers v ON vi.voucher_id = v.id
             JOIN chart_of_accounts coa ON COALESCE(vi.ledger_id, v.party_id, v.account_id) = coa.id
             LEFT JOIN products p ON vi.product_id = p.id
             WHERE v.voucher_type = 'payment'
               AND (coa.account_type = 'Expense' OR coa.account_group IN ('Operating Expenses', 'Financial Expenses', 'Direct Expenses', 'Indirect Expenses', 'Discounts', 'Purchase Accounts'))
               AND v.voucher_date >= ?
               AND v.voucher_date <= ?
               AND v.deleted_at IS NULL
               {extra_where}
             ORDER BY v.voucher_date ASC, v.created_at ASC"
        )
    };

    let mut query = sqlx::query_as::<_, ExpenseDetail>(&query_str);
    if product_id.is_none() {
        query = query.bind(&from_date)
            .bind(&to_date);
    }
    for p in &params {
        query = query.bind(p);
    }

    query.fetch_all(&pool).await.map_err(|e| e.to_string())
}

// ============= LEDGER GROUP BALANCE =============

#[derive(Serialize, Deserialize)]
pub struct LedgerGroupBalanceRow {
    pub group_name: String,
    pub account_type: String,
    pub total_debit: f64,
    pub total_credit: f64,
    pub net_balance: f64,
    pub account_count: i64,
}

#[tauri::command]
pub async fn get_ledger_group_balance(
    registry: State<'_, Arc<DbRegistry>>,
    from_date: Option<String>,
    to_date: String,
    account_type_filter: Option<String>,
) -> Result<Vec<LedgerGroupBalanceRow>, String> {
    let pool = registry.active_pool().await?;

    let date_filter = if let Some(ref from) = from_date {
        format!(
            "AND v.voucher_date >= '{}' AND v.voucher_date <= '{}'",
            from, to_date
        )
    } else {
        format!("AND v.voucher_date <= '{}'", to_date)
    };

    let type_filter = match &account_type_filter {
        Some(t) if !t.is_empty() && t != "All" => {
            format!("AND coa.account_type = '{}'", t.replace('\'', "''"))
        }
        _ => String::new(),
    };

    let query = format!(
        "SELECT
            COALESCE(coa.account_group, 'Ungrouped') as group_name,
            coa.account_type,
            CAST(COALESCE(SUM(je.debit), 0) AS REAL) as total_debit,
            CAST(COALESCE(SUM(je.credit), 0) AS REAL) as total_credit,
            CAST(COALESCE(SUM(je.debit - je.credit), 0) AS REAL) as net_balance,
            COUNT(DISTINCT coa.id) as account_count
        FROM chart_of_accounts coa
        JOIN journal_entries je ON coa.id = je.account_id
        JOIN vouchers v ON je.voucher_id = v.id
        WHERE coa.deleted_at IS NULL AND coa.is_active = 1
          AND v.deleted_at IS NULL {}
        {}
        GROUP BY coa.account_group, coa.account_type
        HAVING total_debit > 0 OR total_credit > 0
        ORDER BY coa.account_type ASC, group_name ASC",
        date_filter, type_filter
    );

    let rows = sqlx::query_as::<_, (String, String, f64, f64, f64, i64)>(&query)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

    Ok(rows
        .into_iter()
        .map(|(group_name, account_type, total_debit, total_credit, net_balance, account_count)| {
            LedgerGroupBalanceRow {
                group_name,
                account_type,
                total_debit: round2(total_debit),
                total_credit: round2(total_credit),
                net_balance: round2(net_balance),
                account_count,
            }
        })
        .collect())
}

#[derive(Serialize, Deserialize)]
pub struct LedgerGroupAccountRow {
    pub account_id: String,
    pub account_code: String,
    pub account_name: String,
    pub account_type: String,
    pub total_debit: f64,
    pub total_credit: f64,
    pub net_balance: f64,
}

#[tauri::command]
pub async fn get_ledger_group_accounts(
    registry: State<'_, Arc<DbRegistry>>,
    group_name: String,
    from_date: Option<String>,
    to_date: String,
) -> Result<Vec<LedgerGroupAccountRow>, String> {
    let pool = registry.active_pool().await?;

    let date_filter = if let Some(ref from) = from_date {
        format!(
            "AND v.voucher_date >= '{}' AND v.voucher_date <= '{}'",
            from, to_date
        )
    } else {
        format!("AND v.voucher_date <= '{}'", to_date)
    };

    let query = format!(
        "SELECT
            coa.id as account_id,
            coa.account_code,
            coa.account_name,
            coa.account_type,
            CAST(COALESCE(SUM(je.debit), 0) AS REAL) as total_debit,
            CAST(COALESCE(SUM(je.credit), 0) AS REAL) as total_credit,
            CAST(COALESCE(SUM(je.debit - je.credit), 0) AS REAL) as net_balance
        FROM chart_of_accounts coa
        JOIN journal_entries je ON coa.id = je.account_id
        JOIN vouchers v ON je.voucher_id = v.id
        WHERE coa.deleted_at IS NULL AND coa.is_active = 1
          AND v.deleted_at IS NULL {}
          AND coa.account_group = ?
        GROUP BY coa.id, coa.account_code, coa.account_name, coa.account_type
        HAVING total_debit > 0 OR total_credit > 0
        ORDER BY coa.account_code ASC",
        date_filter
    );

    let rows = sqlx::query_as::<_, (String, String, String, String, f64, f64, f64)>(&query)
        .bind(&group_name)
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;

    Ok(rows
        .into_iter()
        .map(
            |(account_id, account_code, account_name, account_type, total_debit, total_credit, net_balance)| {
                LedgerGroupAccountRow {
                    account_id,
                    account_code,
                    account_name,
                    account_type,
                    total_debit: round2(total_debit),
                    total_credit: round2(total_credit),
                    net_balance: round2(net_balance),
                }
            },
        )
        .collect())
}

