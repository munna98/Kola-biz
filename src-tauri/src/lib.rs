mod commands;
pub mod cloud_sync;
mod company_db;
mod db;
pub mod license;
mod seeds;
pub mod template_engine; // Public so commands can use it
pub mod utils;
pub mod voucher_seq; // Shared voucher number generation 

use commands::*;
use tauri::Manager;

/// Returns the app version from tauri.conf.json (embedded at compile time).
#[tauri::command]
fn get_app_version() -> String {
    let conf = include_str!("../tauri.conf.json");
    serde_json::from_str::<serde_json::Value>(conf)
        .ok()
        .and_then(|v| v["version"].as_str().map(|s| s.to_string()))
        .unwrap_or_else(|| "unknown".to_string())
}

#[tauri::command]
fn exit_app(app_handle: tauri::AppHandle) {
    app_handle.exit(0);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            // Initialize the DbRegistry (master.db + company pool management)
            let registry = tauri::async_runtime::block_on(async {
                company_db::init_registry(app.handle()).await
            })?;

            // Auto-activate the primary company on startup (if one is set)
            let handle = app.handle().clone();
            let reg_clone = registry.clone();
            tauri::async_runtime::block_on(async move {
                if let Some(primary_id) = reg_clone.get_primary_company_id().await {
                    let _ = reg_clone.set_active_company(&primary_id, &handle).await;
                }
            });

            // Start automated backups task
            setup_automated_backups(app.handle().clone(), registry.clone());
            cloud_sync::start_background_sync(registry.clone(), 60);

            // Store AppHandle so background sync can emit Tauri events to the frontend
            let reg_for_handle = registry.clone();
            let handle_clone = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                reg_for_handle.set_app_handle(handle_clone).await;
            });

            app.manage(registry);

            // Initialize session store for authentication
            let session_store = commands::auth::SessionStore::new();
            app.manage(session_store);

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // ---- First-Run Setup ----
            check_first_run,
            create_first_company,
            // ---- Company Management ----
            list_companies,
            get_active_company,
            switch_company,
            create_company,
            rename_company,
            soft_delete_company,
            hard_delete_company,
            set_primary_company,
            set_secondary_company,
            sync_secondary_to_primary,
            pick_database_file,
            import_company_database,
            restore_active_company_from_backup,
            test_cloud_connection,
            bootstrap_cloud_database,
            update_company_cloud_config,
            get_company_cloud_config,
            trigger_manual_sync,
            connect_cloud_company,
            // Units
            get_units,
            create_unit,
            update_unit,
            delete_unit,
            // Product Groups
            get_product_groups,
            create_product_group,
            update_product_group,
            delete_product_group,
            // Product Brands
            get_product_brands,
            create_product_brand,
            update_product_brand,
            delete_product_brand,
            // Product Colors
            get_product_colors,
            create_product_color,
            update_product_color,
            delete_product_color,
            // Products
            get_products,
            get_all_product_unit_conversions,
            get_product_unit_conversions,
            create_product,
            batch_create_products,
            update_product,
            update_multiple_product_rates,
            update_multiple_product_suppliers,
            delete_product,
            get_deleted_products,
            restore_product,
            hard_delete_product,
            get_next_product_code,
            upload_product_image,
            get_product_images,
            delete_product_image,
            reorder_product_images,
            sync_all_to_r2,
            share_listing_to_whatsapp,
            get_product_trace,
            // Services
            get_next_service_code,
            get_services,
            create_service,
            update_service,
            delete_service,
            // Customers
            get_customers,
            create_customer,
            batch_create_customers,
            update_customer,
            delete_customer,
            get_deleted_customers,
            restore_customer,
            hard_delete_customer,
            get_next_customer_code,
            // Suppliers
            get_suppliers,
            create_supplier,
            batch_create_suppliers,
            update_supplier,
            delete_supplier,
            get_deleted_suppliers,
            restore_supplier,
            hard_delete_supplier,
            get_next_supplier_code,
            // Routes
            list_routes,
            create_route,
            update_route,
            delete_route,
            // Chart of Accounts
            get_chart_of_accounts,
            get_next_account_code,
            create_chart_of_account,
            update_chart_of_account,
            delete_chart_of_account,
            get_deleted_chart_of_accounts,
            restore_chart_of_account,
            hard_delete_chart_of_account,
            get_account_types,
            get_account_groups,
            get_all_account_groups,
            get_account_group_tree,
            get_accounts_by_groups,
            create_account_group,
            delete_account_group,
            // Cash & Bank Accounts
            get_cash_bank_accounts,
            // Purchase Invoices
            get_purchase_invoices,
            get_purchase_invoice,
            get_purchase_invoice_items,
            create_purchase_invoice,
            update_purchase_invoice,
            delete_purchase_invoice,
            // Purchase Returns
            get_purchase_returns,
            get_purchase_return,
            get_purchase_return_items,
            create_purchase_return,
            update_purchase_return,
            delete_purchase_return,
            // Sales Invoices
            get_sales_invoices,
            get_sales_invoice,
            get_sales_invoice_items,
            get_recent_ship_to_addresses,
            get_recent_export_details,
            create_sales_invoice,
            update_sales_invoice,
            delete_sales_invoice,
            get_sales_quotations,
            get_sales_quotation,
            get_sales_quotation_items,
            create_sales_quotation,
            update_sales_quotation,
            delete_sales_quotation,
            // Delivery Notes
            get_delivery_notes,
            get_delivery_note,
            get_delivery_note_items,
            create_delivery_note,
            update_delivery_note,
            delete_delivery_note,
            get_party_phone_for_voucher,
            open_whatsapp_url,
            // Sales Returns
            get_sales_returns,
            get_sales_return,
            get_sales_return_items,
            create_sales_return,
            update_sales_return,
            delete_sales_return,
            // Payments
            create_payment,
            update_payment,
            get_payments,
            get_payment,
            get_payment_items,
            delete_payment,
            // Receipts
            create_receipt,
            update_receipt,
            get_receipts,
            get_receipt,
            get_receipt_items,
            delete_receipt,
            // Journal Entries
            create_journal_entry,
            get_journal_entries,
            get_journal_entry,
            get_journal_entry_lines,
            update_journal_entry,
            delete_journal_entry,
            // Opening Balance
            create_opening_balance,
            get_opening_balances,
            get_opening_balance,
            get_opening_balance_lines,
            update_opening_balance,
            delete_opening_balance,
            // Reports
            get_trial_balance,
            get_ledger_report,
            get_balance_sheet,
            get_profit_loss,
            get_cash_flow,
            get_cash_flow_drilldown,
            get_day_book,
            get_party_outstanding,
            get_party_invoice_details,
            get_stock_report,
            get_stock_movements,
            get_product_stock_qty,
            get_transaction_report,
            get_product_transaction_report,
            get_sales_return_report,
            get_product_profit_report,
            get_product_profit_invoices,
            get_expense_report,
            get_expense_report_details,
            get_ledger_group_balance,
            get_ledger_group_accounts,
            commands::parties::get_all_parties,
            commands::parties::get_party_currency_info,
            // User Management (New)
            commands::auth::get_users,
            commands::auth::create_user,
            commands::auth::update_user,
            commands::auth::delete_user,
            commands::auth::reset_user_password,
            // Roles & Permissions
            commands::auth::get_roles,
            commands::auth::create_role,
            commands::auth::update_role,
            commands::auth::delete_role,
            commands::auth::get_user_permissions,
            commands::auth::save_user_permissions,
            // Dashboard
            get_dashboard_metrics,
            get_revenue_trend,
            get_top_products,
            get_cash_flow_summary,
            get_stock_alerts,
            get_recent_activity,
            get_product_groups_distribution,
            // Voucher Navigation
            list_vouchers,
            get_last_voucher_id,
            get_previous_voucher_id,
            get_next_voucher_id,
            get_voucher_by_id,
            // Company Profile
            get_company_profile,
            update_company_profile,
            get_countries,
            get_currencies,
            // Invoice Templates
            render_invoice,
            render_invoice_bundle,
            get_invoice_templates,
            get_print_templates_for_voucher,
            set_default_template,
            set_template_include_in_print,
            update_template_settings,
            get_designer_template,
            save_designer_template,
            reset_template_to_default,
            // Allocations
            get_outstanding_invoices,
            create_allocation,
            get_payment_allocations,
            get_invoice_allocations,
            get_invoice_allocations_with_details,
            delete_allocation,
            create_quick_payment,
            update_quick_payment,
            // Cash/Bank Invoice Splits
            get_cash_invoice_splits,
            adjust_cash_invoice_splits,
            // Allocations
            commands::entries::get_account_balance,
            commands::entries::get_account_balance_info,
            commands::entries::get_pending_invoices,
            // PDF Export
            generate_ledger_pdf,
            generate_balance_sheet_pdf,
            generate_profit_loss_pdf,
            generate_day_book_pdf,
            generate_stock_report_pdf,
            generate_outstanding_pdf,
            generate_expense_pdf,
            generate_transaction_report_pdf,
            generate_product_profit_pdf,
            get_downloads_path,
            save_invoice_pdf,
            // Employees
            create_employee,
            get_employees,
            update_employee,
            delete_employee,
            get_next_employee_code,
            // Authentication
            check_if_users_exist,
            create_initial_user,
            login,
            logout,
            check_session,
            // App Info
            get_app_version,
            exit_app,
            // License
            get_license_info,
            activate_license,
            download_and_install_update,
            // Settings & Printing
            get_app_setting,
            set_app_setting,
            get_print_settings,
            save_print_settings,
            get_system_printers,
            get_default_printer,
            print_silently,
            get_voucher_settings,
            save_voucher_settings,
            reset_database_data,
            execute_raw_query,
            create_manual_backup,
            get_backup_config,
            save_backup_config,
            pick_backup_folder,
            open_backup_folder,
            list_recent_backups,
            create_full_manual_backup,
            // Voucher Sequence Management
            list_voucher_sequences,
            update_voucher_sequence,
            preview_voucher_number,
            get_next_voucher_number_preview,
            reassign_voucher_numbers,
            // Deleted Vouchers Management
            get_deleted_vouchers,
            restore_voucher,
            hard_delete_voucher,
            hard_delete_all_deleted_vouchers,
            // Opening Stock
            commands::opening_stock::get_opening_stocks,
            commands::opening_stock::get_opening_stock,
            commands::opening_stock::get_opening_stock_items,
            commands::opening_stock::create_opening_stock,
            commands::opening_stock::update_opening_stock,
            commands::opening_stock::delete_opening_stock,
            // Stock Journal
            commands::stock_journal::get_stock_journal,
            commands::stock_journal::get_stock_journal_items,
            commands::stock_journal::create_stock_journal,
            commands::stock_journal::update_stock_journal,
            commands::stock_journal::delete_stock_journal,
            // Stock Adjustment
            commands::stock_adjustment::get_stock_adjustments,
            commands::stock_adjustment::get_stock_adjustment,
            commands::stock_adjustment::get_stock_adjustment_items,
            commands::stock_adjustment::create_stock_adjustment,
            commands::stock_adjustment::update_stock_adjustment,
            commands::stock_adjustment::delete_stock_adjustment,
            // GST
            get_gst_tax_slabs,
            create_gst_tax_slab,
            update_gst_tax_slab,
            delete_gst_tax_slab,
            get_gst_settings,
            save_gst_settings,
            get_gstr1_summary,
            get_gstr3b_summary,
            // Price Categories
            list_price_categories,
            create_price_category,
            update_price_category,
            delete_price_category,
            get_product_price_list,
            upsert_product_price_list,
            get_price_for_product_unit,
            get_product_all_category_prices,
            // Customer Price Category
            set_customer_price_category,
            get_account_price_category,
            // Custom Orders
            commands::custom_orders::list_custom_orders,
            commands::custom_orders::get_custom_order,
            commands::custom_orders::create_custom_order,
            commands::custom_orders::update_custom_order,
            commands::custom_orders::delete_custom_order,
            commands::custom_orders::finalize_custom_order,
            commands::custom_orders::record_custom_order_advance,
            commands::custom_orders::get_custom_order_by_invoice,
            commands::custom_orders::get_custom_order_payments,
            commands::custom_orders::get_custom_orders_margin_report,
            commands::templates::render_custom_order_slip,
            commands::templates::render_co_invoice,
            // Service Orders (Mobile Repair Module)
            commands::service_orders::list_service_orders,
            commands::service_orders::get_service_order,
            commands::service_orders::create_service_order,
            commands::service_orders::update_service_order,
            commands::service_orders::update_service_order_status,
            commands::service_orders::record_service_advance,
            commands::service_orders::finalize_service_order,
            commands::service_orders::delete_service_order,
            commands::service_orders::get_technician_commission_report,
            commands::service_orders::get_service_order_receipts,
            commands::service_orders::update_service_order_receipt,
            commands::service_orders::delete_service_order_receipt,

        ])
        .plugin(tauri_plugin_opener::init())
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            if let tauri::RunEvent::ExitRequested { .. } = event {
                let registry = app_handle.state::<std::sync::Arc<crate::company_db::DbRegistry>>();
                let handle = app_handle.clone();
                
                // Block the exit process until the backup is completed
                tauri::async_runtime::block_on(async {
                    let exit_str = sqlx::query_scalar::<_, String>(
                        "SELECT setting_value FROM app_settings WHERE setting_key = 'auto_backup_on_exit'",
                    )
                    .fetch_optional(&registry.master_pool)
                    .await
                    .unwrap_or(None);

                    let backup_on_exit = exit_str.map(|v| v != "false").unwrap_or(true);
                    if backup_on_exit {
                        println!("Performing backup on exit...");
                        if let Err(e) = crate::commands::run_automated_backup_cycle(&handle, &registry).await {
                            eprintln!("Failed to backup on exit: {}", e);
                        } else {
                            println!("Exit backup completed successfully.");
                        }
                    } else {
                        println!("Backup on exit is disabled in settings.");
                    }
                });
            }
        });
}
