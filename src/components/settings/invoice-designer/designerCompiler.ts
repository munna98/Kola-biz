import { TemplateDesign, DesignerElement } from './types';

/**
 * Compiles a TemplateDesign JSON into Handlebars-compatible HTML + CSS
 * that the existing Rust render_invoice engine can process.
 *
 * Supports TWO layout modes:
 * - A4 / large format: absolute positioning (precise layout)
 * - Thermal / receipt:  flow layout (top-to-bottom, like the original thermal_80mm)
 */
export function compileDesign(design: TemplateDesign): {
    headerHtml: string;
    bodyHtml: string;
    footerHtml: string;
    stylesCss: string;
} {
    const isThermal = design.pageSize.width < 120; // thermal = 80mm or 58mm

    const { elements } = design;
    const sortedElements = [...elements]
        .filter(el => el.visible !== false)
        .sort((a, b) => a.y - b.y || a.x - b.x); // top-to-bottom, left-to-right

    // Split into header, body (tables/totals), footer
    const headerElements: DesignerElement[] = [];
    const bodyElements: DesignerElement[] = [];
    const footerElements: DesignerElement[] = [];

    // Heuristic: elements before the first table = header, tables + totals = body, after totals = footer
    let seenTable = false;
    let seenTotals = false;

    for (const el of sortedElements) {
        if (el.type === 'table') {
            seenTable = true;
            bodyElements.push(el);
        } else if (el.type === 'totals') {
            seenTotals = true;
            bodyElements.push(el);
        } else if (!seenTable) {
            headerElements.push(el);
        } else if (seenTotals) {
            footerElements.push(el);
        } else {
            bodyElements.push(el);
        }
    }

    let headerHtml: string;
    let bodyHtml: string;
    let footerHtml: string;
    let stylesCss: string;

    if (isThermal) {
        headerHtml = renderThermalElements(headerElements);
        bodyHtml = renderThermalElements(bodyElements);
        footerHtml = renderThermalElements(footerElements);
        stylesCss = generateThermalCSS(design);

        // Backward compatibility fallback for existing thermal templates without balance section
        const hasOldBalance = design.elements.some(el => 
            (el.type === 'totals' && el.totalsConfig?.rows.some(r => r.field === 'old_balance')) ||
            (el.type === 'field' && el.fieldBinding === 'old_balance') ||
            (el.type === 'table' && el.tableConfig?.columns.some(c => c.key === 'old_balance'))
        );
        if (!hasOldBalance) {
            bodyHtml += `\n{{#unless is_cash}}\n<!-- Account Summary -->\n<div style="border-top:1px dashed #000;margin:10px 0;padding:5px 0;font-size:10pt;color:#000;">\n    <div style="display:flex;justify-content:space-between;"><span>Old Bal:</span><span>{{format_currency old_balance}}</span></div>\n    <div style="display:flex;justify-content:space-between;"><span>Bill Amt:</span><span>{{format_currency grand_total}}</span></div>\n    <div style="display:flex;justify-content:space-between;"><span>Paid Amt:</span><span>{{format_currency paid_amount}}</span></div>\n    <div style="display:flex;justify-content:space-between;font-weight:bold;border-top:1px dotted #000;padding-top:2px;margin-top:2px;font-size:11pt;"><span>Bal Due:</span><span>{{format_currency balance_due}}</span></div>\n</div>\n{{/unless}}`;
        }
    } else {
        const letterheadWrapper = `{{#if use_letterhead}}\n<div class="letterhead-bg-wrapper" style="position:absolute;top:0;left:0;width:${design.pageSize.width}mm;height:${design.pageSize.height}mm;z-index:0;pointer-events:none;overflow:hidden;">\n    <svg viewBox="0 0 ${design.pageSize.width} ${design.pageSize.height}" width="${design.pageSize.width}mm" height="${design.pageSize.height}mm" style="width:100%;height:100%;display:block;">\n        <image href="{{letterhead_data}}" x="0" y="0" width="${design.pageSize.width}" height="${design.pageSize.height}" preserveAspectRatio="none" />\n    </svg>\n</div>\n{{/if}}\n`;
        headerHtml = letterheadWrapper + renderAbsoluteElements(headerElements);
        bodyHtml = renderAbsoluteElements(bodyElements);
        footerHtml = renderAbsoluteElements(footerElements);
        stylesCss = generateA4CSS(design);
    }

    return { headerHtml, bodyHtml, footerHtml, stylesCss };
}

// ============================
// THERMAL (flow layout) mode
// ============================

