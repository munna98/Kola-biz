use sqlx::SqlitePool;
use uuid::Uuid;
use base64::{Engine as _, engine::general_purpose};

// Consolidated Templates
const A4_HTML: &str = include_str!("../../resources/templates/a4_professional.html");
const A4_CSS: &str = include_str!("../../resources/templates/a4_professional.css");

const THERMAL_80MM_HTML: &str = include_str!("../../resources/templates/thermal_80mm.html");
const THERMAL_80MM_CSS: &str = include_str!("../../resources/templates/thermal_80mm.css");

const THERMAL_RECEIPT_HTML: &str = include_str!("../../resources/templates/thermal_receipt.html");
const THERMAL_PAYMENT_HTML: &str = include_str!("../../resources/templates/thermal_payment.html");

const MINIMAL_HTML: &str = include_str!("../../resources/templates/minimal_clean.html");
const MINIMAL_CSS: &str = include_str!("../../resources/templates/minimal_clean.css");

const GST_TAX_INVOICE_HTML: &str = include_str!("../../resources/templates/tax_invoice_gst.html");
const GST_TAX_INVOICE_CSS: &str = include_str!("../../resources/templates/tax_invoice_gst.css");

const GST_STD_INVOICE_HTML: &str = include_str!("../../resources/templates/tax_invoice_gst_standard.html");
const GST_STD_INVOICE_CSS: &str = include_str!("../../resources/templates/tax_invoice_gst_standard.css");
/// Background image for the standard GST template (embedded at compile time)
const GST_STD_BG_BYTES: &[u8] = include_bytes!("../../resources/templates/tax_invoice_gst_bg.png");

const DELIVERY_NOTE_HTML: &str = include_str!("../../resources/templates/delivery_note_a4.html");
const DELIVERY_NOTE_CSS: &str = include_str!("../../resources/templates/delivery_note_a4.css");

const EXPORT_INVOICE_HTML: &str = include_str!("../../resources/templates/export_invoice.html");
const EXPORT_INVOICE_CSS: &str = include_str!("../../resources/templates/export_invoice.css");

const PACKING_SLIP_EXPORT_HTML: &str = include_str!("../../resources/templates/packing_slip_export.html");
const PACKING_SLIP_EXPORT_CSS: &str = include_str!("../../resources/templates/packing_slip_export.css");

fn split_template(html: &str) -> (String, String, String) {
    let sections: Vec<&str> = html.split("<!-- [").collect();
    let mut header = String::new();
    let mut body = String::new();
    let mut footer = String::new();

    for section in sections {
        if section.starts_with("HEADER] -->") {
            header = section.replacen("HEADER] -->", "", 1).trim().to_string();
        } else if section.starts_with("BODY] -->") {
            body = section.replacen("BODY] -->", "", 1).trim().to_string();
        } else if section.starts_with("FOOTER] -->") {
            footer = section.replacen("FOOTER] -->", "", 1).trim().to_string();
        }
    }

    (header, body, footer)
}

