import React from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Combobox } from '@/components/ui/combobox';
import { IconTrash, IconReceipt2 } from '@tabler/icons-react';
import { VoucherItemsTable } from '@/components/voucher/VoucherItemsTable';
import { useVoucherRowNavigation } from '@/hooks/useVoucherRowNavigation';
import type { Product } from '@/lib/tauri';
import { buildProductComboboxOption, getProductComboboxHeaderColumns, getProductComboboxWidthClass, type ProductComboboxDisplaySettings, DEFAULT_COMBOBOX_DISPLAY_SETTINGS, type ProductComboboxColumnWidths, DEFAULT_COMBOBOX_COLUMN_WIDTHS } from '@/lib/combobox-helpers';

interface LedgerAccount {
    id: number | string;
    account_name: string;
    account_code?: string;
    address_line_1?: string;
    phone?: string;
}

export interface VoucherLedgerSectionProps {
    items: any[];
    ledgers: LedgerAccount[];
    isReadOnly: boolean;
    onAddItem: () => void;
    onRemoveItem: (index: number) => void;
    onUpdateItem: (index: number, field: string, value: any) => void;
    onAllocations?: (index: number) => void;
    header?: React.ReactNode;
    addItemLabel?: string;
    disableAdd?: boolean;
    rowBalances?: Record<number, number>;
    onFocusRow?: (index: number) => void;
    footerRightContent?: React.ReactNode;
    onCreateLedger?: (name: string, index: number) => void;
    onSectionExit?: () => void;
    /** When true, a Product column is rendered on each line for cost tracking */
    showProductSelect?: boolean;
    /** Active products list for the product combobox */
    products?: Product[];
    /** Optional custom header label for Amount column (e.g., "Amount ($)") */
    amountHeaderLabel?: string;
}