function renderThermalElements(elements: DesignerElement[]): string {
    // Group elements by their Y position — elements at the same Y go in a flex row
    const rows: DesignerElement[][] = [];
    let currentRow: DesignerElement[] = [];
    let currentY: number | null = null;

    for (const el of elements) {
        if (currentY !== null && Math.abs(el.y - currentY) < 0.5) {
            // Same row
            currentRow.push(el);
        } else {
            if (currentRow.length > 0) rows.push(currentRow);
            currentRow = [el];
            currentY = el.y;
        }
    }
    if (currentRow.length > 0) rows.push(currentRow);

    return rows.map(row => {
        if (row.length === 1) {
            return renderThermalElement(row[0]);
        }
        // Multiple elements on same Y — wrap in a flex row
        const inner = row.map(el => renderThermalElement(el)).join('\n');
        return `<div style="display:flex;justify-content:space-between;align-items:flex-start;">\n${inner}\n</div>`;
    }).join('\n');
}

function renderThermalElement(el: DesignerElement): string {
    const style = buildThermalInlineStyle(el);

    switch (el.type) {
        case 'text':
            return `<div style="${style}">${escapeHtml(el.content || '')}</div>`;

        case 'field': {
            const binding = el.fieldBinding || '';
            const prefix = el.content ? escapeHtml(el.content) : '';
            // Use format helpers for specific field types
            if (binding.includes('date')) {
                return `<div style="${style}">${prefix}{{format_date ${binding}}}</div>`;
            }
            return `<div style="${style}">${prefix}{{${binding}}}</div>`;
        }

        case 'image':
            if (el.imageType === 'logo') {
                return `{{#if company.has_logo}}<div style="${style}"><img src="{{company.logo}}" alt="Logo" style="max-width:100%;max-height:100%;object-fit:contain;" /></div>{{/if}}`;
            }
            return `<div style="${style}"></div>`;

        case 'divider':
            return `<div style="${style}"><hr style="width:100%;border:none;border-top:${el.dividerThickness || 1}px ${el.dividerStyle || 'dashed'} ${el.dividerColor || '#000'};margin:0;" /></div>`;

        case 'table':
            return `<div style="${style}">${renderThermalTable(el)}</div>`;

        case 'totals':
            return renderThermalTotals(el);

        default:
            return '';
    }
}

