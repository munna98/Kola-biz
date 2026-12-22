import React, { useMemo, useRef, useImperativeHandle } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Combobox } from '@/components/ui/combobox';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { HoverCard, HoverCardContent, HoverCardTrigger } from '@/components/ui/hover-card';
import { IconTrash, IconPlus } from '@tabler/icons-react';
import { VoucherItemsTable } from '@/components/voucher/VoucherItemsTable';
import { useVoucherRowNavigation } from '@/hooks/useVoucherRowNavigation';
import { cn } from '@/lib/utils';
import { getDefaultProductUnitId, type ProductUnitDefaultKind } from '@/lib/product-units';
import type { GstTaxSlab, Product as TauriProduct } from '@/lib/tauri';
import { useMoney } from '@/hooks/useMoney';
import { buildProductComboboxOption, getProductComboboxHeaderColumns, getProductComboboxWidthClass, type ProductComboboxDisplaySettings, DEFAULT_COMBOBOX_DISPLAY_SETTINGS, type ProductComboboxColumnWidths, DEFAULT_COMBOBOX_COLUMN_WIDTHS } from '@/lib/combobox-helpers';
import ProductTraceDialog from '@/components/dialogs/ProductTraceDialog';

/** Hover card content that lazily fetches stock qty for a product */
const ProductHoverInfo = ({ productId, fullProducts }: { productId: string; fullProducts: TauriProduct[] }) => {
    const [stockQty, setStockQty] = React.useState<number | null>(null);
    const [loading, setLoading] = React.useState(true);
    const product = fullProducts.find(p => String(p.id) === String(productId));
    const money = useMoney();

    React.useEffect(() => {
        let cancelled = false;
        setLoading(true);
        invoke<number>('get_product_stock_qty', { productId })
            .then(qty => { if (!cancelled) { setStockQty(qty); setLoading(false); } })
            .catch(() => { if (!cancelled) { setStockQty(0); setLoading(false); } });
        return () => { cancelled = true; };
    }, [productId]);

    if (!product) return <div className="text-xs text-muted-foreground">No product selected</div>;

    return (
        <div className="space-y-2">
            <p className="text-xs font-semibold truncate" title={product.name}>{product.name}</p>
            <div className="grid grid-cols-2 gap-x-4 gap-y-1 text-xs">
                <span className="text-muted-foreground">Stock</span>
                <span className="text-right font-mono font-medium">
                    {loading ? '…' : stockQty?.toFixed(3)}
                </span>
                <span className="text-muted-foreground">P. Rate</span>
                <span className="text-right font-mono font-medium">
                    {money(product.purchase_rate ?? 0)}
                </span>
                <span className="text-muted-foreground">MRP</span>
                <span className="text-right font-mono font-medium">
                    {money(product.mrp ?? 0)}
                </span>
            </div>
        </div>
    );
};

const QuantityInput = React.forwardRef<HTMLInputElement, React.ComponentProps<typeof Input>>(({ value, onChange, onKeyDown, onBlur, onFocus, ...props }, ref) => {
    const [isFocused, setIsFocused] = React.useState(false);
    const [localValue, setLocalValue] = React.useState(
        value ? Number(value).toFixed(3) : ''
    );

    React.useEffect(() => {
        if (!isFocused) {
            setLocalValue(value ? Number(value).toFixed(3) : '');
        }
    }, [value, isFocused]);

    const handleFocus = (e: React.FocusEvent<HTMLInputElement>) => {
        const el = e.currentTarget;
        onFocus?.(e);

        requestAnimationFrame(() => {
            if (document.activeElement === el) {
                setIsFocused(true);
                setLocalValue(value !== undefined && value !== null ? String(value) : '');
                requestAnimationFrame(() => {
                    if (document.activeElement === el) {
                        el.select();
                    }
                });
            }
        });
    };

    const handleBlur = (e: React.FocusEvent<HTMLInputElement>) => {
        setIsFocused(false);
        setLocalValue(e.target.value ? Number(e.target.value).toFixed(3) : '');
        onBlur?.(e);
    };

    const handleChange = (e: React.ChangeEvent<HTMLInputElement>) => {
        setLocalValue(e.target.value);
        onChange?.(e);
    };

    const handleKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
        onKeyDown?.(e);
        if (e.key === 'Enter' && !e.isDefaultPrevented()) {
             setLocalValue(e.currentTarget.value ? Number(e.currentTarget.value).toFixed(3) : '');
        }
    };

    return (
        <Input
            ref={ref}
            type="number"
            value={localValue}
            onFocus={handleFocus}
            onBlur={handleBlur}
            onChange={handleChange}
            onKeyDown={handleKeyDown}
            {...props}
        />
    );
});
QuantityInput.displayName = 'QuantityInput';

interface RateCellProps {
    rate: number;
    exTaxRate: number;
    taxInclusive: boolean;
    resolvedGstRate: number;
    isReadOnly: boolean;
    onChange: (val: string) => void;
}

const RateCell = React.forwardRef<HTMLInputElement, RateCellProps>(({ rate, exTaxRate, taxInclusive, resolvedGstRate, isReadOnly, onChange }, ref) => {
    const [isFocused, setIsFocused] = React.useState(false);
    const [localValue, setLocalValue] = React.useState('');

    const blurredValue = React.useMemo(() => {
        const valueToDisplay = taxInclusive && resolvedGstRate > 0 ? exTaxRate : rate;
        return Number.isFinite(valueToDisplay) && valueToDisplay !== 0
            ? valueToDisplay.toFixed(2)
            : valueToDisplay === 0
                ? '0.00'
                : '';
    }, [exTaxRate, rate, resolvedGstRate, taxInclusive]);

    React.useEffect(() => {
        if (!isFocused) {
            setLocalValue(blurredValue);
        }
    }, [blurredValue, isFocused]);

    // When focused: show real stored (inclusive) rate for editing
    // When blurred:  show ex-tax rate (reverse-calculated) for clarity
    const handleFocus = (e: React.FocusEvent<HTMLInputElement>) => {
        const el = e.currentTarget;

        // If a product selection is in progress, this focus is transient
        // (browser auto-focused the rate input when the combobox popover closed).
        // Blur immediately — this runs synchronously BEFORE the browser paints,
        // so the user never sees the rate input as focused.
        if (document.body.hasAttribute('data-voucher-selecting')) {
            el.blur();
            return;
        }

        // Defer visual changes so they only apply if the rate input is STILL
        // focused after the current event cycle (additional safety net).
        requestAnimationFrame(() => {
            if (document.activeElement === el) {
                setIsFocused(true);
                setLocalValue(rate ? String(rate) : '');
                requestAnimationFrame(() => {
                    if (document.activeElement === el) {
                        el.select();
                    }
                });
            }
        });
    };

    const handleBlur = () => {
        setIsFocused(false);
        setLocalValue(blurredValue);
    };

    return (
        <Input
            ref={ref}
            data-field="rate"
            type="number"
            tabIndex={-1}
            value={isFocused ? localValue : blurredValue}
            onFocus={handleFocus}
            onBlur={handleBlur}
            onChange={(e) => {
                setLocalValue(e.target.value);
                onChange(e.target.value);
            }}
            className={cn(
                "h-7 text-xs text-right font-mono px-1.5",
                // Suppress the focus ring until the RAF guard confirms focus stayed.
                // This prevents the visible blink during transient focus events.
                !isFocused && "focus-visible:ring-0 focus-visible:border-input"
            )}
            placeholder="0.00"
            step="0.01"
            disabled={isReadOnly}
            title={taxInclusive && resolvedGstRate > 0 ? `Inclusive rate: ${rate}  |  Ex-tax: ${exTaxRate.toFixed(2)}` : undefined}
        />
    );
});
RateCell.displayName = 'RateCell';

