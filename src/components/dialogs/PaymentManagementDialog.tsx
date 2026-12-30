import { useState, useEffect, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import {
    Dialog,
    DialogContent,
    DialogHeader,
    DialogTitle,
} from '@/components/ui/dialog';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Combobox } from '@/components/ui/combobox';
import {
    IconCheck,
    IconX,
    IconPlus,
    IconTrash,
    IconCurrencyRupee,
} from '@tabler/icons-react';
import { useMoney, useForexMoney } from '@/hooks/useMoney';

interface PaymentManagementDialogProps {
    mode: 'payment' | 'receipt';
    open: boolean;
    onOpenChange: (open: boolean) => void;
    onSuccess?: () => void;
    invoiceId?: string;
    serviceOrderId?: string;
    invoiceNo?: string;
    invoiceAmount?: number;
    invoiceDate?: string;
    partyName?: string;
    readOnly?: boolean;
    isCashBankParty?: boolean;
    currencySymbol?: string;
    currencyCode?: string;
}

interface Allocation {
    id: string;
    payment_voucher_id: string;
    payment_voucher_no: string;
    payment_voucher_date: string;
    allocated_amount: number;
    allocation_date: string;
    remarks: string | null;
    payment_method: string | null;
    payment_account_id: string | null; // UUID from chart_of_accounts
}

interface ServiceOrderReceipt {
    id: string;
    voucher_no: string;
    voucher_date: string;
    amount: number;
    payment_method: string | null;
    payment_account_id: string | null;
    narration: string | null;
}

interface CashBankAccount {
    id: string; // UUID from chart_of_accounts
    name: string;
}

interface PaymentLine {
    id: string;
    payment_voucher_id?: string; // Exists for existing payments
    account_id: string; // UUID matching chart_of_accounts.id
    amount: number;
    method: string;
    payment_date?: string; // Preserves original receipt date on edit
}