function renderThermalTable(el: DesignerElement): string {
    const config = el.tableConfig;
    if (!config) return '';

    const fontSize = config.bodyFontSize || 9;
    const headerFontSize = config.headerFontSize || fontSize;
    const bodyBold = config.bodyFontBold !== false;  // default true for thermal
    const fontFamilyStyle = config.fontFamily ? `font-family:${config.fontFamily};` : '';
    const borderBottomStyle = config.borderStyle && config.borderStyle !== 'none' ? 'border-bottom:1px dotted #ccc;' : '';
    // Row padding — configurable, defaults: 4px vertical, 2px horizontal
    const pv = config.rowPaddingV ?? 4;
    const ph = config.rowPaddingH ?? 2;

    let html = `<table style="width:100%;border-collapse:collapse;font-size:${fontSize}pt;color:#000;${fontFamilyStyle}">`;

    if (config.threeRowLayout) {
        // No header rendered as per user request ("no Code / Item header in that settings")
        html += '<tbody>{{#each items}}';
        
        const visibleCols = config.columns.filter(c => !c.hidden);
        
        // Row 1 Left: [Count] [Code] [Name]
        const row1LeftParts: string[] = [];
        if (visibleCols.some(c => c.key === 'serial_no')) row1LeftParts.push('{{increment @index}}.');
        if (visibleCols.some(c => c.key === 'count')) row1LeftParts.push('{{count}}');
        if (visibleCols.some(c => c.key === 'product_code')) row1LeftParts.push('{{product_code}}');
        if (visibleCols.some(c => c.key === 'product_name')) row1LeftParts.push('{{product_name}}');
        let row1LeftText = row1LeftParts.join(' ');
        if (visibleCols.some(c => c.key === 'description')) {
            row1LeftText += `{{#if description}}<br/><span style="font-size:${fontSize - 1}pt;font-weight:normal;">{{description}}</span>{{/if}}`;
        }

        // Row 1 Right: Qty: [initial_quantity] [unit]
        let row1RightText = '';
        if (visibleCols.some(c => c.key === 'initial_quantity')) {
            row1RightText = 'Qty: {{format_number initial_quantity 2}} {{unit}}';
        }

        html += `<tr>`;
        html += `<td style="padding:${pv}px ${ph}px 0 ${ph}px;text-align:left;font-size:${fontSize}pt;color:#000;font-weight:${bodyBold ? 'bold' : 'normal'};">${row1LeftText}</td>`;
        html += `<td style="padding:${pv}px ${ph}px 0 ${ph}px;text-align:right;font-size:${fontSize}pt;color:#000;font-weight:${bodyBold ? 'bold' : 'normal'};white-space:nowrap;width:35%;">${row1RightText}</td>`;
        html += `</tr>`;

        // Row 2 Left: Less: [less_quantity] [unit]
        let row2LeftText = '';
        if (visibleCols.some(c => c.key === 'less_quantity')) {
            row2LeftText = 'Less: {{format_number less_quantity 3}} {{unit}}';
        }

        // Row 2 Right: [final_quantity] X [rate]
        const calcParts: string[] = [];
        if (visibleCols.some(c => c.key === 'final_quantity')) {
            calcParts.push('{{format_number final_quantity 2}}');
        }
        if (visibleCols.some(c => c.key === 'rate')) {
            calcParts.push('{{format_currency rate}}');
        }
        const row2RightText = calcParts.join(' X ');

        if (row2LeftText || row2RightText) {
            html += `<tr>`;
            html += `<td style="padding:0 ${ph}px ${pv}px ${ph * 3}px;text-align:left;font-size:${fontSize}pt;color:#666;font-weight:${bodyBold ? 'bold' : 'normal'};">${row2LeftText}</td>`;
            html += `<td style="padding:0 ${ph}px ${pv}px ${ph}px;text-align:right;font-size:${fontSize}pt;color:#666;font-weight:${bodyBold ? 'bold' : 'normal'};white-space:nowrap;width:45%;">${row2RightText}</td>`;
            html += `</tr>`;
        }

        // Row 3: Amount (on the right)
        const amtCol = visibleCols.find(c => c.key === 'total' || c.key === 'amount') || visibleCols[visibleCols.length - 1];
        let amtContent = '';
        if (amtCol) {
            amtContent = `{{format_number ${amtCol.key} 2}}`;
        }

        html += `<tr>`;
        html += `<td style="padding:0 ${ph}px ${pv}px ${ph * 3}px;text-align:left;font-size:${fontSize}pt;color:#000;font-weight:${bodyBold ? 'bold' : 'normal'};${borderBottomStyle}"></td>`;
        html += `<td style="padding:0 ${ph}px ${pv}px ${ph}px;text-align:right;font-size:${fontSize}pt;color:#000;font-weight:${bodyBold ? 'bold' : 'normal'};width:30%;${borderBottomStyle}">${amtContent}</td>`;
        html += `</tr>`;

        html += '{{/each}}</tbody></table>';
        return html;
    }

    if (config.twoRowLayout) {
        const visibleCols = config.columns.filter(c => !c.hidden);
        const row1Cols = visibleCols.filter(c => c.key === 'product_code' || c.key === 'product_name' || c.key === 'description' || c.key === 'serial_no');
        const row2Cols = visibleCols.filter(c => c.key !== 'product_code' && c.key !== 'product_name' && c.key !== 'description' && c.key !== 'serial_no');
        // Add 1 for the empty spacer column
        const totalCols = (row2Cols.length || 1) + 1;

        // Header for both rows
        if (config.showHeader) {
            html += '<thead>';
            const bgStyle = config.headerBg && config.headerBg !== '#f0f0f0' ? `background:${config.headerBg};` : '';
            const row1Label = row1Cols.map(c => c.label).join(' / ') || 'Item';
            html += `<tr><th colspan="${totalCols}" style="text-align:left;padding:${pv}px ${ph}px 0 ${ph}px;font-size:${headerFontSize}pt;color:#000;${bgStyle}">${escapeHtml(row1Label)}</th></tr>`;
            
            html += '<tr>';
            // Empty spacer header cell
            html += `<th style="padding:0 ${ph}px ${pv}px ${ph}px;border-bottom:1px solid #000;${bgStyle}"></th>`;
            for (const col of row2Cols) {
                html += `<th style="text-align:${col.align};padding:0 ${ph}px ${pv}px ${ph}px;font-size:${headerFontSize}pt;border-bottom:1px solid #000;font-weight:bold;color:#000;width:${col.width}%;${bgStyle}">${escapeHtml(col.label)}</th>`;
            }
            html += '</tr></thead>';
        }

        html += '<tbody>{{#each items}}';
        
        // Row 1
        html += `<tr><td colspan="${totalCols}" style="padding:${pv}px ${ph}px 0 ${ph}px;text-align:left;font-size:${fontSize}pt;color:#000;font-weight:${bodyBold ? 'bold' : 'normal'};">`;
        if (row1Cols.find(c => c.key === 'serial_no')) html += '{{increment @index}}. ';
        if (row1Cols.find(c => c.key === 'product_code')) html += '{{product_code}} ';
        if (row1Cols.find(c => c.key === 'product_name')) html += '{{product_name}} ';
        if (row1Cols.find(c => c.key === 'description')) html += `{{#if description}}<br/><span style="font-size:${fontSize - 1}pt;font-weight:normal;">{{description}}</span>{{/if}}`;
        html += `</td></tr>`;

        // Row 2
        html += `<tr>`;
        // Empty spacer data cell
        html += `<td style="padding:0 ${ph}px ${pv}px ${ph}px;${borderBottomStyle}"></td>`;
        for (const col of row2Cols) {
            let cellContent: string;
            if (col.key === 'less_quantity') {
                cellContent = `{{format_number less_quantity 3}}`;
            } else if (col.format === 'currency' || col.format === 'number') {
                cellContent = `{{format_number ${col.key} 2}}`;
            } else if (col.format === 'date') {
                cellContent = `{{format_date ${col.key}}}`;
            } else {
                cellContent = `{{${col.key}}}`;
            }
            html += `<td style="padding:0 ${ph}px ${pv}px ${ph}px;text-align:${col.align};font-size:${fontSize}pt;color:#000;${borderBottomStyle}font-weight:${bodyBold ? 'bold' : 'normal'};width:${col.width}%;">${cellContent}</td>`;
        }
        html += `</tr>`;
        
        html += '{{/each}}</tbody></table>';
        return html;
    }

    // Default single-row layout
    const visibleColumns = config.columns.filter(c => !c.hidden);
    if (config.showHeader) {
        html += '<thead><tr>';
        for (const col of visibleColumns) {
            const bgStyle = config.headerBg && config.headerBg !== '#f0f0f0'
                ? `background:${config.headerBg};` : '';
            const align = col.key === 'serial_no' ? 'left' : col.align;
            html += `<th style="text-align:${align};padding:${pv}px ${ph}px;font-size:${headerFontSize}pt;border-bottom:1px solid #000;font-weight:bold;color:#000;width:${col.width}%;${bgStyle}">${escapeHtml(col.label)}</th>`;
        }
        html += '</tr></thead>';
    }

    html += '<tbody>{{#each items}}<tr>';
    for (const col of visibleColumns) {
        let cellContent: string;
        if (col.key === 'serial_no') {
            cellContent = '{{increment @index}}';
        } else if (col.key === 'less_quantity') {
            cellContent = `{{format_number less_quantity 3}}`;
        } else if (col.format === 'currency') {
            cellContent = `{{format_number ${col.key} 2}}`;
        } else if (col.format === 'number') {
            cellContent = `{{format_number ${col.key} 2}}`;
        } else if (col.format === 'date') {
            cellContent = `{{format_date ${col.key}}}`;
        } else {
            cellContent = `{{${col.key}}}`;
        }
        const align = col.key === 'serial_no' ? 'left' : col.align;
        html += `<td style="padding:${pv}px ${ph}px;text-align:${align};font-size:${fontSize}pt;color:#000;font-weight:${bodyBold ? 'bold' : 'normal'};width:${col.width}%;${borderBottomStyle}">${cellContent}</td>`;
    }
    html += '</tr>{{/each}}</tbody>';
    html += '</table>';

    return html;
}