interface FormattedNumberInputProps extends Omit<React.ComponentProps<typeof Input>, 'value' | 'onChange'> {
    value?: number | null;
    onChangeValue: (val: string) => void;
    decimals?: number;
    emptyWhenZero?: boolean;
}

const FormattedNumberInput = React.forwardRef<HTMLInputElement, FormattedNumberInputProps>(
    ({ value, onChangeValue, decimals = 2, emptyWhenZero = true, onFocus, onBlur, onKeyDown, ...props }, ref) => {
        const [isFocused, setIsFocused] = React.useState(false);
        const [localValue, setLocalValue] = React.useState('');

        const blurredValue = React.useMemo(() => {
            if (typeof value !== 'number' || !Number.isFinite(value)) {
                return '';
            }

            if (value === 0 && emptyWhenZero) {
                return '';
            }

            return value.toFixed(decimals);
        }, [decimals, emptyWhenZero, value]);

        React.useEffect(() => {
            if (!isFocused) {
                setLocalValue(blurredValue);
            }
        }, [blurredValue, isFocused]);

        const handleFocus = (e: React.FocusEvent<HTMLInputElement>) => {
            const el = e.currentTarget;
            onFocus?.(e);

            requestAnimationFrame(() => {
                if (document.activeElement === el) {
                    setIsFocused(true);
                    setLocalValue(value || value === 0 ? String(value) : '');
                    requestAnimationFrame(() => {
                        if (document.activeElement === el) {
                            el.select();
                        }
                    });
                }
            });
        };

        const handleBlur = (e: React.FocusEvent<HTMLInputElement>) => {
            setIsFocused(false);
            setLocalValue(blurredValue);
            onBlur?.(e);
        };

        const handleChange = (e: React.ChangeEvent<HTMLInputElement>) => {
            setLocalValue(e.target.value);
            onChangeValue(e.target.value);
        };

        return (
            <Input
                ref={ref}
                type="number"
                value={isFocused ? localValue : blurredValue}
                onFocus={handleFocus}
                onBlur={handleBlur}
                onChange={handleChange}
                onKeyDown={onKeyDown}
                {...props}
            />
        );
    }
);
FormattedNumberInput.displayName = 'FormattedNumberInput';

interface Product {
    id: string;
    code: string;
    name: string;
    barcode?: string;
    part_number?: string;
    unit_id: string;
    purchase_rate?: number;
    sales_rate?: number;
    mrp?: number;
}

interface Service {
    id: string;
    code: string;
    name: string;
    unit_id?: string;
    hsn_sac_code?: string;
}

interface Unit {
    id: string;
    name: string;
    symbol: string;
}

interface ItemAmount {
    finalQty: number;
    amount: number;
    taxAmount: number;
    total: number;
}

export interface ColumnSettings {
    id: string;
    label: string;
    visible: boolean;
    order: number;
    defaultValue?: string | number;
    width?: string;
}

export interface VoucherItemsSectionProps {
    items: any[];
    products: Product[];
    services?: Service[];               // NEW: list of services for service rows
    productUnitsByProduct?: Record<string, any[]>;
    units: Unit[];
    isReadOnly: boolean;
    onAddItem: (index?: number) => void;
    onRemoveItem: (index: number) => void;
    onUpdateItem: (index: number, field: string, value: any, options?: { initialQuantity?: number }) => void;
    getItemAmount: (item: any) => ItemAmount;
    header?: React.ReactNode;
    addItemLabel?: string;
    disableAdd?: boolean;
    settings?: { columns: ColumnSettings[], skipToNextRowAfterQty?: boolean, skipToNextRowAfterProduct?: boolean, incrementQtyOnDuplicate?: boolean, updateRatesOnPurchase?: boolean, showProductInfoOnHover?: boolean, masterProductsEnabled?: boolean, allowTotalInput?: boolean };
    footerRightContent?: React.ReactNode;
    footerLeftContent?: React.ReactNode;
    onProductCreate?: (name: string, rowIndex: number) => void;
    onServiceCreate?: (name: string, rowIndex: number) => void; // NEW
    onSectionExit?: () => void;
    defaultUnitKind?: ProductUnitDefaultKind;
    gstSlabs?: GstTaxSlab[];
    fullProducts?: TauriProduct[];
    taxInclusive?: boolean;
    isMarginSchemeInvoice?: boolean;
    moneyFormatter?: (amount: number | null | undefined, options?: any) => string;
    /** Called when Space is pressed on the Sales Rate cell. Args: productId, productName, unitId */
    onSalesRateSpaceKey?: (productId: string, productName: string, unitId: string) => void;
}
export interface VoucherItemsSectionRef {
    focusFirstProduct: () => void;
}

const DEFAULT_COLUMNS: ColumnSettings[] = [
    { id: 'sl_no', label: '#', visible: true, order: -1 },
    { id: 'product', label: 'Item', visible: true, order: 0 },
    { id: 'quantity', label: 'Qty', visible: true, order: 1 },
    { id: 'unit', label: 'Unit', visible: true, order: 2 },
    { id: 'rate', label: 'Rate', visible: true, order: 3 },
    { id: 'count', label: 'Count', visible: true, order: 4 },
    { id: 'deduction', label: 'Deduction', visible: true, order: 5 },
    { id: 'final_qty', label: 'Final Qty', visible: true, order: 6 },
    { id: 'amount', label: 'Amount', visible: true, order: 7 },
    { id: 'discount_percent', label: 'Disc %', visible: false, order: 8 },
    { id: 'discount_amount', label: 'Disc', visible: false, order: 9 },
    { id: 'total', label: 'Total', visible: true, order: 10 },
];

/**
 * Given the total a user typed into the Total cell, back-calculate the item rate.
 *
 * The entered total is treated as the full line total including GST.
 *
 * @param enteredTotal   - Value the user typed (treated as tax-inclusive line total)
 * @param finalQty       - Resolved qty (initial_quantity - count × deduction_per_unit)
 * @param gstRate        - Resolved GST % for this line (0 when GST is disabled / not set)
 * @param taxInclusive   - Whether the voucher is in tax-inclusive mode
 * @param discountAmount - Item-level flat discount already applied to this row
 */