export default function PaymentManagementDialog({
    mode,
    open,
    onOpenChange,
    onSuccess,
    invoiceId,
    serviceOrderId,
    invoiceNo = '',
    invoiceAmount = 0,
    invoiceDate = new Date().toISOString().split('T')[0],
    partyName = '',
    readOnly = false,
    isCashBankParty = false,
    currencySymbol,
    currencyCode,
}: PaymentManagementDialogProps) {
    const isServiceOrderMode = !invoiceId && !!serviceOrderId;
    const targetId = invoiceId || serviceOrderId;
    // Data states
    const [allocations, setAllocations] = useState<Allocation[]>([]);
    const [cashBankAccounts, setCashBankAccounts] = useState<CashBankAccount[]>([]);
    const defaultMoney = useMoney();
    const forexMoney = useForexMoney(currencyCode || '', currencySymbol || '');
    const money = (currencySymbol || currencyCode) ? forexMoney : defaultMoney;

    // Loading states
    const [loadingAllocations, setLoadingAllocations] = useState(false);
    const [loading, setLoading] = useState(false);

    // Form states
    const [paymentLines, setPaymentLines] = useState<PaymentLine[]>([]);

    // Derived state
    const currentLinesTotal = paymentLines.reduce((sum, line) => sum + (line.amount || 0), 0);

    const saveButtonRef = useRef<HTMLButtonElement>(null);
    const hasInitialized = useRef(false);
    const newLineAmountInputRef = useRef<HTMLInputElement>(null);

    const paymentMethods = [
        { value: 'cash', label: 'Cash' },
        { value: 'bank', label: 'Bank Transfer' },
        { value: 'cheque', label: 'Cheque' },
        { value: 'card', label: 'Card' },
        { value: 'upi', label: 'UPI' },
    ];

    // Load cash/bank accounts
    useEffect(() => {
        if (open) {
            hasInitialized.current = false; // Reset init state on open
            loadCashBankAccounts();
            if (invoiceId) {
                if (isCashBankParty) {
                    loadCashSplits();
                } else {
                    loadAllocations();
                }
            } else if (serviceOrderId) {
                loadServiceOrderReceipts();
            }
            // Auto-focus save button for quick keyboard workflow
            setTimeout(() => {
                saveButtonRef.current?.focus();
            }, 150);
        }
    }, [open, invoiceId, serviceOrderId]);

    useEffect(() => {
        if (!open || readOnly || paymentLines.length === 0) {
            return;
        }

        const hasExistingSavedPayments = paymentLines.some(line => line.payment_voucher_id);
        const hasSingleEmptyNewLine =
            paymentLines.length === 1 &&
            !paymentLines[0].payment_voucher_id &&
            paymentLines[0].amount === 0;

        if (hasExistingSavedPayments || !hasSingleEmptyNewLine) {
            return;
        }

        const timeoutId = window.setTimeout(() => {
            newLineAmountInputRef.current?.focus();
            newLineAmountInputRef.current?.select();
        }, 0);

        return () => window.clearTimeout(timeoutId);
    }, [open, readOnly, paymentLines]);

    const loadCashBankAccounts = async () => {
        try {
            const accounts = await invoke<CashBankAccount[]>('get_cash_bank_accounts');
            setCashBankAccounts(accounts);

            // Logic to add default line will be handled after allocations load
            // or if we know there are no alloctions yet.
            // But safely, let's only add if lines are empty.
        } catch (error) {
            console.error('Failed to load accounts:', error);
            toast.error('Failed to load cash/bank accounts');
        }
    };

    const loadAllocations = async () => {
        try {
            setLoadingAllocations(true);
            const data = await invoke<Allocation[]>('get_invoice_allocations_with_details', {
                invoiceVoucherId: invoiceId,
            });
            setAllocations(data);

            // Convert allocations to payment lines for editing
            const existingLines: PaymentLine[] = data.map(alloc => ({
                id: `existing-${alloc.id}`,
                payment_voucher_id: alloc.payment_voucher_id,
                account_id: alloc.payment_account_id || '', // UUID string
                amount: alloc.allocated_amount,
                method: alloc.payment_method || 'cash',
                payment_date: alloc.payment_voucher_date,
            }));

            // Only update payment lines if we haven't modified them yet (on initial load)
            setPaymentLines(prev => {
                // If we already have user-added info, maybe we shouldn't overwrite?
                // For now, simplicity: overwrite on load.
                // But we need to check if there are any *new* lines added automatically?
                // Actually, let's just use existing lines. If none, then check logic for new line.

                if (existingLines.length > 0) {
                    return existingLines;
                }

                // If no existing payments, logic in loadCashBankAccounts handles adding default line
                return prev;
            });

        } catch (error) {
            console.error('Failed to load allocations:', error);
            toast.error('Failed to load existing payments');
        } finally {
            setLoadingAllocations(false);
        }
    };

    const loadServiceOrderReceipts = async () => {
        if (!serviceOrderId) return;
        try {
            setLoadingAllocations(true);
            const data = await invoke<ServiceOrderReceipt[]>('get_service_order_receipts', {
                orderId: serviceOrderId,
            });
            const mappedAllocs: Allocation[] = (data || []).map(r => ({
                id: r.id,
                payment_voucher_id: r.id,
                payment_voucher_no: r.voucher_no,
                payment_voucher_date: r.voucher_date,
                allocated_amount: r.amount,
                allocation_date: r.voucher_date,
                remarks: r.narration,
                payment_method: r.payment_method,
                payment_account_id: r.payment_account_id,
            }));
            setAllocations(mappedAllocs);

            const existingLines: PaymentLine[] = mappedAllocs.map(alloc => ({
                id: `existing-${alloc.id}`,
                payment_voucher_id: alloc.payment_voucher_id,
                account_id: alloc.payment_account_id || '',
                amount: alloc.allocated_amount,
                method: alloc.payment_method || 'cash',
                payment_date: alloc.payment_voucher_date,
            }));

            setPaymentLines(prev => (existingLines.length > 0 ? existingLines : prev));
        } catch (error) {
            console.error('Failed to load service order receipts:', error);
            toast.error('Failed to load existing receipts');
        } finally {
            setLoadingAllocations(false);
        }
    };

    // Load existing cash/bank splits from invoice journal entries (for cash party invoices)
    const loadCashSplits = async () => {
        try {
            setLoadingAllocations(true);
            const splits = await invoke<{ id: string; account_id: string; amount: number; method: string }[]>(
                'get_cash_invoice_splits', { invoiceId: invoiceId }
            );
            if (splits.length > 0) {
                const lines: PaymentLine[] = splits.map(s => ({
                    id: s.id,
                    account_id: s.account_id,
                    amount: s.amount,
                    method: s.method,
                }));
                setPaymentLines(lines);
                hasInitialized.current = true;
            }
            // If no splits found, the default line effect will handle it
        } catch (error) {
            console.error('Failed to load cash splits:', error);
        } finally {
            setLoadingAllocations(false);
        }
    };

    // Effect to add default line if everything loaded and empty
    // Only run this ONCE after loading is done and we have no lines
    useEffect(() => {
        if (!loadingAllocations && cashBankAccounts.length > 0 && targetId && !hasInitialized.current) {
            const cashAccount = cashBankAccounts.find(a => a.name.toLowerCase().includes('cash')) || cashBankAccounts[0];
            const existingSum = paymentLines.filter(l => l.payment_voucher_id).reduce((sum, l) => sum + (l.amount || 0), 0);
            const remaining = Math.max(0, invoiceAmount - existingSum);

            if (paymentLines.length === 0) {
                const newLine: PaymentLine = {
                    id: `line-${Date.now()}-${Math.random()}`,
                    account_id: cashAccount.id,
                    amount: 0, // Leave empty — user must type amount manually
                    method: 'cash',
                };
                setPaymentLines([newLine]);
            } else if (remaining > 0.01 && !paymentLines.some(l => !l.payment_voucher_id)) {
                const newLine: PaymentLine = {
                    id: `line-${Date.now()}-${Math.random()}`,
                    account_id: cashAccount.id,
                    amount: 0, // Leave empty — user must type amount manually
                    method: 'cash',
                };
                setPaymentLines(prev => [...prev, newLine]);
            }
            hasInitialized.current = true;
        }
    }, [loadingAllocations, cashBankAccounts, targetId, invoiceAmount, paymentLines]);

    const addPaymentLine = () => {
        const cashAccount = cashBankAccounts.find(a => a.name.toLowerCase().includes('cash')) || cashBankAccounts[0];
        const newLine: PaymentLine = {
            id: `line-${Date.now()}-${Math.random()}`,
            account_id: cashAccount?.id || '',
            amount: 0,
            method: 'cash',
        };
        setPaymentLines([...paymentLines, newLine]);
    };

    const removePaymentLine = (id: string) => {
        // Allow removing any line during editing
        setPaymentLines(paymentLines.filter(line => line.id !== id));
    };

    const updatePaymentLine = (id: string, field: keyof PaymentLine, value: any) => {
        setPaymentLines(paymentLines.map(line =>
            line.id === id ? { ...line, [field]: value } : line
        ));
    };

    const getSuggestedAmountForLine = (lineId: string) => {
        const otherLinesTotal = paymentLines
            .filter(line => line.id !== lineId)
            .reduce((sum, line) => sum + (line.amount || 0), 0);

        return Math.max(invoiceAmount - otherLinesTotal, 0);
    };

    // Number formatting helpers (same as use-dialog hook)
    const parseNumber = (value: string): number => {
        return value === '' ? 0 : parseFloat(value);
    };

    const formatNumber = (value: number | undefined | null): string => {
        return !value ? '' : value.toString();
    };

    const handleSave = async (e: React.FormEvent) => {
        e.preventDefault();

        if (isCashBankParty) {
            return handleSaveCashSplits();
        }

        const validLines = paymentLines.filter(line => line.amount > 0);

        // Find deleted allocations
        // Any allocation in `allocations` that is NOT in `validLines` (by checking payment_voucher_id)
        // This includes allocations for lines that were removed OR had amount set to 0
        const currentPaymentVoucherIds = new Set(
            validLines.map(l => l.payment_voucher_id).filter(id => id !== undefined)
        );

        const deletedAllocations = allocations.filter(
            a => !currentPaymentVoucherIds.has(a.payment_voucher_id)
        );

        if (paymentLines.length > 0) {
            // If we have lines, but none are valid (e.g. all 0), effectively we are clearing payments.
            // We allow this execution path to proceed (it will delete removed allocations and add nothing).
        }

        try {
            setLoading(true);

            if (isServiceOrderMode && serviceOrderId) {
                // 1. Delete removed advance receipts
                for (const alloc of deletedAllocations) {
                    await invoke('delete_service_order_receipt', {
                        orderId: serviceOrderId,
                        receiptId: alloc.payment_voucher_id,
                    });
                }

                // 2. Process current lines (Create or Update)
                for (const line of validLines) {
                    if (line.payment_voucher_id) {
                        await invoke('update_service_order_receipt', {
                            payload: {
                                order_id: serviceOrderId,
                                receipt_id: line.payment_voucher_id,
                                amount: line.amount,
                                cash_bank_account_id: line.account_id,
                                payment_date: line.payment_date || invoiceDate,
                                payment_method: line.method,
                                narration: null,
                            },
                        });
                    } else {
                        await invoke('record_service_advance', {
                            payload: {
                                order_id: serviceOrderId,
                                amount: line.amount,
                                cash_bank_account_id: line.account_id,
                                payment_date: invoiceDate,
                                payment_method: line.method,
                                narration: null,
                                user_id: null,
                            },
                        });
                    }
                }

                toast.success('Receipts updated successfully');
                if (onSuccess) onSuccess();
                handleClose();
                return;
            }

            // 1. Delete removed allocations
            for (const alloc of deletedAllocations) {
                await invoke('delete_allocation', { id: alloc.id });
            }

            // 2. Process current lines (Create or Update)
            for (const line of validLines) {
                const account = cashBankAccounts.find(a => a.id === line.account_id);
                const autoRemarks = `Payment for ${invoiceNo} via ${account?.name || 'Account'}`;

                if (line.payment_voucher_id) {
                    // Update existing
                    await invoke('update_quick_payment', {
                        payment: {
                            payment_voucher_id: line.payment_voucher_id,
                            invoice_id: invoiceId,
                            amount: line.amount,
                            payment_account_id: line.account_id, // Already a UUID string
                            payment_date: line.payment_date || invoiceDate,
                            payment_method: line.method,
                            remarks: autoRemarks,
                        }
                    });
                } else {
                    // Create new
                    await invoke('create_quick_payment', {
                        payment: {
                            invoice_id: invoiceId,
                            amount: line.amount,
                            payment_account_id: line.account_id, // Already a UUID string
                            payment_date: invoiceDate,
                            payment_method: line.method,
                            reference: null,
                            remarks: autoRemarks,
                        },
                    });
                }
            }

            toast.success('Payments updated successfully');
            if (onSuccess) onSuccess();
            handleClose();
        } catch (error) {
            console.error('Failed to save payments:', error);
            toast.error(typeof error === 'string' ? error : 'Failed to save payments');
        } finally {
            setLoading(false);
        }
    };

    // Save handler for Cash/Bank party invoices — adjusts journal entries directly
    const handleSaveCashSplits = async () => {
        const validLines = paymentLines.filter(line => line.amount > 0);

        if (validLines.length === 0) {
            toast.error('At least one payment line is required');
            return;
        }

        // Total must match invoice amount
        const totalSplit = validLines.reduce((sum, l) => sum + l.amount, 0);
        if (Math.abs(totalSplit - invoiceAmount) > 0.01) {
            toast.error(`Split total (${totalSplit.toFixed(2)}) must equal invoice amount (${invoiceAmount.toFixed(2)})`);
            return;
        }

        try {
            setLoading(true);
            await invoke('adjust_cash_invoice_splits', {
                invoiceId: invoiceId,
                splits: validLines.map(l => ({
                    id: l.id,
                    account_id: l.account_id,
                    amount: l.amount,
                    method: l.method,
                })),
            });
            toast.success('Payment split saved');
            if (onSuccess) onSuccess();
            handleClose();
        } catch (error) {
            console.error('Failed to save cash splits:', error);
            toast.error(typeof error === 'string' ? error : 'Failed to save payment split');
        } finally {
            setLoading(false);
        }
    };

    const handleClose = () => {
        setPaymentLines([]);
        setAllocations([]);
        onOpenChange(false);
    };

    const remainingAmount = Math.max(invoiceAmount - currentLinesTotal, 0);

    return (
        <>
            <Dialog open={open} onOpenChange={handleClose}>
                <DialogContent className="max-w-4xl max-h-[90vh] overflow-y-auto">
                    <DialogHeader>
                        <DialogTitle>
                            {readOnly ? `View ${mode === 'payment' ? 'Payments' : 'Receipts'}` : `Manage ${mode === 'payment' ? 'Payments' : 'Receipts'}`} - {invoiceNo}
                        </DialogTitle>
                        <div className="text-sm space-y-1">
                            <div className="text-muted-foreground">
                                {partyName} • {isServiceOrderMode ? 'Order Amount' : 'Invoice Amount'}: {money(invoiceAmount)}
                            </div>
                            {remainingAmount !== invoiceAmount && (
                                <div className="flex items-center gap-2">
                                    <span className="text-muted-foreground">Remaining Balance:</span>
                                    <span className="font-semibold text-orange-600">{money(remainingAmount)}</span>
                                </div>
                            )}
                        </div>
                    </DialogHeader>

                    <form onSubmit={handleSave} className="space-y-6">
                        {/* Existing Allocations Section - REMOVED, now part of paymentLines */}

                        <div className="bg-card border rounded-lg overflow-hidden">
                            <div className="bg-muted/50 border-b px-3 py-2 flex items-center justify-between">
                                <h3 className="text-sm font-medium">
                                    {readOnly ? 'Payments List' : (mode === 'payment' ? 'Manage Payments' : 'Manage Receipts')}
                                </h3>
                                {remainingAmount > 0 && (
                                    <div className="text-xs font-medium">
                                        Remaining: <span className="text-orange-600">{money(remainingAmount)}</span>
                                    </div>
                                )}
                            </div>

                            <div className="p-3 space-y-4">
                                {/* Header Row */}
                                <div className="grid grid-cols-12 gap-2 text-xs font-medium text-muted-foreground px-1">
                                    <div className="col-span-3">Cash/Bank Account</div>
                                    <div className="col-span-4">Amount</div>
                                    <div className="col-span-4">Method</div>
                                    <div className="w-8"></div>
                                </div>

                                {/* Payment Lines */}
                                {paymentLines.map((line) => (
                                    <div key={line.id} className="grid grid-cols-12 gap-2 items-start">
                                        <div className="col-span-3">
                                            {readOnly ? (
                                                <div className="text-sm py-1.5 px-2 bg-muted/50 rounded border">
                                                    {cashBankAccounts.find(a => a.id === line.account_id)?.name || 'Unknown'}
                                                </div>
                                            ) : (
                                                <Combobox
                                                    options={cashBankAccounts.map(acc => ({
                                                        value: acc.id,
                                                        label: acc.name,
                                                    }))}
                                                    value={line.account_id}
                                                    onChange={(value) => updatePaymentLine(line.id, 'account_id', value)}
                                                    placeholder="Select account"
                                                    searchPlaceholder="Search..."
                                                />
                                            )}
                                        </div>
                                        <div className="col-span-4 relative">
                                            <Input
                                                ref={!readOnly && !line.payment_voucher_id ? newLineAmountInputRef : undefined}
                                                type="number"
                                                value={formatNumber(line.amount)}
                                                onChange={(e) => updatePaymentLine(line.id, 'amount', parseNumber(e.target.value))}
                                                placeholder="0.00"
                                                className="h-8 text-sm font-mono pr-16"
                                                step="0.01"
                                                readOnly={readOnly}
                                            />
                                            {!readOnly && (
                                                <>
                                                    <Button
                                                        type="button"
                                                        variant="ghost"
                                                        size="sm"
                                                        onClick={() => updatePaymentLine(line.id, 'amount', getSuggestedAmountForLine(line.id))}
                                                        className="absolute right-8 top-0 h-8 w-8 p-0"
                                                        title={`Use remaining amount (${getSuggestedAmountForLine(line.id).toFixed(2)})`}
                                                    >
                                                        <IconCurrencyRupee size={14} />
                                                    </Button>
                                                    {line.amount > 0 && (
                                                        <Button
                                                            type="button"
                                                            variant="ghost"
                                                            size="sm"
                                                            onClick={() => updatePaymentLine(line.id, 'amount', 0)}
                                                            className="absolute right-0 top-0 h-8 w-8 p-0"
                                                            title="Clear amount"
                                                        >
                                                            <IconX size={14} />
                                                        </Button>
                                                    )}
                                                </>
                                            )}
                                        </div>
                                        <div className="col-span-4">
                                            {readOnly ? (
                                                <div className="text-sm py-1.5 px-2 bg-muted/50 rounded border capitalize">
                                                    {line.method}
                                                </div>
                                            ) : (
                                                <Combobox
                                                    options={paymentMethods}
                                                    value={line.method}
                                                    onChange={(value) => updatePaymentLine(line.id, 'method', value)}
                                                    placeholder="Method"
                                                />
                                            )}
                                        </div>
                                        {!readOnly && (
                                            <div className="flex justify-end">
                                                <Button
                                                    type="button"
                                                    variant="ghost"
                                                    size="sm"
                                                    onClick={() => removePaymentLine(line.id)}
                                                    className="h-8 w-8 p-0"
                                                >
                                                    <IconTrash size={14} />
                                                </Button>
                                            </div>
                                        )}
                                    </div>
                                ))}

                                {/* Add Line Button - only in edit mode */}
                                {!readOnly && (
                                    <Button
                                        type="button"
                                        variant="outline"
                                        size="sm"
                                        onClick={addPaymentLine}
                                        className="w-full mt-2"
                                    >
                                        <IconPlus size={14} className="mr-1" />
                                        Add Line
                                    </Button>
                                )}

                                {/* Total - show total payments now */}
                                <div className="border-t pt-2 mt-2 flex justify-between text-sm font-medium">
                                    <span>{mode === 'payment' ? 'Total Payments:' : 'Total Receipts:'}</span>
                                    <span className="font-mono">
                                        {money(paymentLines.reduce((sum, line) => sum + (line.amount || 0), 0))}
                                    </span>
                                </div>
                            </div>
                        </div>


                        {/* Actions */}
                        <div className="flex justify-end gap-2">
                            <Button type="button" variant="outline" onClick={handleClose}>
                                <IconX size={16} />
                                {readOnly ? 'Close' : 'Cancel'}
                            </Button>
                            {!readOnly && (
                                <Button
                                    ref={saveButtonRef}
                                    type="submit"
                                    disabled={loading}
                                >
                                    <IconCheck size={16} />
                                    {loading ? 'Updating...' : mode === 'payment' ? 'Update Payments' : 'Update Receipts'}
                                </Button>
                            )}
                        </div>
                    </form>
                </DialogContent>
            </Dialog>
        </>
    );
}