function isAccountSummaryRow(row: { field: string; label?: string }, totalRows: number): boolean {
    if (
        row.field === 'old_balance' ||
        row.field === 'total_balance' ||
        row.field === 'paid_amount' ||
        row.field === 'balance_due'
    ) {
        return true;
    }
    if (row.field === 'grand_total' && totalRows === 1 && row.label && /\bbill\b/i.test(row.label)) {
        return true;
    }
    return false;
}

function renderThermalTotals(el: DesignerElement): string {
    const config = el.totalsConfig;
    if (!config) return '';

    const allAccountSummary =
        config.rows.length > 0 &&
        config.rows.every(row => isAccountSummaryRow(row, config.rows.length));

    const fontSize = el.styles.fontSize || 10;
    // Inherit font properties from el.styles so property panel changes are reflected in print
    const fontFamily = el.styles.fontFamily ? `font-family:${el.styles.fontFamily};` : '';
    const fontWeight = el.styles.fontWeight === 'bold' ? 'font-weight:bold;' : '';

    // Use buildThermalInlineStyle so ALL element-level style changes (font, size, color, border…)
    // actually make it into the generated HTML
    const wrapperStyle = buildThermalInlineStyle(el);
    let html = `<div style="${wrapperStyle}">`;

    for (const row of config.rows) {
        const isBold = row.bold;
        // isGrandTotal styling only applies in the main Totals block (multi-row, showBorder enabled),
        // not for individual Account Summary rows where grand_total means "Bill Amt"
        const isGrandTotal = row.field === 'grand_total' && config.rows.length > 1;
        const isBoldRow = isBold && !isGrandTotal;
        const extraStyle = isGrandTotal
            ? `font-weight:bold;font-size:${fontSize + 2}pt;border-top:1px solid #000;padding-top:5px;margin-top:5px;`
            : isBoldRow ? `font-weight:bold;font-size:${fontSize + 1}pt;border-top:1px dotted #000;padding-top:3px;margin-top:2px;` : '';

        let valueHtml: string;
        if (row.format === 'currency') {
            // Bill-level discount: field may be bill_discount, invoice_discount_amount (legacy), or discount_amount
            if (row.field === 'bill_discount' || row.field === 'invoice_discount_amount' || row.field === 'discount_amount') {
                valueHtml = `{{#if has_discount}}{{format_currency bill_discount}}{{/if}}`;
                html += `{{#if has_discount}}<div style="display:flex;justify-content:space-between;padding:1px 0;color:#000;${fontFamily}${fontWeight}${extraStyle}"><span>${escapeHtml(row.label)}:</span><span>${valueHtml}</span></div>{{/if}}`;
                continue;
            } else if (row.field === 'total_discount' || row.field === 'total_item_discount') {
                // Combined discount field — guard on has_any_discount
                const discField = row.field === 'total_discount' ? 'total_discount' : 'total_item_discount';
                valueHtml = `{{#if has_any_discount}}{{format_currency ${discField}}}{{/if}}`;
                html += `{{#if has_any_discount}}<div style="display:flex;justify-content:space-between;padding:1px 0;color:#000;${fontFamily}${fontWeight}${extraStyle}"><span>${escapeHtml(row.label)}:</span><span>${valueHtml}</span></div>{{/if}}`;
                continue;
            } else if (row.field === 'tax_total') {
                valueHtml = `{{#if tax_total}}{{format_currency tax_total}}{{/if}}`;
                html += `{{#if tax_total}}<div style="display:flex;justify-content:space-between;padding:1px 0;color:#000;${fontFamily}${fontWeight}${extraStyle}"><span>${escapeHtml(row.label)}:</span><span>${valueHtml}</span></div>{{/if}}`;
                continue;
            } else if (row.field === 'freight_charge') {
                valueHtml = `{{#if freight_charge}}{{format_currency freight_charge}}{{/if}}`;
                html += `{{#if freight_charge}}<div style="display:flex;justify-content:space-between;padding:1px 0;color:#000;${fontFamily}${fontWeight}${extraStyle}"><span>${escapeHtml(row.label)}:</span><span>${valueHtml}</span></div>{{/if}}`;
                continue;
            } else if (row.field === 'round_off') {
                valueHtml = `{{#if has_round_off}}{{format_currency round_off}}{{/if}}`;
                html += `{{#if has_round_off}}<div style="display:flex;justify-content:space-between;padding:1px 0;color:#000;${fontFamily}${fontWeight}${extraStyle}"><span>${escapeHtml(row.label)}:</span><span>${valueHtml}</span></div>{{/if}}`;
                continue;
            } else if (row.field === 'old_balance' || row.field === 'balance_due' || row.field === 'total_balance') {
                valueHtml = `{{format_currency ${row.field}}}`;
            } else {
                valueHtml = `{{format_currency ${row.field}}}`;
            }
        } else {
            valueHtml = `{{${row.field}}}`;
        }

        const rowHtml = `<div style="display:flex;justify-content:space-between;padding:1px 0;color:#000;${fontFamily}${fontWeight}${extraStyle}"><span>${escapeHtml(row.label)}:</span><span>${valueHtml}</span></div>`;
        if (!allAccountSummary && isAccountSummaryRow(row, config.rows.length)) {
            html += `{{#unless is_cash}}${rowHtml}{{/unless}}`;
        } else {
            html += rowHtml;
        }
    }

    html += '</div>';
    return allAccountSummary ? `{{#unless is_cash}}${html}{{/unless}}` : html;
}