export function VoucherLedgerSection({
    items,
    ledgers,
    isReadOnly,
    onAddItem,
    onRemoveItem,
    onUpdateItem,
    onAllocations,
    header,
    addItemLabel,
    disableAdd,
    onFocusRow,
    footerRightContent,
    onCreateLedger,
    onSectionExit,
    showProductSelect = false,
    products = [],
    amountHeaderLabel,
}: VoucherLedgerSectionProps) {

    // Internal row navigation handling
    const { handleRowKeyDown } = useVoucherRowNavigation({
        onRemoveItem,
        onAddItem
    });

    const [comboboxDisplaySettings, setComboboxDisplaySettings] = React.useState<ProductComboboxDisplaySettings>(DEFAULT_COMBOBOX_DISPLAY_SETTINGS);
    const [columnWidths, setColumnWidths] = React.useState<ProductComboboxColumnWidths>(DEFAULT_COMBOBOX_COLUMN_WIDTHS);
    const [groups, setGroups] = React.useState<any[]>([]);
    const [brands, setBrands] = React.useState<any[]>([]);
    const [stockMap, setStockMap] = React.useState<Record<string, number>>({});

    React.useEffect(() => {
        if (!showProductSelect) return;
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
    }, [showProductSelect]);

    React.useEffect(() => {
        if (showProductSelect && comboboxDisplaySettings.show_stock) {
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
    }, [showProductSelect, comboboxDisplaySettings.show_stock]);

    const ledgerOptions = React.useMemo(() => {
        return [...ledgers]
            .sort((a, b) => (a.account_name || '').localeCompare(b.account_name || ''))
            .map((l) => {
                const keywords = [
                    l.account_code,
                    l.phone,
                    l.phone ? l.phone.replace(/\D/g, '') : undefined,
                ].filter(Boolean) as string[];
                return {
                    value: l.account_name,
                    label: l.account_name,
                    subLabel: [l.phone, l.address_line_1].filter(Boolean).join(' • ') || undefined,
                    searchString: `${l.account_name} ${l.phone || ''} ${l.address_line_1 || ''}`.trim(),
                    keywords: keywords.length > 0 ? keywords : undefined,
                };
            });
    }, [ledgers]);

    const gridStyle = {
        gridTemplateColumns: showProductSelect
            ? '24px 4fr 3fr 2fr 4fr 32px'
            : '24px 5fr 2fr 4fr 32px',
        display: 'grid',
        gap: '0.5rem',
        alignItems: 'center'
    };

    const defaultHeader = (
        <div style={gridStyle} className="px-3 py-0.5 text-xs font-medium text-muted-foreground border-b bg-muted/20">
            <div className="text-center">#</div>
            <div className="flex justify-between items-center px-1">
                <span>Account/Ledger</span>
            </div>
            {showProductSelect && <div className="px-1">Product</div>}
            <div className="text-right px-1">{amountHeaderLabel || 'Amount'}</div>
            <div className="px-1">Remarks</div>
            <div className="w-8"></div>
        </div>
    );

    return (
        <VoucherItemsTable
            header={header || defaultHeader}
            onAddItem={onAddItem}
            addItemLabel={addItemLabel}
            disableAdd={disableAdd ?? isReadOnly}
            footerRightContent={footerRightContent}
        >
            {items.map((item, index) => (
                <div
                    key={item.id || index}
                    data-row-index={index}
                    style={gridStyle}
                    className="group px-3 py-0.5 items-center hover:bg-muted/30 focus-within:bg-muted/50 border-b last:border-0"
                    onKeyDown={(e) => handleRowKeyDown(e, index)}
                >
                    {/* Serial Number */}
                    <div className="h-7 text-xs w-full flex items-center justify-center font-medium text-muted-foreground/70 cursor-default select-none pr-1">
                        {index + 1}
                    </div>

                    {/* Ledger Selection */}
                    <div className="flex gap-1 items-center" onFocus={() => onFocusRow?.(index)}>
                        <Combobox
                            value={item.description}
                            popoverClassName="w-[460px]"
                            options={ledgerOptions}
                            onChange={(val) => onUpdateItem(index, 'description', val)}
                            placeholder="Select Ledger"
                            searchPlaceholder="Search ledgers..."
                            disabled={isReadOnly}
                            onCreate={onCreateLedger ? (val) => onCreateLedger(val, index) : undefined}
                            onActionClick={onCreateLedger ? () => onCreateLedger('', index) : undefined}
                            className="flex-1"
                            onEmptyEnter={() => {
                                if (index > 0) {
                                    onRemoveItem(index);
                                    onSectionExit?.();
                                }
                            }}
                            onAfterSelect={() => {
                                // Radix restores focus to the Ledger trigger (skipOpen=true prevents
                                // it from reopening). RAF fires after all Radix cleanup and moves
                                // focus to the next element in the row (Product or Amount).
                                const row = document.querySelector(`[data-row-index="${index}"]`);
                                const rowInputs = Array.from(
                                    row?.querySelectorAll('input:not([disabled]):not([data-exclude-nav="true"]), button:not([disabled]):not([data-exclude-nav="true"])') ?? []
                                ) as HTMLElement[];
                                const nextInput = rowInputs[1]; // Ledger is [0], next is [1]
                                requestAnimationFrame(() => {
                                    nextInput?.focus();
                                    if (nextInput instanceof HTMLInputElement) nextInput.select();
                                });
                            }}
                        />
                    </div>

                    {/* Product Selection (conditional) */}
                    {showProductSelect && (
                        <div>
                            <Combobox
                                headerColumns={getProductComboboxHeaderColumns(comboboxDisplaySettings, columnWidths)}
                                popoverClassName={getProductComboboxWidthClass(comboboxDisplaySettings, columnWidths)}
                                value={item.product_id || ''}
                                options={[
                                    { value: '', label: '— Clear —' },
                                    ...products.map(p => buildProductComboboxOption({
                                        product: p as any,
                                        groups,
                                        brands,
                                        displaySettings: comboboxDisplaySettings,
                                        stockMap,
                                    }))
                                ]}
                                onChange={(val) => onUpdateItem(index, 'product_id', val === '' ? undefined : val)}
                                onAfterSelect={() => {
                                    // Radix restores focus to the product trigger (skipOpen=true
                                    // prevents it from reopening). RAF fires after all Radix
                                    // cleanup is done and moves focus forward to Amount.
                                    const row = document.querySelector(`[data-row-index="${index}"]`);
                                    const amountInput = row?.querySelector('input[type="number"]') as HTMLInputElement | null;
                                    requestAnimationFrame(() => {
                                        amountInput?.focus();
                                        amountInput?.select();
                                    });
                                }}
                                placeholder="Link product..."
                                searchPlaceholder="Search products..."
                                disabled={isReadOnly}
                                onKeyDown={(e) => handleRowKeyDown(e as React.KeyboardEvent<HTMLDivElement>, index)}
                            />
                        </div>
                    )}

                    {/* Amount */}
                    <div className="flex items-start gap-1">
                        <Input
                            type="number"
                            value={item.amount || ''}
                            onChange={(e) => onUpdateItem(index, 'amount', parseFloat(e.target.value) || 0)}
                            onFocus={() => onFocusRow?.(index)}
                            className="h-7 text-xs text-right font-mono"
                            placeholder="0.00"
                            step="0.01"
                            disabled={isReadOnly}
                        />
                        {onAllocations && (
                            <Button
                                type="button"
                                variant="ghost"
                                size="sm"
                                className={`h-7 w-7 p-0 ${(item.allocations?.length || 0) > 0 ? 'text-blue-600 bg-blue-50' : 'text-muted-foreground'}`}
                                title="Billwise Allocation"
                                onClick={() => onAllocations(index)}
                                disabled={!item.description || isReadOnly}
                            >
                                <IconReceipt2 size={14} />
                            </Button>
                        )}
                    </div>

                    {/* Remarks */}
                    <div>
                        <Input
                            value={item.remarks || ''}
                            onChange={(e) => onUpdateItem(index, 'remarks', e.target.value)}
                            className="h-7 text-xs"
                            placeholder="Remarks..."
                            disabled={isReadOnly}
                        />
                    </div>

                    {/* Delete */}
                    <div className="flex justify-end opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 transition-opacity">
                        <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            onClick={() => onRemoveItem(index)}
                            className="h-6 w-6 p-0"
                            title="Delete (Ctrl+D)"
                            disabled={isReadOnly}
                            data-exclude-nav="true"
                        >
                            <IconTrash size={14} />
                        </Button>
                    </div>
                </div>
            ))}
        </VoucherItemsTable>
    );
}