function reverseCalculateRate(
    enteredTotal: number,
    finalQty: number,
    gstRate: number,
    taxInclusive: boolean,
    discountAmount: number = 0,
): number {
    if (finalQty === 0) return 0;

    if (taxInclusive) {
        // In taxInclusive mode: total = finalQty × rate − discountAmount
        // (the /divisor and ×divisor cancel each other in calculateVoucherDiscounts)
        return (enteredTotal + discountAmount) / finalQty;
    }

    if (gstRate === 0) {
        // No GST: total = finalQty × rate − discountAmount
        return (enteredTotal + discountAmount) / finalQty;
    }

    // Tax-exclusive with GST:
    // total = (finalQty × rate − discountAmount) × (1 + gstRate / 100)
    // → rate = (total / (1 + gstRate / 100) + discountAmount) / finalQty
    return (enteredTotal / (1 + gstRate / 100) + discountAmount) / finalQty;
}

export const VoucherItemsSection = React.forwardRef<VoucherItemsSectionRef, VoucherItemsSectionProps>((
    {
    items,
    products,
    services = [],
    productUnitsByProduct,
    units,
    isReadOnly,
    onAddItem,
    onRemoveItem,
    onUpdateItem,
    getItemAmount,
    header,
    addItemLabel,
    disableAdd,
    settings,
    footerRightContent,
    footerLeftContent,
    onProductCreate,
    onSectionExit,
    defaultUnitKind = 'sale',
    gstSlabs = [],
    fullProducts = [],
    taxInclusive = false,
    isMarginSchemeInvoice = false,
    moneyFormatter,
    onSalesRateSpaceKey,
}, ref) => {
    const defaultMoney = useMoney();
    const money = moneyFormatter || defaultMoney;
    // Ref to the first product combobox
    const firstProductRef = useRef<HTMLButtonElement>(null);
    // A Combobox closes in a portal and restores focus asynchronously. Keep the
    // requested target here until its close lifecycle has completed instead of
    // relying on a timing-dependent timeout.
    const postSelectionFocusRef = useRef<{
        sourceRowIdx: number;
        mode: 'nextField' | 'rowProduct' | 'rowQty';
        targetRowIdx: number;
    } | null>(null);
    // Stores the last keyword the user typed in any row's product search box so
    // that pressing ↓ on the next (empty) row pre-fills that search term.
    const lastProductSearchRef = useRef<string>('');

    const [comboboxDisplaySettings, setComboboxDisplaySettings] = React.useState<ProductComboboxDisplaySettings>(DEFAULT_COMBOBOX_DISPLAY_SETTINGS);
    const [columnWidths, setColumnWidths] = React.useState<ProductComboboxColumnWidths>(DEFAULT_COMBOBOX_COLUMN_WIDTHS);
    const [groups, setGroups] = React.useState<any[]>([]);
    const [brands, setBrands] = React.useState<any[]>([]);
    const [stockMap, setStockMap] = React.useState<Record<string, number>>({});
    const [traceProductId, setTraceProductId] = React.useState<string | null>(null);

    const handlePageDownOnCombobox = (val: string | number) => {
        if (!val) return;
        const strVal = String(val);
        let prodId: string | null = null;
        if (strVal.startsWith('p:')) {
            prodId = strVal.slice(2);
        } else if (!strVal.startsWith('s:') && !strVal.startsWith('custom:')) {
            prodId = strVal;
        }
        if (prodId) {
            setTraceProductId(prodId);
        }
    };

    React.useEffect(() => {
        invoke<string | null>('get_app_setting', { key: 'product_combobox_display_settings' })
            .then(v => {
                if (v) {
                    try { setComboboxDisplaySettings(JSON.parse(v)); } catch {}
                }
            })
            .catch(console.error);

        invoke<string | null>('get_app_setting', { key: 'product_combobox_column_widths' })
            .then(v => {
                if (v) {
                    try { setColumnWidths(JSON.parse(v)); } catch {}
                }
            })
            .catch(console.error);

        invoke<any[]>('get_product_groups').then(setGroups).catch(console.error);
        invoke<any[]>('get_product_brands').then(setBrands).catch(console.error);
    }, []);

    const hasCurrentStockCol = Boolean(settings?.columns?.some(c => c.id === 'current_stock' && c.visible));
    React.useEffect(() => {
        if (comboboxDisplaySettings.show_stock || hasCurrentStockCol) {
            invoke<any[]>('get_stock_report', { groupId: null, asOnDate: new Date().toISOString().split('T')[0] })
                .then(summary => {
                    const map: Record<string, number> = {};
                    for (const item of summary) {
                        map[item.product_id] = item.current_stock;
                    }
                    setStockMap(map);
                })
                .catch(console.error);
        }
    }, [comboboxDisplaySettings.show_stock, hasCurrentStockCol]);

    // FOCUSABLE_FIELDS: the column ids (in order) that can receive keyboard focus after product selection.
    // 'product' itself is excluded; 'final_qty', 'amount', 'total' are read-only display cells.
    const FOCUSABLE_FIELD_IDS = ['quantity', 'unit', 'rate', 'count', 'deduction', 'discount_percent', 'discount_amount', 'tax_rate', 'purchase_cost', 'reason', 'description', 'remarks'];

    /**
     * Focus the first editable field after 'product' in the current column order.
     * Uses data-field attributes on each rendered cell.
     */
    const focusFirstEditableAfterProduct = (rowIndex: number) => {
        // columns is sorted by order and already filtered to visible ones
        const orderedEditableIds = columns
            .filter(c => c.id !== 'sl_no' && c.id !== 'product' && FOCUSABLE_FIELD_IDS.includes(c.id))
            .map(c => c.id);

        const row = document.querySelector(`[data-row-index="${rowIndex}"]`);
        if (!row) return;

        for (const fieldId of orderedEditableIds) {
            const el = row.querySelector(`[data-field="${fieldId}"]`) as HTMLElement | null;
            if (el) {
                el.focus();
                if (el instanceof HTMLInputElement) el.select();
                return;
            }
        }
    };

    /** Run a callback once the DOM row for rowIndex is mounted, retrying across animation frames. */
    const withMountedRow = (rowIndex: number, onRow: (row: Element) => void, attemptsLeft = 6) => {
        const row = document.querySelector(`[data-row-index="${rowIndex}"]`);
        if (row) {
            onRow(row);
        } else if (attemptsLeft > 0) {
            requestAnimationFrame(() => withMountedRow(rowIndex, onRow, attemptsLeft - 1));
        }
    };

    /** Focus the product Combobox (or first editable input) in a row and open its popover. */
    const focusRowProduct = (rowIndex: number) => {
        withMountedRow(rowIndex, (row) => {
            const target = (
                row.querySelector('button[role="combobox"]:not([data-unit-trigger="true"]):not([disabled])') ||
                row.querySelector('input:not([disabled]), button:not([disabled])')
            ) as HTMLElement | null;
            if (!target) return;

            const wasFocused = document.activeElement === target;
            target.focus();
            if (target instanceof HTMLInputElement) {
                target.select();
            } else if (target instanceof HTMLButtonElement) {
                // Combobox opens automatically on focus when openOnFocus=true.
                // Only click if focus() couldn't fire onFocus (already focused) or
                // if the popover is still closed after React commits.
                if (wasFocused && target.getAttribute('aria-expanded') !== 'true') {
                    target.click();
                } else {
                    requestAnimationFrame(() => {
                        if (document.activeElement === target && target.getAttribute('aria-expanded') !== 'true') {
                            target.click();
                        }
                    });
                }
            }
        });
    };

    /** Focus the quantity input in a given row and select its contents. */
    const focusRowQuantity = (rowIndex: number) => {
        withMountedRow(rowIndex, (row) => {
            const qtyInput = row.querySelector('[data-field="quantity"]') as HTMLElement | null;
            qtyInput?.focus();
            if (qtyInput instanceof HTMLInputElement) qtyInput.select();
        });
    };

    // Expose methods to parent component
    useImperativeHandle(ref, () => ({
        focusFirstProduct: () => {
            if (firstProductRef.current) {
                firstProductRef.current.focus();
            }
        }
    }));

    // Internal row navigation handling
    const { handleRowKeyDown } = useVoucherRowNavigation({
        onRemoveItem,
        onAddItem
    });

    const GST_COL_IDS = ['gst_rate', 'cgst', 'sgst', 'igst'];

    const columns = useMemo(() => {
        let cols = settings?.columns ? [...settings.columns] : DEFAULT_COLUMNS.filter(c => c.id !== 'sl_no');
        cols = cols.sort((a, b) => a.order - b.order).filter(c => c.visible && c.id !== 'sl_no');

        if (gstSlabs.length === 0) {
            // GST disabled -- strip GST columns from saved settings
            cols = cols.filter(c => !GST_COL_IDS.includes(c.id));
        } else if (!cols.some(c => GST_COL_IDS.includes(c.id))) {
            // GST enabled but no GST cols in saved settings yet -- auto-inject defaults
            const amountIdx = cols.findIndex(c => c.id === 'amount');
            const insertAt = amountIdx >= 0 ? amountIdx + 1 : cols.length;
            cols.splice(insertAt, 0,
                { id: 'gst_rate', label: 'GST%',    visible: true, order: 7.4 },
                { id: 'cgst',     label: 'CGST \u20b9', visible: true, order: 7.5 },
                { id: 'sgst',     label: 'SGST \u20b9', visible: true, order: 7.6 },
            );
        }
        // else: user already has GST cols in saved voucher settings -- respect them

        if (isMarginSchemeInvoice) {
            const rateIdx = cols.findIndex(c => c.id === 'rate');
            const insertAt = rateIdx >= 0 ? rateIdx + 1 : cols.length;
            cols.splice(insertAt, 0, { id: 'purchase_cost', label: 'P. Cost \u20b9', visible: true, order: 3.5 });
        }

        return [{ id: 'sl_no', label: '#', visible: true, order: -1 } as ColumnSettings, ...cols];
    }, [settings, gstSlabs, isMarginSchemeInvoice]);

    const getGridTemplate = () => {
        return columns.map(col => {
            if (col.id === 'sl_no') return '22px';
            if (col.id === 'product') return 'minmax(160px, 2.5fr)';
            if (col.id === 'unit') return 'minmax(64px, 0.85fr)';
            if (['cgst', 'sgst', 'igst'].includes(col.id)) return 'minmax(62px, 0.8fr)';
            if (['sales_rate', 'mrp', 'purchase_cost'].includes(col.id)) return 'minmax(66px, 0.8fr)';
            if (col.id === 'deduction') return 'minmax(66px, 0.7fr)';
            if (col.id === 'amount') return 'minmax(74px, 0.8fr)';
            if (['discount_percent', 'discount_amount', 'tax_rate', 'gst_rate'].includes(col.id)) return 'minmax(56px, 0.65fr)';
            if (col.id === 'final_qty') return 'minmax(66px, 0.85fr)';
            if (col.id === 'total') return 'minmax(80px, 1fr)';
            return 'minmax(66px, 0.9fr)';
        }).join(' ') + ' 54px';
    };

    const gridStyle = {
        gridTemplateColumns: getGridTemplate(),
        display: 'grid',
        gap: '0.375rem',
        alignItems: 'center'
    };

    const focusNextFieldFromUnit = (rowIndex: number, currentElement?: HTMLElement | null) => {
        const row = document.querySelector(`[data-row-index="${rowIndex}"]`);
        if (!row) return;

        const focusables = Array.from(
            row.querySelectorAll('[data-unit-trigger="true"], input:not([disabled]), button:not([disabled])')
        ) as HTMLElement[];

        const currentIndex = currentElement
            ? focusables.findIndex(el => el === currentElement)
            : focusables.findIndex(el => el.getAttribute('data-unit-trigger') === 'true');

        if (currentIndex >= 0 && currentIndex + 1 < focusables.length) {
            const nextField = focusables[currentIndex + 1];
            nextField?.focus();
            if (nextField instanceof HTMLInputElement) {
                nextField.select();
            }
            return;
        }

        onSectionExit?.();
    };

    const RIGHT_ALIGNED_COLS = new Set([
        'quantity', 'rate', 'purchase_cost', 'count', 'deduction',
        'amount', 'discount_percent', 'discount_amount', 'tax_rate',
        'cgst', 'sgst', 'igst', 'total', 'sales_rate', 'mrp',
        'current_stock', 'diff_qty', 'adjustment_qty',
    ]);
    const CENTER_ALIGNED_COLS = new Set(['sl_no', 'final_qty', 'gst_rate']);

    const defaultHeader = (
        <div style={gridStyle} className="px-3 py-1 text-xs font-medium text-muted-foreground bg-muted/20">
            {columns.map(col => (
                <div
                    key={col.id}
                    title={col.label}
                    className={cn(
                        'truncate',
                        RIGHT_ALIGNED_COLS.has(col.id) ? 'text-right' : '',
                        CENTER_ALIGNED_COLS.has(col.id) ? 'text-center' : ''
                    )}
                >
                    {col.label}
                </div>
            ))}
            <div />
        </div>
    );

    const productMap = useMemo(() => {
        const map = new Map<string, Product>();
        for (const p of products) {
            map.set(String(p.id), p);
        }
        return map;
    }, [products]);

    const fullProductMap = useMemo(() => {
        const map = new Map<string, TauriProduct>();
        for (const p of fullProducts) {
            map.set(String(p.id), p);
        }
        return map;
    }, [fullProducts]);

    const gstSlabMap = useMemo(() => {
        const map = new Map<string, GstTaxSlab>();
        for (const s of gstSlabs) {
            map.set(s.id, s);
        }
        return map;
    }, [gstSlabs]);

    const unitsMap = useMemo(() => {
        const map = new Map<string, Unit>();
        for (const u of units) {
            map.set(String(u.id), u);
        }
        return map;
    }, [units]);

    const baseProductOptions = useMemo(() => {
        return products.map(p => {
            const opt = buildProductComboboxOption({
                product: p as any,
                groups,
                brands,
                displaySettings: comboboxDisplaySettings,
                stockMap,
                moneyFormatter: (amt) => (amt !== undefined && amt !== null ? money(amt) : ''),
            });
            return {
                ...opt,
                value: `p:${p.id}`,
            };
        });
    }, [products, groups, brands, comboboxDisplaySettings, stockMap, money]);

    const serviceOptions = useMemo(() => {
        return (services ?? []).map(s => ({
            value: `s:${s.id}`,
            label: s.code ? `${s.code} ${s.name}` : s.name,
            itemLabel: s.name,
            columns: s.code ? { code: s.code } : undefined,
            searchString: `${s.code || ''} ${s.name}`,
            keywords: [s.code, s.name].filter(Boolean) as string[],
        }));
    }, [services]);

    const baseCatalogOptions = useMemo(() => {
        return [...baseProductOptions, ...serviceOptions];
    }, [baseProductOptions, serviceOptions]);

    const cbHeaderCols = useMemo(() => getProductComboboxHeaderColumns(comboboxDisplaySettings, columnWidths), [comboboxDisplaySettings, columnWidths]);
    const cbWidthClass = useMemo(() => getProductComboboxWidthClass(comboboxDisplaySettings, columnWidths), [comboboxDisplaySettings, columnWidths]);

    return (
    <>
        <VoucherItemsTable
            header={header || defaultHeader}
            onAddItem={onAddItem}
            addItemLabel={addItemLabel}
            disableAdd={disableAdd ?? isReadOnly}
            footerRightContent={footerRightContent}
            footerLeftContent={footerLeftContent}
        >
            {items.map((item, idx) => {
                const calc = getItemAmount(item);
                const product = item.product_id ? productMap.get(String(item.product_id)) : undefined;
                const productUnits = product ? (productUnitsByProduct?.[product.id] ?? []) : [];
                const resolvedUnitId = item.unit_id
                    ? String(item.unit_id)
                    : (product
                        ? getDefaultProductUnitId(productUnits, defaultUnitKind, product.unit_id)
                        : undefined) ?? '';

                // Prefer the saved voucher-item snapshot for GST display on posted vouchers.
                const fullProduct = item.product_id ? fullProductMap.get(String(item.product_id)) : undefined;
                let resolvedGstRate = item.tax_rate || 0;
                if (typeof item.resolved_gst_rate === 'number' && item.resolved_gst_rate > 0) {
                    resolvedGstRate = item.resolved_gst_rate;
                } else if (item.gst_slab_id && gstSlabs.length > 0) {
                    const savedSlab = gstSlabMap.get(item.gst_slab_id);
                    if (savedSlab) {
                        resolvedGstRate = savedSlab.is_dynamic === 1
                            ? (item.rate <= savedSlab.threshold ? savedSlab.below_rate : savedSlab.above_rate)
                            : savedSlab.fixed_rate;
                    }
                } else if (fullProduct?.gst_slab_id && gstSlabs.length > 0) {
                    const slab = gstSlabMap.get(fullProduct.gst_slab_id);
                    if (slab) {
                        resolvedGstRate = slab.is_dynamic === 1
                            ? (item.rate <= slab.threshold ? slab.below_rate : slab.above_rate)
                            : slab.fixed_rate;
                    }
                }
                const finalQty = item.initial_quantity - item.count * item.deduction_per_unit;
                const grossAmt = (finalQty * item.rate) - (item.discount_amount || 0);
                // When tax-inclusive: reverse-calculate base and tax from inclusive amount
                const baseAmt = taxInclusive && resolvedGstRate > 0
                    ? grossAmt / (1 + resolvedGstRate / 100)
                    : grossAmt;
                const totalGstAmt = calc.taxAmount;
                const cgstAmt = typeof item.cgst_amount === 'number' && item.cgst_amount > 0 ? item.cgst_amount : totalGstAmt / 2;
                const sgstAmt = typeof item.sgst_amount === 'number' && item.sgst_amount > 0 ? item.sgst_amount : totalGstAmt / 2;
                const igstAmt = typeof item.igst_amount === 'number' && item.igst_amount > 0 ? item.igst_amount : totalGstAmt;
                // Reverse ex-tax rate per unit (for display when blurred)
                const exTaxRate = taxInclusive && resolvedGstRate > 0 && finalQty > 0
                    ? baseAmt / finalQty
                    : item.rate;

                // Handle number input changes safely
                const handleNumberChange = (field: string, val: string) => {
                    onUpdateItem(idx, field, parseFloat(val) || 0);
                };

                const renderCell = (col: ColumnSettings) => {
                    switch (col.id) {
                        case 'sl_no':
                            return (settings?.showProductInfoOnHover && item.product_id) ? (
                                <HoverCard key={col.id} openDelay={300} closeDelay={100}>
                                    <HoverCardTrigger asChild>
                                        <div className="h-7 text-xs w-full flex items-center justify-center font-medium text-muted-foreground/70 cursor-default select-none pr-1 hover:text-foreground transition-colors">
                                            {idx + 1}
                                        </div>
                                    </HoverCardTrigger>
                                    <HoverCardContent side="right" align="start" className="w-52 p-3">
                                        <ProductHoverInfo productId={item.product_id} fullProducts={fullProducts} />
                                    </HoverCardContent>
                                </HoverCard>
                            ) : (
                                <div key={col.id} className="h-7 text-xs w-full flex items-center justify-center font-medium text-muted-foreground/70 cursor-default select-none pr-1">
                                    {idx + 1}
                                </div>
                            );
                        case 'product': {
                            const itemDescOrName = item.product_name || item.description || '';
                            const hasCatalogItem = (item.item_type === 'service' && item.service_id) || Boolean(item.product_id);
                            const customOption = (!hasCatalogItem && itemDescOrName) ? [{
                                value: `custom:${item.id || idx}`,
                                label: itemDescOrName,
                                itemLabel: itemDescOrName,
                                searchString: itemDescOrName,
                                keywords: [itemDescOrName],
                            }] : [];
                            const allOptions = customOption.length > 0 ? [...baseCatalogOptions, ...customOption] : baseCatalogOptions;
                            const currentValue = item.item_type === 'service' && item.service_id
                                ? `s:${item.service_id}`
                                : item.product_id
                                    ? `p:${item.product_id}`
                                    : itemDescOrName
                                        ? `custom:${item.id || idx}`
                                        : null;
                            return (
                                <Combobox
                                    key={col.id}
                                    ref={idx === 0 ? firstProductRef : undefined}
                                    headerColumns={cbHeaderCols}
                                    popoverClassName={cbWidthClass}
                                    options={allOptions}
                                    value={currentValue ?? undefined}
                                    onSearchChange={(term) => { lastProductSearchRef.current = term; }}
                                    initialSearchValue={!currentValue ? lastProductSearchRef.current : undefined}
                                    onChange={(value) => {
                                        if (!value) return;
                                        const strVal = String(value);

                                        if (strVal.startsWith('p:')) {
                                            const prodId = strVal.slice(2);

                                            // --- Increment Qty on Duplicate ---
                                            if (settings?.incrementQtyOnDuplicate) {
                                                const existingIdx = items.findIndex(
                                                    (it, i) => i !== idx && String(it.product_id) === prodId
                                                );
                                                if (existingIdx !== -1) {
                                                    const existingQty = items[existingIdx].initial_quantity || 0;
                                                    const isCurrentRowEmpty = !items[idx].product_id;
                                                    // Remove the current (new/empty) row FIRST (synchronously),
                                                    // THEN call onUpdateItem to increment qty.
                                                    //
                                                    // Fix for stale-closure bug: the old approach used
                                                    // setTimeout(() => onRemoveItem(idx), 0) AFTER onUpdateItem.
                                                    // This caused onRemoveItem's updateTotalsWithItems to run after
                                                    // onUpdateItem's and overwrite the correct total with a stale one.
                                                    //
                                                    // By removing first, then incrementing, onUpdateItem is the LAST
                                                    // call to updateTotalsWithItems. The empty row contributes ₹0 to
                                                    // the total, so the calculation in onUpdateItem (which still reads
                                                    // the stale items array including the empty row) is still correct.
                                                    if (isCurrentRowEmpty) {
                                                        onRemoveItem(idx);
                                                    }
                                                    onUpdateItem(existingIdx, 'initial_quantity', existingQty + 1);

                                                    // When skipToNextRowAfterProduct is also on, focus the next product input
                                                    // so the user can keep scanning/selecting products without interruption.
                                                    if (settings?.skipToNextRowAfterProduct) {
                                                        const remainingCount = isCurrentRowEmpty ? items.length - 1 : items.length;
                                                        const lastRemainingItem = isCurrentRowEmpty
                                                            ? (idx === items.length - 1 ? items[items.length - 2] : items[items.length - 1])
                                                            : items[items.length - 1];
                                                        const needsNewRow = remainingCount === 0 || Boolean(lastRemainingItem?.product_id || lastRemainingItem?.service_id);
                                                        const targetRowIdx = needsNewRow ? remainingCount : remainingCount - 1;
                                                        if (needsNewRow) {
                                                            onAddItem();
                                                        }
                                                        if (isCurrentRowEmpty) {
                                                            // Current row unmounts immediately, so its onAfterSelect won't fire.
                                                            requestAnimationFrame(() => focusRowProduct(targetRowIdx));
                                                        } else {
                                                            document.body.setAttribute('data-voucher-selecting', 'true');
                                                            postSelectionFocusRef.current = {
                                                                sourceRowIdx: idx,
                                                                mode: 'rowProduct',
                                                                targetRowIdx,
                                                            };
                                                        }
                                                    } else {
                                                        // Default: focus the incremented row's quantity field
                                                        const targetQtyRowIdx = (isCurrentRowEmpty && existingIdx > idx) ? existingIdx - 1 : existingIdx;
                                                        if (isCurrentRowEmpty) {
                                                            requestAnimationFrame(() => focusRowQuantity(targetQtyRowIdx));
                                                        } else {
                                                            document.body.setAttribute('data-voucher-selecting', 'true');
                                                            postSelectionFocusRef.current = {
                                                                sourceRowIdx: idx,
                                                                mode: 'rowQty',
                                                                targetRowIdx: targetQtyRowIdx,
                                                            };
                                                        }
                                                    }
                                                    return;
                                                }
                                            }

                                            // --- Skip to Next Row After Product ---
                                            // Set a flag so the RateCell knows to reject transient focus.
                                            document.body.setAttribute('data-voucher-selecting', 'true');
                                            if (settings?.skipToNextRowAfterProduct) {
                                                postSelectionFocusRef.current = {
                                                    sourceRowIdx: idx,
                                                    mode: 'rowProduct',
                                                    targetRowIdx: idx + 1,
                                                };
                                                onUpdateItem(idx, 'product_id', prodId, { initialQuantity: 1 });
                                                if (idx >= items.length - 1) {
                                                    onAddItem();
                                                }
                                            } else {
                                                postSelectionFocusRef.current = {
                                                    sourceRowIdx: idx,
                                                    mode: 'nextField',
                                                    targetRowIdx: idx,
                                                };
                                                onUpdateItem(idx, 'product_id', prodId);
                                            }
                                        } else if (strVal.startsWith('s:')) {
                                            const svcId = strVal.slice(2);
                                            document.body.setAttribute('data-voucher-selecting', 'true');
                                            postSelectionFocusRef.current = {
                                                sourceRowIdx: idx,
                                                mode: 'nextField',
                                                targetRowIdx: idx,
                                            };
                                            onUpdateItem(idx, 'service_id', svcId);
                                        }
                                    }}
                                    onAfterSelect={() => {
                                        const pending = postSelectionFocusRef.current;
                                        if (!pending || pending.sourceRowIdx !== idx) return;

                                        postSelectionFocusRef.current = null;
                                        requestAnimationFrame(() => {
                                            document.body.removeAttribute('data-voucher-selecting');
                                            if (pending.mode === 'rowProduct') {
                                                focusRowProduct(pending.targetRowIdx);
                                            } else if (pending.mode === 'rowQty') {
                                                focusRowQuantity(pending.targetRowIdx);
                                            } else {
                                                focusFirstEditableAfterProduct(pending.targetRowIdx);
                                            }
                                        });
                                    }}
                                    placeholder="Select product"
                                    searchPlaceholder="Search products..."
                                    disabled={isReadOnly}
                                    onActionClick={() => onProductCreate?.('', idx)}
                                    onCreate={(name) => onProductCreate?.(name, idx)}
                                    onPageDown={handlePageDownOnCombobox}
                                    onEmptyEnter={() => {
                                        if (idx > 0) { onRemoveItem(idx); onSectionExit?.(); }
                                    }}
                                />
                            );
                        }
                        case 'quantity':
                            return (
                                <QuantityInput
                                    key={col.id}
                                    data-field="quantity"
                                    value={item.initial_quantity || ''}
                                    onChange={(e) => handleNumberChange('initial_quantity', e.target.value)}
                                    onKeyDown={(e) => {
                                        if (e.key === 'Enter') {
                                            const val = e.currentTarget.value;
                                            if (!val || isNaN(parseFloat(val)) || parseFloat(val) === 0) {
                                                e.preventDefault();
                                                e.stopPropagation();
                                            } else if (settings?.skipToNextRowAfterQty) {
                                                e.preventDefault();
                                                e.stopPropagation();

                                                const nextRowIdx = idx + 1;
                                                if (idx >= items.length - 1) {
                                                    onAddItem();
                                                }
                                                requestAnimationFrame(() => focusRowProduct(nextRowIdx));
                                            }
                                        }
                                    }}
                                    className="h-7 text-xs text-right font-mono px-1.5"
                                    placeholder="0.000"
                                    step="0.001"
                                    disabled={isReadOnly}
                                />
                            );
                        case 'unit':
                            return (
                                <Select
                                    key={col.id}
                                    value={resolvedUnitId}
                                    onValueChange={(value) => {
                                        onUpdateItem(idx, 'unit_id', value);
                                        setTimeout(() => {
                                            focusNextFieldFromUnit(
                                                idx,
                                                document.querySelector(`[data-row-index="${idx}"] [data-unit-trigger="true"]`) as HTMLElement | null
                                            );
                                        }, 10);
                                    }}
                                    disabled={isReadOnly || !product || productUnits.length === 0}
                                >
                                    <SelectTrigger
                                        className="h-7 w-full text-xs font-medium"
                                        data-field="unit"
                                        data-unit-trigger="true"
                                        onKeyDown={(e) => {
                                            if (e.key === 'Enter') {
                                                e.preventDefault();
                                                e.stopPropagation();
                                                focusNextFieldFromUnit(idx, e.currentTarget as HTMLElement);
                                            }
                                        }}
                                    >
                                        <SelectValue placeholder="Unit" />
                                    </SelectTrigger>
                                    <SelectContent>
                                        {productUnits.length > 0 ? productUnits.map((conversion) => {
                                            const unit = unitsMap.get(String(conversion.unit_id));
                                            return (
                                                <SelectItem key={conversion.id} value={String(conversion.unit_id)}>
                                                    {unit ? unit.symbol : conversion.unit_symbol}
                                                </SelectItem>
                                            );
                                        }) : (
                                            <SelectItem value={product?.unit_id ? String(product.unit_id) : 'none'} disabled>
                                                {unitsMap.get(resolvedUnitId)?.symbol || '-'}
                                            </SelectItem>
                                        )}
                                    </SelectContent>
                                </Select>
                            );
                        case 'rate':
                            return (
                                <RateCell
                                    key={col.id}
                                    rate={item.rate || 0}
                                    exTaxRate={exTaxRate}
                                    taxInclusive={taxInclusive}
                                    resolvedGstRate={resolvedGstRate}
                                    isReadOnly={isReadOnly}
                                    onChange={(val) => handleNumberChange('rate', val)}
                                />
                            );
                        case 'purchase_cost':
                            return (
                                <FormattedNumberInput
                                    key={col.id}
                                    data-field="purchase_cost"
                                    value={item.purchase_cost || 0}
                                    onChangeValue={(val) => handleNumberChange('purchase_cost', val)}
                                    className="h-7 text-xs text-right font-mono"
                                    placeholder="0.00"
                                    step="0.01"
                                    disabled={isReadOnly || item.item_type === 'service'}
                                    emptyWhenZero={false}
                                />
                            );
                        case 'count':
                            return (
                                <FormattedNumberInput
                                    key={col.id}
                                    data-field="count"
                                    value={item.count || 0}
                                    onChangeValue={(val) => handleNumberChange('count', val)}
                                    className="h-7 text-xs text-right font-mono px-1.5"
                                    placeholder="1.00"
                                    step="0.01"
                                    disabled={isReadOnly}
                                    emptyWhenZero={false}
                                />
                            );
                        case 'deduction':
                            return (
                                <FormattedNumberInput
                                    key={col.id}
                                    data-field="deduction"
                                    value={item.deduction_per_unit || 0}
                                    onChangeValue={(val) => handleNumberChange('deduction_per_unit', val)}
                                    className="h-7 text-xs text-right font-mono px-1.5"
                                    placeholder="0.00"
                                    step="0.01"
                                    disabled={isReadOnly}
                                />
                            );
                        case 'final_qty':
                            return (
                                <div key={col.id} className="h-7 text-xs flex items-center justify-center px-1.5 bg-muted/50 border border-input rounded-md font-medium font-mono">
                                    {calc.finalQty.toFixed(3)}
                                </div>
                            );
                        case 'amount':
                            // Show base (ex-tax) amount when tax-inclusive
                            return (
                                <div key={col.id} className="h-7 text-xs flex items-center justify-end px-2 bg-muted/50 border border-input rounded-md font-medium font-mono">
                                    {money(taxInclusive ? baseAmt : calc.amount)}
                                </div>
                            );
                        case 'discount_percent':
                            return (
                                <FormattedNumberInput
                                    key={col.id}
                                    data-field="discount_percent"
                                    value={item.discount_percent || 0}
                                    onChangeValue={(val) => handleNumberChange('discount_percent', val)}
                                    className="h-7 text-xs text-right font-mono"
                                    placeholder="0"
                                    step="0.01"
                                    disabled={isReadOnly}
                                />
                            );
                        case 'discount_amount':
                            return (
                                <FormattedNumberInput
                                    key={col.id}
                                    data-field="discount_amount"
                                    value={item.discount_amount || 0}
                                    onChangeValue={(val) => handleNumberChange('discount_amount', val)}
                                    className="h-7 text-xs text-right font-mono"
                                    placeholder="0.00"
                                    step="0.01"
                                    disabled={isReadOnly}
                                />
                            );
                        case 'tax_rate':
                            return (
                                <FormattedNumberInput
                                    key={col.id}
                                    data-field="tax_rate"
                                    value={item.tax_rate || 0}
                                    onChangeValue={(val) => handleNumberChange('tax_rate', val)}
                                    className="h-7 text-xs text-right font-mono"
                                    placeholder="0.00"
                                    step="0.01"
                                    disabled={isReadOnly}
                                />
                            );
                        case 'gst_rate':
                            return (
                                <div key={col.id} className="h-7 text-xs flex items-center justify-center bg-muted/50 border border-input rounded-md font-medium font-mono">
                                    {resolvedGstRate > 0 ? `${resolvedGstRate}%` : '-'}
                                </div>
                            );
                        case 'cgst':
                            return (
                                <div key={col.id} className="h-7 text-xs flex items-center justify-end px-2 bg-muted/50 border border-input rounded-md font-medium font-mono">
                                    {resolvedGstRate > 0 ? money(cgstAmt) : '-'}
                                </div>
                            );
                        case 'sgst':
                            return (
                                <div key={col.id} className="h-7 text-xs flex items-center justify-end px-2 bg-muted/50 border border-input rounded-md font-medium font-mono">
                                    {resolvedGstRate > 0 ? money(sgstAmt) : '-'}
                                </div>
                            );
                        case 'igst':
                            return (
                                <div key={col.id} className="h-7 text-xs flex items-center justify-end px-2 bg-muted/50 border border-input rounded-md font-medium font-mono">
                                    {resolvedGstRate > 0 ? money(igstAmt) : '-'}
                                </div>
                            );
                        case 'total':
                            if (settings?.allowTotalInput && !isReadOnly) {
                                // Editable total: reverse-calculate rate on blur/Enter
                                return (
                                    <input
                                        key={col.id}
                                        type="number"
                                        min={0}
                                        step="0.01"
                                        data-field="total"
                                        defaultValue={calc.total > 0 ? parseFloat(calc.total.toFixed(2)) : ''}
                                        placeholder="0.00"
                                        onFocus={(e) => e.target.select()}
                                        onBlur={(e) => {
                                            const enteredTotal = parseFloat(e.target.value);
                                            if (isNaN(enteredTotal) || enteredTotal < 0) return;
                                            const newRate = reverseCalculateRate(
                                                enteredTotal,
                                                calc.finalQty,
                                                resolvedGstRate,
                                                taxInclusive,
                                                item.discount_amount ?? 0,
                                            );
                                            const rounded = Math.round(newRate * 100) / 100;
                                            if (rounded !== item.rate) {
                                                onUpdateItem(idx, 'rate', rounded);
                                            }
                                        }}
                                        onKeyDown={(e) => {
                                            if (e.key === 'Enter') {
                                                // Commit the reverse-calculated rate inline,
                                                // then let the event bubble to handleRowKeyDown
                                                // which handles all Enter navigation for every input.
                                                const input = e.target as HTMLInputElement;
                                                const enteredTotal = parseFloat(input.value);
                                                if (!isNaN(enteredTotal) && enteredTotal >= 0) {
                                                    const newRate = reverseCalculateRate(
                                                        enteredTotal,
                                                        calc.finalQty,
                                                        resolvedGstRate,
                                                        taxInclusive,
                                                        item.discount_amount ?? 0,
                                                    );
                                                    const rounded = Math.round(newRate * 100) / 100;
                                                    if (rounded !== item.rate) {
                                                        onUpdateItem(idx, 'rate', rounded);
                                                    }
                                                }
                                                // Do NOT call e.preventDefault() or e.stopPropagation().
                                                // handleRowKeyDown on the parent row div catches this
                                                // event via bubbling and moves focus to the next input.
                                            }
                                        }}
                                        className="h-7 w-full text-xs text-right font-mono font-bold px-2 bg-muted/50 border border-input rounded-md focus:outline-none focus:ring-1 focus:ring-primary"
                                    />
                                );
                            }
                            return (
                                <div key={col.id} className="h-7 text-xs flex items-center justify-end px-2 bg-muted/50 border border-input rounded-md font-bold font-mono">
                                    {money(calc.total)}
                                </div>
                            );
                        case 'sales_rate': {
                            const isEditable = (settings?.updateRatesOnPurchase || settings?.masterProductsEnabled) && !isReadOnly;
                            const value = item.sales_rate !== undefined
                                ? item.sales_rate
                                : product?.sales_rate && (!settings?.masterProductsEnabled || (product as any).is_master !== 1)
                                    ? product.sales_rate
                                    : undefined;
                            return (
                                isEditable ? (
                                    <FormattedNumberInput
                                        key={col.id}
                                        data-field="sales_rate"
                                        value={value}
                                        onChangeValue={(val) => handleNumberChange('sales_rate', val)}
                                        className="h-7 text-xs text-right font-mono"
                                        placeholder="0.00"
                                        step="0.01"
                                        onKeyDown={(e) => {
                                            if (e.key === ' ' && onSalesRateSpaceKey && item.product_id) {
                                                e.preventDefault();
                                                e.stopPropagation();
                                                const prodName = product?.name || item.product_name || '';
                                                const unitId = item.unit_id || product?.unit_id || '';
                                                onSalesRateSpaceKey(String(item.product_id), prodName, String(unitId));
                                            }
                                        }}
                                    />
                                ) : (
                                    <div key={col.id} className="h-7 text-xs flex items-center justify-end px-2 bg-muted/50 border border-input rounded-md font-medium font-mono" title="Current sales rate from product master">
                                        {value ? money(value) : '-'}
                                    </div>
                                )
                            );
                        }
                        case 'mrp': {
                            const isEditable = (settings?.updateRatesOnPurchase || settings?.masterProductsEnabled) && !isReadOnly;
                            const value = item.mrp !== undefined
                                ? item.mrp
                                : product?.mrp && (!settings?.masterProductsEnabled || (product as any).is_master !== 1)
                                    ? product.mrp
                                    : undefined;
                            return (
                                isEditable ? (
                                    <FormattedNumberInput
                                        key={col.id}
                                        data-field="mrp"
                                        value={value}
                                        onChangeValue={(val) => handleNumberChange('mrp', val)}
                                        className="h-7 text-xs text-right font-mono"
                                        placeholder="0.00"
                                        step="0.01"
                                    />
                                ) : (
                                    <div key={col.id} className="h-7 text-xs flex items-center justify-end px-2 bg-muted/50 border border-input rounded-md font-medium font-mono" title="Current MRP from product master">
                                        {value ? money(value) : '-'}
                                    </div>
                                )
                            );
                        }
                        case 'current_stock': {
                            const stock = item.current_stock !== undefined
                                ? item.current_stock
                                : (item.product_id ? (stockMap[item.product_id] ?? 0) : null);
                            return (
                                <div key={col.id} className="h-7 text-xs flex items-center justify-end px-2 bg-muted/40 border border-input/60 rounded-md font-mono text-muted-foreground" title="Current system stock">
                                    {stock !== null ? Number(stock).toFixed(2) : '-'}
                                </div>
                            );
                        }
                        case 'diff_qty':
                        case 'adjustment_qty': {
                            const currentStock = item.current_stock !== undefined
                                ? item.current_stock
                                : (item.product_id ? (stockMap[item.product_id] ?? 0) : 0);
                            const actualStock = item.actual_stock ?? item.quantity ?? item.initial_quantity ?? 0;
                            const diff = item.adjustment_qty !== undefined ? item.adjustment_qty : (actualStock - currentStock);
                            const isPos = diff > 0.0001;
                            const isNeg = diff < -0.0001;
                            return (
                                <div key={col.id} className={cn(
                                    "h-7 text-xs flex items-center justify-end px-2 border rounded-md font-mono font-semibold",
                                    isPos && "text-emerald-600 bg-emerald-500/10 border-emerald-500/30",
                                    isNeg && "text-destructive bg-destructive/10 border-destructive/30",
                                    !isPos && !isNeg && "text-muted-foreground bg-muted/30 border-input/60"
                                )} title="Difference: Actual Stock - Current Stock">
                                    {isPos ? `+${diff.toFixed(2)}` : diff.toFixed(2)}
                                </div>
                            );
                        }
                        case 'reason':
                        case 'description':
                        case 'remarks': {
                            return (
                                <Input
                                    key={col.id}
                                    data-field={col.id}
                                    value={item.reason || item.description || item.remarks || ''}
                                    onChange={(e) => onUpdateItem(idx, col.id, e.target.value)}
                                    disabled={isReadOnly}
                                    placeholder={col.label || "Reason..."}
                                    className="h-7 text-xs"
                                />
                            );
                        }
                        default:
                            return <div key={col.id}></div>;
                    }
                };

                return (
                    <div
                        key={item.id || idx}
                        data-row-index={idx}
                        style={gridStyle}
                        className="group px-3 py-0.5 items-center hover:bg-muted/30 focus-within:bg-muted/50 border-b last:border-0"
                        onKeyDown={(e) => handleRowKeyDown(e, idx)}
                    >
                        {columns.map(col => renderCell(col))}

                        <div className="flex justify-end gap-1 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 transition-opacity">
                            <Button
                                type="button"
                                variant="ghost"
                                size="sm"
                                onClick={() => onAddItem(idx + 1)}
                                className="h-6 w-6 p-0"
                                title="Insert Item Below"
                                disabled={isReadOnly}
                            >
                                <IconPlus size={14} />
                            </Button>
                            <Button
                                type="button"
                                variant="ghost"
                                size="sm"
                                onClick={() => onRemoveItem(idx)}
                                className="h-6 w-6 p-0"
                                title="Delete (Ctrl+D)"
                                disabled={isReadOnly}
                                data-exclude-nav="true"
                            >
                                <IconTrash size={14} />
                            </Button>
                        </div>
                    </div>
                );
            })}
        </VoucherItemsTable>
        <ProductTraceDialog
            open={Boolean(traceProductId)}
            productId={traceProductId}
            onOpenChange={(open) => {
                if (!open) setTraceProductId(null);
            }}
            moneyFormatter={money}
        />
    </>
    );
});

VoucherItemsSection.displayName = 'VoucherItemsSection';