function buildThermalInlineStyle(el: DesignerElement): string {
    const parts: string[] = [];
    const s = el.styles;

    // No absolute positioning for thermal — only typography and spacing
    if (s.fontFamily) parts.push(`font-family:${s.fontFamily}`);
    if (s.fontSize) parts.push(`font-size:${s.fontSize}pt`);
    if (s.fontWeight && s.fontWeight !== 'normal') parts.push(`font-weight:${s.fontWeight}`);
    if (s.fontStyle && s.fontStyle !== 'normal') parts.push(`font-style:${s.fontStyle}`);
    if (s.textDecoration && s.textDecoration !== 'none') parts.push(`text-decoration:${s.textDecoration}`);
    if (s.color) parts.push(`color:${s.color}`);
    if (s.backgroundColor && s.backgroundColor !== 'transparent') parts.push(`background-color:${s.backgroundColor}`);
    if (s.textAlign) parts.push(`text-align:${s.textAlign}`);
    if (s.lineHeight) parts.push(`line-height:${s.lineHeight}`);
    if (s.textTransform && s.textTransform !== 'none') parts.push(`text-transform:${s.textTransform}`);
    if (s.border) parts.push(`border:${s.border}`);
    if (s.borderRadius) parts.push(`border-radius:${s.borderRadius}px`);
    if (s.paddingTop !== undefined) parts.push(`padding-top:${s.paddingTop}mm`);
    else if (s.padding !== undefined) parts.push(`padding-top:${s.padding}mm`);

    if (s.paddingRight !== undefined) parts.push(`padding-right:${s.paddingRight}mm`);
    else if (s.padding !== undefined) parts.push(`padding-right:${s.padding}mm`);

    if (s.paddingBottom !== undefined) parts.push(`padding-bottom:${s.paddingBottom}mm`);
    else if (s.padding !== undefined) parts.push(`padding-bottom:${s.padding}mm`);

    if (s.paddingLeft !== undefined) parts.push(`padding-left:${s.paddingLeft}mm`);
    else if (s.padding !== undefined) parts.push(`padding-left:${s.padding}mm`);

    // Margin for spacing between elements
    parts.push('margin:2px 0');

    return parts.join(';');
}