pub async fn seed_handlebars_templates(
    pool: &SqlitePool,
) -> Result<(), Box<dyn std::error::Error>> {
    // Professional A4 Template
    let (a4_h, a4_b, a4_f) = split_template(A4_HTML);
    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-SI-001")
    .bind("Professional A4 Invoice")
    .bind("Modern professional invoice with complete company branding and detailed line items")
    .bind("sales_invoice")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&a4_h)
    .bind(&a4_b)
    .bind(&a4_f)
    .bind(A4_CSS)
    .bind(1)
    .execute(pool)
    .await?;

    // Thermal 80mm Template
    let (t80_h, t80_b, t80_f) = split_template(THERMAL_80MM_HTML);
    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-SI-002")
    .bind("Thermal 80mm Receipt")
    .bind("Compact receipt for 80mm thermal printers (POS systems)")
    .bind("sales_invoice")
    .bind("thermal_80mm")
    .bind("compact")
    .bind(&t80_h)
    .bind(&t80_b)
    .bind(&t80_f)
    .bind(THERMAL_80MM_CSS)
    .bind(0)
    .execute(pool)
    .await?;


    // Sales Quotation Professional A4 Template
    let sq_h = a4_h.replace("INVOICE", "QUOTATION").replace("Invoice No:", "Quotation No:").replace("invoice", "quotation");
    let sq_b = a4_b.replace("Invoice", "Quotation");
    let sq_f = a4_f.replace("invoice", "quotation");

    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-SQ-001")
    .bind("Professional A4 Quotation")
    .bind("Modern professional quotation format")
    .bind("sales_quotation")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&sq_h)
    .bind(&sq_b)
    .bind(&sq_f)
    .bind(A4_CSS)
    .bind(1)
    .execute(pool)
    .await?;

    // Sales Quotation Thermal 80mm Template
    let sq_t80_h = t80_h.replace("INVOICE", "QUOTATION").replace("Invoice:", "Quotation:");
    let sq_t80_b = t80_b.clone();
    let sq_t80_f = t80_f.clone();

    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-SQ-002")
    .bind("Thermal 80mm Quotation")
    .bind("Compact quotation format for 80mm thermal printers")
    .bind("sales_quotation")
    .bind("thermal_80mm")
    .bind("compact")
    .bind(&sq_t80_h)
    .bind(&sq_t80_b)
    .bind(&sq_t80_f)
    .bind(THERMAL_80MM_CSS)
    .bind(0)
    .execute(pool)
    .await?;

    // ==================== DELIVERY NOTE TEMPLATES ====================

    // Delivery Note Professional A4 Template (dedicated DN layout)
    let (dn_h, dn_b, dn_f) = split_template(DELIVERY_NOTE_HTML);

    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-DN-001")
    .bind("Professional A4 Delivery Note")
    .bind("Dedicated delivery note layout with quantity-only table, signature boxes and no pricing")
    .bind("delivery_note")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&dn_h)
    .bind(&dn_b)
    .bind(&dn_f)
    .bind(DELIVERY_NOTE_CSS)
    .bind(1)
    .execute(pool)
    .await?;

    // Delivery Note Thermal 80mm Template (reuse thermal but with DN labels)
    let (dn_t80_h, dn_t80_b, dn_t80_f) = split_template(THERMAL_80MM_HTML);
    let dn_t80_h = dn_t80_h.replace("INVOICE", "DELIVERY NOTE");
    let dn_t80_b = dn_t80_b.replace("Invoice", "Delivery Note");

    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-DN-002")
    .bind("Thermal 80mm Delivery Note")
    .bind("Compact delivery note for 80mm thermal printers")
    .bind("delivery_note")
    .bind("thermal_80mm")
    .bind("compact")
    .bind(&dn_t80_h)
    .bind(&dn_t80_b)
    .bind(&dn_t80_f)
    .bind(THERMAL_80MM_CSS)
    .bind(0)
    .execute(pool)
    .await?;

    let (min_h, min_b, min_f) = split_template(MINIMAL_HTML);
    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css, 
            show_logo, show_company_address, show_party_name, show_party_address, 
            show_bank_details, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-SI-003")
    .bind("Minimal Clean Invoice")
    .bind("Clean, minimalist invoice design with clear typography and professional spacing")
    .bind("sales_invoice")
    .bind("a4_portrait")
    .bind("minimal")
    .bind(&min_h)
    .bind(&min_b)
    .bind(&min_f)
    .bind(MINIMAL_CSS)
    .bind(1) // show_logo
    .bind(1) // show_company_address
    .bind(1) // show_party_name
    .bind(1) // show_party_address
    .bind(1) // show_bank_details
    .bind(0) // not default
    .execute(pool)
    .await?;

    // ==================== PURCHASE INVOICE TEMPLATES ====================

    // Purchase Invoice A4 (Reuse Professional A4)
    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-PI-001")
    .bind("Standard Purchase Order")
    .bind("Professional purchase invoice format")
    .bind("purchase_invoice")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&a4_h)
    .bind(&a4_b)
    .bind(&a4_f)
    .bind(A4_CSS)
    .bind(1)
    .execute(pool)
    .await?;

    // Purchase Invoice Thermal (Reuse Thermal)
    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-PI-002")
    .bind("Thermal Purchase Receipt")
    .bind("Thermal print format for purchase invoices")
    .bind("purchase_invoice")
    .bind("thermal_80mm")
    .bind("compact")
    .bind(&t80_h)
    .bind(&t80_b)
    .bind(&t80_f)
    .bind(THERMAL_80MM_CSS)
    .bind(0)
    .execute(pool)
    .await?;

    // Update default templates with latest content — but ONLY if user hasn't customized them via designer
    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-SI-001' AND design_mode != 'designer'")
        .bind(&a4_h)
        .bind(&a4_b)
        .bind(&a4_f)
        .bind(A4_CSS)
        .execute(pool)
        .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-SI-002' AND design_mode != 'designer'")
        .bind(&t80_h)
        .bind(&t80_b)
        .bind(&t80_f)
        .bind(THERMAL_80MM_CSS)
        .execute(pool)
        .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-SI-003' AND design_mode != 'designer'")
        .bind(&min_h)
        .bind(&min_b)
        .bind(&min_f)
        .bind(MINIMAL_CSS)
        .execute(pool)
        .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-SQ-001' AND design_mode != 'designer'")
        .bind(&sq_h)
        .bind(&sq_b)
        .bind(&sq_f)
        .bind(A4_CSS)
        .execute(pool)
        .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-SQ-002' AND design_mode != 'designer'")
        .bind(&sq_t80_h)
        .bind(&sq_t80_b)
        .bind(&sq_t80_f)
        .bind(THERMAL_80MM_CSS)
        .execute(pool)
        .await?;

    // Update Purchase Invoice Templates
    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-PI-001' AND design_mode != 'designer'")
        .bind(&a4_h)
        .bind(&a4_b)
        .bind(&a4_f)
        .bind(A4_CSS)
        .execute(pool)
        .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-PI-002' AND design_mode != 'designer'")
        .bind(&t80_h)
        .bind(&t80_b)
        .bind(&t80_f)
        .bind(THERMAL_80MM_CSS)
        .execute(pool)
        .await?;

    // Update Delivery Note Templates
    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-DN-001' AND design_mode != 'designer'")
        .bind(&dn_h)
        .bind(&dn_b)
        .bind(&dn_f)
        .bind(DELIVERY_NOTE_CSS)
        .execute(pool)
        .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-DN-002' AND design_mode != 'designer'")
        .bind(&dn_t80_h)
        .bind(&dn_t80_b)
        .bind(&dn_t80_f)
        .bind(THERMAL_80MM_CSS)
        .execute(pool)
        .await?;

    // ==================== GST TAX INVOICE TEMPLATES ====================

    let (gst_h, gst_b, gst_f) = split_template(GST_TAX_INVOICE_HTML);

    // Sales — GST Tax Invoice
    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css,
            show_gstin, show_item_hsn, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-SI-GST-001")
    .bind("GST Tax Invoice (Tally Style)")
    .bind("Tally-compatible Tax Invoice with HSN/SAC, CGST/SGST/IGST breakup, e-Invoice block")
    .bind("sales_invoice")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&gst_h)
    .bind(&gst_b)
    .bind(&gst_f)
    .bind(GST_TAX_INVOICE_CSS)
    .bind(1) // show_gstin
    .bind(1) // show_item_hsn
    .bind(0) // not default (keep existing default)
    .execute(pool)
    .await?;

    // Purchase — GST Tax Invoice
    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css,
            show_gstin, show_item_hsn, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-PI-GST-001")
    .bind("GST Tax Invoice — Purchase (Tally Style)")
    .bind("Tally-compatible Tax Invoice for purchase vouchers")
    .bind("purchase_invoice")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&gst_h)
    .bind(&gst_b)
    .bind(&gst_f)
    .bind(GST_TAX_INVOICE_CSS)
    .bind(1) // show_gstin
    .bind(1) // show_item_hsn
    .bind(0) // not default
    .execute(pool)
    .await?;

    // Refresh GST templates on every startup (unless user has customised via designer)
    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-SI-GST-001' AND design_mode != 'designer'")
        .bind(&gst_h)
        .bind(&gst_b)
        .bind(&gst_f)
        .bind(GST_TAX_INVOICE_CSS)
        .execute(pool)
        .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-PI-GST-001' AND design_mode != 'designer'")
        .bind(&gst_h)
        .bind(&gst_b)
        .bind(&gst_f)
        .bind(GST_TAX_INVOICE_CSS)
        .execute(pool)
        .await?;

    // ==================== EXPORT INVOICE TEMPLATE ====================

    let (exp_h, exp_b, exp_f) = split_template(EXPORT_INVOICE_HTML);

    // Sales — Export Invoice (LUT / Bond)
    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css,
            show_gstin, show_item_hsn, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-SI-EXP-001")
    .bind("Export Invoice Design")
    .bind("Export Invoice under bond or LUT with country of origin/destination and export data details")
    .bind("sales_invoice")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&exp_h)
    .bind(&exp_b)
    .bind(&exp_f)
    .bind(EXPORT_INVOICE_CSS)
    .bind(1) // show_gstin
    .bind(1) // show_item_hsn
    .bind(0) // not default
    .execute(pool)
    .await?;

    // Refresh Export template on startup (unless user has customised via designer)
    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-SI-EXP-001' AND design_mode != 'designer'")
        .bind(&exp_h)
        .bind(&exp_b)
        .bind(&exp_f)
        .bind(EXPORT_INVOICE_CSS)
        .execute(pool)
        .await?;

    // ==================== PACKING SLIP (EXPORT) TEMPLATE ====================

    let (pkg_h, pkg_b, pkg_f) = split_template(PACKING_SLIP_EXPORT_HTML);

    // Sales — Packing Slip (Export)
    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css,
            show_gstin, show_item_hsn, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-SI-PKG-001")
    .bind("Packing Slip (Export)")
    .bind("Export Packing Slip with package no, size, units/carton, total weight and net weight")
    .bind("sales_invoice")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&pkg_h)
    .bind(&pkg_b)
    .bind(&pkg_f)
    .bind(PACKING_SLIP_EXPORT_CSS)
    .bind(1) // show_gstin
    .bind(0) // show_item_hsn
    .bind(0) // not default
    .execute(pool)
    .await?;

    // Refresh Packing Slip template on startup (unless user has customised via designer)
    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-SI-PKG-001' AND design_mode != 'designer'")
        .bind(&pkg_h)
        .bind(&pkg_b)
        .bind(&pkg_f)
        .bind(PACKING_SLIP_EXPORT_CSS)
        .execute(pool)
        .await?;

    // ==================== GST TAX INVOICE STANDARD STYLE ====================

    let (gst_std_h, gst_std_b, gst_std_f) = split_template(GST_STD_INVOICE_HTML);

    // Build CSS with the background image embedded as a base64 data URL.
    // This means the template is fully self-contained — no external file references.
    let bg_b64 = general_purpose::STANDARD.encode(GST_STD_BG_BYTES);
    let gst_std_css_with_bg = format!(
        "{}\n.gst-bg-page {{ background-image: url('data:image/png;base64,{}'); }}",
        GST_STD_INVOICE_CSS, bg_b64
    );

    // Sales Invoice — GST Standard Style
    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css,
            show_gstin, show_item_hsn, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-SI-GST-002")
    .bind("GST Tax Invoice (Standard Style)")
    .bind("Standard GST Tax Invoice — uses background image scan as form, data overlaid with absolute positioning")
    .bind("sales_invoice")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&gst_std_h)
    .bind(&gst_std_b)
    .bind(&gst_std_f)
    .bind(&gst_std_css_with_bg)
    .bind(1) // show_gstin
    .bind(1) // show_item_hsn
    .bind(0) // not default
    .execute(pool)
    .await?;

    // Sales Return — GST Standard Style (Credit Note)
    let sr_gst_std_h = gst_std_h.clone();
    let sr_gst_std_b = gst_std_b.clone();
    let sr_gst_std_f = gst_std_f.clone();

    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css,
            show_gstin, show_item_hsn, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-SR-GST-002")
    .bind("GST Credit Note (Standard Style)")
    .bind("Standard GST Credit Note for sales returns — background image scan")
    .bind("sales_return")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&sr_gst_std_h)
    .bind(&sr_gst_std_b)
    .bind(&sr_gst_std_f)
    .bind(&gst_std_css_with_bg)
    .bind(1) // show_gstin
    .bind(1) // show_item_hsn
    .bind(0) // not default
    .execute(pool)
    .await?;

    // Purchase Return — GST Standard Style (Debit Note)
    let pr_gst_std_h = gst_std_h.clone();
    let pr_gst_std_b = gst_std_b.clone();
    let pr_gst_std_f = gst_std_f.clone();

    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css,
            show_gstin, show_item_hsn, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-PR-GST-002")
    .bind("GST Debit Note (Standard Style)")
    .bind("Standard GST Debit Note for purchase returns — background image scan")
    .bind("purchase_return")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&pr_gst_std_h)
    .bind(&pr_gst_std_b)
    .bind(&pr_gst_std_f)
    .bind(&gst_std_css_with_bg)
    .bind(1) // show_gstin
    .bind(1) // show_item_hsn
    .bind(0) // not default
    .execute(pool)
    .await?;

    // Refresh Standard GST templates on startup (unless customised via designer)
    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-SI-GST-002' AND design_mode != 'designer'")
        .bind(&gst_std_h)
        .bind(&gst_std_b)
        .bind(&gst_std_f)
        .bind(&gst_std_css_with_bg)
        .execute(pool)
        .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-SR-GST-002' AND design_mode != 'designer'")
        .bind(&sr_gst_std_h)
        .bind(&sr_gst_std_b)
        .bind(&sr_gst_std_f)
        .bind(&gst_std_css_with_bg)
        .execute(pool)
        .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-PR-GST-002' AND design_mode != 'designer'")
        .bind(&pr_gst_std_h)
        .bind(&pr_gst_std_b)
        .bind(&pr_gst_std_f)
        .bind(&gst_std_css_with_bg)
        .execute(pool)
        .await?;

    // ==================== SALES RETURN TEMPLATES ====================

    // Sales Return A4 (Professional)
    let sr_a4_h = a4_h.replace("INVOICE", "CREDIT NOTE").replace("Invoice No:", "Return No:").replace("invoice", "sales_return");
    let sr_a4_b = a4_b.replace("Invoice", "Sales Return");
    let sr_a4_f = a4_f.replace("invoice", "sales_return");

    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-SR-001")
    .bind("Professional A4 Credit Note")
    .bind("Modern professional Credit Note format for sales returns")
    .bind("sales_return")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&sr_a4_h)
    .bind(&sr_a4_b)
    .bind(&sr_a4_f)
    .bind(A4_CSS)
    .bind(1)
    .execute(pool)
    .await?;

    // Sales Return Thermal
    let sr_t80_h = t80_h.replace("Invoice:", "Credit Note:");
    let sr_t80_b = t80_b.clone();
    let sr_t80_f = t80_f.clone();

    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-SR-002")
    .bind("Thermal Credit Note Receipt")
    .bind("Thermal print format for credit notes (Sales Returns)")
    .bind("sales_return")
    .bind("thermal_80mm")
    .bind("compact")
    .bind(&sr_t80_h)
    .bind(&sr_t80_b)
    .bind(&sr_t80_f)
    .bind(THERMAL_80MM_CSS)
    .bind(0)
    .execute(pool)
    .await?;

    // Sales Return GST Tax Invoice
    let sr_gst_h = gst_h.replace("TAX INVOICE", "CREDIT NOTE").replace("Invoice No:", "Credit Note No:").replace("invoice", "sales_return");
    let sr_gst_b = gst_b.replace("Invoice", "Sales Return");
    let sr_gst_f = gst_f.replace("invoice", "sales_return");

    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css,
            show_gstin, show_item_hsn, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-SR-GST-001")
    .bind("GST Credit Note (Tally Style)")
    .bind("Tally-compatible Credit Note for sales returns with GST breakup")
    .bind("sales_return")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&sr_gst_h)
    .bind(&sr_gst_b)
    .bind(&sr_gst_f)
    .bind(GST_TAX_INVOICE_CSS)
    .bind(1) // show_gstin
    .bind(1) // show_item_hsn
    .bind(0) // not default
    .execute(pool)
    .await?;

    // Update Sales Return templates on start (if design_mode != 'designer')
    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-SR-001' AND design_mode != 'designer'")
        .bind(&sr_a4_h)
        .bind(&sr_a4_b)
        .bind(&sr_a4_f)
        .bind(A4_CSS)
        .execute(pool)
        .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-SR-002' AND design_mode != 'designer'")
        .bind(&sr_t80_h)
        .bind(&sr_t80_b)
        .bind(&sr_t80_f)
        .bind(THERMAL_80MM_CSS)
        .execute(pool)
        .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-SR-GST-001' AND design_mode != 'designer'")
        .bind(&sr_gst_h)
        .bind(&sr_gst_b)
        .bind(&sr_gst_f)
        .bind(GST_TAX_INVOICE_CSS)
        .execute(pool)
        .await?;

    // ==================== PURCHASE RETURN TEMPLATES ====================

    // Purchase Return A4 (Professional Debit Note)
    let pr_a4_h = a4_h
        .replace(">INVOICE<", ">DEBIT NOTE<")
        .replace("Invoice No:", "Debit Note No:")
        .replace("Bill To:", "Supplier:");
    let pr_a4_b = a4_b.clone();
    let pr_a4_f = a4_f.clone();

    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css,
            show_gstin, show_item_hsn, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-PR-001")
    .bind("Professional A4 Debit Note")
    .bind("Modern professional Debit Note format for purchase returns")
    .bind("purchase_return")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&pr_a4_h)
    .bind(&pr_a4_b)
    .bind(&pr_a4_f)
    .bind(A4_CSS)
    .bind(1) // show_gstin
    .bind(1) // show_item_hsn
    .bind(1) // default for purchase_return
    .execute(pool)
    .await?;

    // Purchase Return GST Debit Note (Tally Style)
    let pr_gst_h = gst_h
        .replace("Tax Invoice", "Debit Note")
        .replace("Invoice No.", "Debit Note No.")
        .replace("Buyer (Bill to)", "Party (Supplier)")
        .replace("Consignee (Ship to)", "Supplier (Ship to)");
    let pr_gst_b = gst_b.clone();
    let pr_gst_f = gst_f
        .replace("this invoice", "this debit note")
        .replace("Computer Generated Invoice", "Computer Generated Debit Note");

    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css,
            show_gstin, show_item_hsn, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-PR-GST-001")
    .bind("GST Debit Note (Tally Style)")
    .bind("Tally-compatible Debit Note for purchase returns with HSN/SAC and CGST/SGST/IGST breakup")
    .bind("purchase_return")
    .bind("a4_portrait")
    .bind("standard")
    .bind(&pr_gst_h)
    .bind(&pr_gst_b)
    .bind(&pr_gst_f)
    .bind(GST_TAX_INVOICE_CSS)
    .bind(1) // show_gstin
    .bind(1) // show_item_hsn
    .bind(0) // not default (user can set as default in Invoice Settings)
    .execute(pool)
    .await?;

    // Update Purchase Return templates on start (if design_mode != 'designer')
    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-PR-001' AND design_mode != 'designer'")
        .bind(&pr_a4_h)
        .bind(&pr_a4_b)
        .bind(&pr_a4_f)
        .bind(A4_CSS)
        .execute(pool)
        .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-PR-GST-001' AND design_mode != 'designer'")
        .bind(&pr_gst_h)
        .bind(&pr_gst_b)
        .bind(&pr_gst_f)
        .bind(GST_TAX_INVOICE_CSS)
        .execute(pool)
        .await?;

    // ==================== RECEIPT TEMPLATES ====================

    // Receipt Thermal
    let (rc_h, rc_b, rc_f) = split_template(THERMAL_RECEIPT_HTML);
    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-RC-002")
    .bind("Thermal Receipt Slip")
    .bind("Thermal print format for Receipt Vouchers")
    .bind("receipt")
    .bind("thermal_80mm")
    .bind("compact")
    .bind(&rc_h)
    .bind(&rc_b)
    .bind(&rc_f)
    .bind(THERMAL_80MM_CSS)
    .bind(1)
    .execute(pool)
    .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-RC-002' AND design_mode != 'designer'")
        .bind(&rc_h)
        .bind(&rc_b)
        .bind(&rc_f)
        .bind(THERMAL_80MM_CSS)
        .execute(pool)
        .await?;

    // ==================== PAYMENT TEMPLATES ====================

    // Payment Thermal
    let (pv_h, pv_b, pv_f) = split_template(THERMAL_PAYMENT_HTML);
    sqlx::query(
        "INSERT OR IGNORE INTO invoice_templates (
            id, template_number, name, description, voucher_type, template_format, design_mode,
            header_html, body_html, footer_html, styles_css, is_default
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind("TPL-PV-002")
    .bind("Thermal Payment Slip")
    .bind("Thermal print format for Payment Vouchers")
    .bind("payment")
    .bind("thermal_80mm")
    .bind("compact")
    .bind(&pv_h)
    .bind(&pv_b)
    .bind(&pv_f)
    .bind(THERMAL_80MM_CSS)
    .bind(1)
    .execute(pool)
    .await?;

    sqlx::query("UPDATE invoice_templates SET header_html = ?, body_html = ?, footer_html = ?, styles_css = ?, layout_config = NULL WHERE template_number = 'TPL-PV-002' AND design_mode != 'designer'")
        .bind(&pv_h)
        .bind(&pv_b)
        .bind(&pv_f)
        .bind(THERMAL_80MM_CSS)
        .execute(pool)
        .await?;

    Ok(())
}