function generateThermalCSS(design: TemplateDesign): string {
    const { pageSize, globalStyles } = design;
    const bodyWidth = pageSize.width - pageSize.margins.left - pageSize.margins.right;

    return `
@page {
    margin: 0;
    size: ${pageSize.width}mm auto;
}
* {
    color: #000000 !important;
    border-color: #000000 !important;
}
body, p, span, div, td, th, h1, h2, h3, h4, h5, h6 {
    font-weight: bold;
}
body {
    font-family: ${globalStyles.fontFamily || "'Courier New', 'Courier', monospace"};
    font-size: ${globalStyles.fontSize || 11}pt;
    width: ${bodyWidth}mm;
    margin: 0;
    padding: ${pageSize.margins.top}mm ${pageSize.margins.right}mm ${pageSize.margins.bottom}mm ${pageSize.margins.left}mm;
    line-height: 1.3;
    color: #000000;
}
.totals {
    font-size: 9pt;
    color: #000000;
}
@media print {
    body {
        width: ${bodyWidth}mm;
        color: #000000;
    }
}
`.trim();
}

// ============================
// A4 (absolute positioning) mode
// ============================

function renderAbsoluteElements(elements: DesignerElement[]): string {
    return elements.map(el => renderAbsoluteElement(el)).join('\n');
}

function renderAbsoluteElement(el: DesignerElement): string {
    const style = buildAbsoluteInlineStyle(el);

    switch (el.type) {
        case 'text':
            return `<div class="de de-text" style="${style}">${escapeHtml(el.content || '')}</div>`;

        case 'field': {
            const prefix = el.content ? escapeHtml(el.content) : '';
            return `<div class="de de-field" style="${style}">${prefix}{{${el.fieldBinding || ''}}}</div>`;
        }

        case 'image':
            if (el.imageType === 'logo') {
                return `{{#if company.has_logo}}<div class="de de-image" style="${style}"><img src="{{company.logo}}" alt="{{company.name}}" style="max-width:100%;max-height:100%;object-fit:contain;" /></div>{{/if}}`;
            }
            return `<div class="de de-image" style="${style}"></div>`;

        case 'table':
            return renderA4TableElement(el);

        case 'divider':
            return `<div class="de de-divider" style="${style}"><hr style="width:100%;border:none;border-top:${el.dividerThickness || 1}px ${el.dividerStyle || 'solid'} ${el.dividerColor || '#ccc'};margin:0;" /></div>`;

        case 'totals':
            return renderA4TotalsElement(el);

        case 'shape':
            return `<div class="de de-shape" style="${style}"></div>`;

        default:
            return '';
    }
}

function renderA4TableElement(el: DesignerElement): string {
    const style = buildAbsoluteInlineStyle(el);
    const config = el.tableConfig;
    if (!config) return '';

    const borderStyle = config.borderStyle === 'full'
        ? 'border:1px solid #ddd;'
        : config.borderStyle === 'horizontal'
            ? 'border-bottom:1px solid #eee;'
            : '';

    const fontFamilyStyle = config.fontFamily ? `font-family:${config.fontFamily};` : '';

    let html = `<div class="de de-table" style="${style}">`;
    html += `<table style="width:100%;table-layout:fixed;border-collapse:collapse;font-size:${config.bodyFontSize || 9}pt;${fontFamilyStyle}">`;

    const visibleCols = config.columns.filter(c => !c.hidden);
    // A4 padding: use rowPaddingV/H if set, otherwise sensible A4 defaults (4px / 6px)
    const a4pv = config.rowPaddingV ?? 4;
    const a4ph = config.rowPaddingH ?? 6;
    if (config.showHeader) {
        html += '<thead><tr>';
        for (const col of visibleCols) {
            html += `<th style="background:${config.headerBg || '#f0f0f0'};color:${config.headerColor || '#000'};padding:${a4pv}px ${a4ph}px;${borderStyle}text-align:${col.align};width:${col.width}%;font-size:${config.headerFontSize || 9}pt;">${escapeHtml(col.label)}</th>`;
        }
        html += '</tr></thead>';
    }

    html += '<tbody>{{#each items}}<tr>';
    for (const col of visibleCols) {
        let cellContent: string;
        if (col.key === 'serial_no') {
            cellContent = '{{increment @index}}';
        } else if (col.format === 'currency') {
            cellContent = `{{format_currency ${col.key}}}`;
        } else if (col.format === 'number') {
            cellContent = `{{format_number ${col.key} 2}}`;
        } else if (col.format === 'date') {
            cellContent = `{{format_date ${col.key}}}`;
        } else {
            cellContent = `{{${col.key}}}`;
        }
        const a4BodyBold = config.bodyFontBold ? 'font-weight:bold;' : '';
        html += `<td style="width:${col.width}%;padding:${a4pv}px ${a4ph}px;${borderStyle}text-align:${col.align};${a4BodyBold}">${cellContent}</td>`;
    }
    html += '</tr>{{/each}}</tbody>';
    html += '</table></div>';

    return html;
}

function renderA4TotalsElement(el: DesignerElement): string {
    const style = buildAbsoluteInlineStyle(el);
    const config = el.totalsConfig;
    if (!config) return '';

    let html = `<div class="de de-totals" style="${style}"><table style="width:100%;table-layout:fixed;border-collapse:collapse;">`;
    html += '<tbody>';
    for (const row of config.rows) {
        const borderTop = row.bold && config.showBorder ? 'border-top:1px solid #333;' : '';
        const fontWeight = row.bold ? 'font-weight:bold;' : '';

        // Resolve bill-level discount aliases → bill_discount / has_discount
        const isBillDiscount = row.field === 'bill_discount'
            || row.field === 'invoice_discount_amount'
            || row.field === 'discount_amount';
        const isCombinedDiscount = row.field === 'total_discount' || row.field === 'total_item_discount';
        const resolvedField = isBillDiscount ? 'bill_discount'
            : isCombinedDiscount ? row.field
            : row.field;
        const guardField = isBillDiscount ? 'has_discount'
            : isCombinedDiscount ? 'has_any_discount'
            : (row.field === 'tax_total' ? 'tax_total' : (row.field === 'freight_charge' ? 'freight_charge' : (row.field === 'round_off' ? 'has_round_off' : null)));

        let valueHtml: string;
        if (row.format === 'currency') {
            valueHtml = `{{format_currency ${resolvedField}}}`;
        } else {
            valueHtml = `{{${resolvedField}}}`;
        }

        const labelHtml = row.label ? `<td style="text-align:${config.labelAlign || 'right'};padding:0 4px;${borderTop}${fontWeight}">${escapeHtml(row.label)}:</td>` : '';
        const valueWidth = row.label ? 'width:40%;' : 'width:100%;';
        const rowHtml = `<tr>${labelHtml}<td style="text-align:right;padding:0 4px;${valueWidth}${borderTop}${fontWeight}">${valueHtml}</td></tr>`;

        if (guardField) {
            html += `{{#if ${guardField}}}${rowHtml}{{/if}}`;
            continue;
        }

        html += rowHtml;
    }
    html += '</tbody></table></div>';

    return html;
}

function buildAbsoluteInlineStyle(el: DesignerElement): string {
    const parts: string[] = [
        `position:absolute`,
        `left:${el.x}mm`,
        `top:${el.y}mm`,
        `width:${el.width}mm`,
        `height:${el.height}mm`,
        `box-sizing:border-box`,
        `overflow:hidden`,
    ];

    const s = el.styles;
    if (s.fontFamily) parts.push(`font-family:${s.fontFamily}`);
    if (s.fontSize) parts.push(`font-size:${s.fontSize}pt`);
    if (s.fontWeight && s.fontWeight !== 'normal') parts.push(`font-weight:${s.fontWeight}`);
    if (s.fontStyle && s.fontStyle !== 'normal') parts.push(`font-style:${s.fontStyle}`);
    if (s.textDecoration && s.textDecoration !== 'none') parts.push(`text-decoration:${s.textDecoration}`);
    if (s.color) parts.push(`color:${s.color}`);
    if (s.backgroundColor && s.backgroundColor !== 'transparent') parts.push(`background-color:${s.backgroundColor}`);
    if (s.textAlign) parts.push(`text-align:${s.textAlign}`);
    if (s.lineHeight) parts.push(`line-height:${s.lineHeight}`);
    if (s.letterSpacing) parts.push(`letter-spacing:${s.letterSpacing}px`);
    if (s.textTransform && s.textTransform !== 'none') parts.push(`text-transform:${s.textTransform}`);
    if (s.border) parts.push(`border:${s.border}`);
    if (s.borderRadius) parts.push(`border-radius:${s.borderRadius}px`);
    if (s.paddingTop !== undefined) parts.push(`padding-top:${s.paddingTop}mm`);
    else if (s.padding !== undefined) parts.push(`padding-top:${s.padding}mm`);

    if (s.paddingRight !== undefined) parts.push(`padding-right:${s.paddingRight}mm`);
    else if (s.padding !== undefined) parts.push(`padding-right:${s.padding}mm`);

    if (s.paddingBottom !== undefined) parts.push(`padding-bottom:${s.paddingBottom}mm`);
    else if (s.padding !== undefined) parts.push(`padding-bottom:${s.padding}mm`);

    if (s.paddingLeft !== undefined) parts.push(`padding-left:${s.paddingLeft}mm`);
    else if (s.padding !== undefined) parts.push(`padding-left:${s.padding}mm`);
    if (el.zIndex) parts.push(`z-index:${el.zIndex}`);

    return parts.join(';');
}

function generateA4CSS(design: TemplateDesign): string {
    const { pageSize, globalStyles } = design;
    return `
    .invoice-page {
      position: relative;
      width: ${pageSize.width}mm;
      min-height: ${pageSize.height}mm;
      margin: 0 auto;
      padding: ${pageSize.margins.top}mm ${pageSize.margins.right}mm ${pageSize.margins.bottom}mm ${pageSize.margins.left}mm;
      font-family: ${globalStyles.fontFamily};
      font-size: ${globalStyles.fontSize}pt;
      color: ${globalStyles.color};
      background: ${globalStyles.backgroundColor};
      box-sizing: border-box;
    }
    .de { position: absolute; box-sizing: border-box; }
    .de-text { white-space: pre-wrap; }
    .de-image { display: flex; align-items: center; justify-content: center; }
    .de-image img { max-width: 100%; max-height: 100%; object-fit: contain; }
    .de-divider { display: flex; align-items: center; }
    .letterhead-bg-wrapper { position: absolute; top: 0; left: 0; width: ${pageSize.width}mm; height: ${pageSize.height}mm; z-index: 0; pointer-events: none; }
    @media print {
      @page {
        size: ${pageSize.width}mm ${pageSize.height}mm;
        margin: 0;
      }
      body { margin: 0; }
      .invoice-page { margin: 0; }
    }
  `.trim();
}

// ============================
// Shared utilities
// ============================

function escapeHtml(text: string): string {
    return text
        .replace(/&/g, '&amp;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;')
        .replace(/"/g, '&quot;');
}

/**
 * Export a TemplateDesign as a JSON string for file download.
 */
export function exportDesign(design: TemplateDesign): string {
    return JSON.stringify(design, null, 2);
}

/**
 * Import a TemplateDesign from a JSON string.
 */
export function importDesign(jsonString: string): TemplateDesign {
    const parsed = JSON.parse(jsonString);
    if (!parsed.version || !parsed.elements || !parsed.pageSize) {
        throw new Error('Invalid template design format');
    }
    return parsed as TemplateDesign;
}
