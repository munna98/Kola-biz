import { useRef, useEffect, useState } from 'react';
import {
    Dialog,
    DialogContent,
    DialogHeader,
    DialogTitle,
    DialogDescription,
} from '@/components/ui/dialog';
import { Button } from '@/components/ui/button';
import { IconPrinter, IconBarcode } from '@tabler/icons-react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import BarcodeLabelDialog from './BarcodeLabelDialog';
import { combineRenderedBundle, RenderedTemplateItem } from '@/lib/printBundle';

interface PrintPreviewDialogProps {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    voucherId?: string;
    voucherType: string;
    templateId?: number;
    templateIds?: string[];
    title?: string;
}

interface VoucherSettings {
    enableBarcodePrinting?: boolean;
}

interface InvoiceItem {
    product_code: string;
    product_name: string;
    rate: number;
    count: number;
}

export function PrintPreviewDialog({
    open,
    onOpenChange,
    voucherId,
    voucherType,
    templateId,
    templateIds,
    title = 'Print Preview',
}: PrintPreviewDialogProps) {
    const [content, setContent] = useState<string>('');
    const [bundleItems, setBundleItems] = useState<RenderedTemplateItem[]>([]);
    const [selectedDocIndex, setSelectedDocIndex] = useState<'all' | number>('all');
    const [loading, setLoading] = useState(false);
    const [isPrinting, setIsPrinting] = useState(false);
    const [enableBarcode, setEnableBarcode] = useState(false);
    const [barcodeDialogOpen, setBarcodeDialogOpen] = useState(false);
    const [invoiceItems, setInvoiceItems] = useState<InvoiceItem[]>([]);
    const [supplierInfo, setSupplierInfo] = useState<{ code?: string; name?: string }>({});
    const frameRef = useRef<HTMLIFrameElement>(null);

    useEffect(() => {
        if (open && voucherId) {
            loadContent();
            if (voucherType === 'purchase_invoice' || voucherType === 'opening_stock') {
                loadBarcodeSettings();
                loadInvoiceItems();
            }
        }
    }, [open, voucherId, voucherType, templateId, templateIds]);

    const loadContent = async () => {
        try {
            setLoading(true);
            if (templateId) {
                const html = await invoke<string>('render_invoice', {
                    voucherId,
                    voucherType,
                    templateId: String(templateId),
                });
                setBundleItems([]);
                setSelectedDocIndex('all');
                setContent(html);
            } else {
                const bundle = await invoke<RenderedTemplateItem[]>('render_invoice_bundle', {
                    voucherId,
                    voucherType,
                    templateIds: templateIds && templateIds.length > 0 ? templateIds : null,
                });
                setBundleItems(bundle);
                setSelectedDocIndex('all');
                setContent(combineRenderedBundle(bundle));
            }
        } catch (error) {
            console.error('Failed to render preview:', error);
            toast.error('Failed to load preview');
            onOpenChange(false);
        } finally {
            setLoading(false);
        }
    };

    const loadBarcodeSettings = async () => {
        try {
            const settings = await invoke<VoucherSettings | null>('get_voucher_settings', {
                voucherType
            });
            setEnableBarcode(settings?.enableBarcodePrinting || false);
        } catch (error) {
            console.error('Failed to load barcode settings:', error);
        }
    };

    const loadInvoiceItems = async () => {
        try {
            if (voucherType === 'purchase_invoice') {
                const [items, voucher] = await Promise.all([
                    invoke<any[]>('get_purchase_invoice_items', { voucherId }),
                    invoke<any>('get_purchase_invoice', { id: voucherId }).catch(() => null),
                ]);
                setInvoiceItems(items.map((item: any) => ({
                    product_code: item.product_code,
                    product_name: item.product_name || item.description,
                    rate: item.sales_rate !== undefined && item.sales_rate !== null ? item.sales_rate : item.rate,
                    count: item.initial_quantity ? (item.initial_quantity - item.count * item.deduction_per_unit) : item.count,
                })));
                if (voucher) {
                    setSupplierInfo({ code: voucher.supplier_id, name: voucher.supplier_name });
                }
            } else if (voucherType === 'opening_stock') {
                const items = await invoke<any[]>('get_opening_stock_items', { voucherId });
                setInvoiceItems(items.map((item: any) => ({
                    product_code: item.product_code,
                    product_name: item.product_name || item.description,
                    rate: item.rate,
                    count: item.quantity,
                })));
                setSupplierInfo({});
            }
        } catch (error) {
            console.error('Failed to load invoice items:', error);
        }
    };

    const handlePrint = () => {
        if (!content || !frameRef.current) return;
        setIsPrinting(true);
        try {
            // Temporarily set document.title so browsers use it as the PDF filename
            const prevTitle = document.title;
            document.title = title;
            frameRef.current.contentWindow?.focus();
            frameRef.current.contentWindow?.print();
            // Restore after a short delay to allow the dialog to capture the title
            setTimeout(() => { document.title = prevTitle; }, 1000);
        } catch (e) {
            console.error('Print failed:', e);
            toast.error('Failed to print');
        } finally {
            setIsPrinting(false);
        }
    };

    const handlePrintLabels = () => {
        setBarcodeDialogOpen(true);
    };

    // Inject content into iframe when it loads or content changes
    useEffect(() => {
        const iframe = frameRef.current;
        if (!loading && iframe && content) {
            const doc = iframe.contentDocument || iframe.contentWindow?.document;
            if (doc) {
                doc.open();
                doc.write(content);
                doc.close();
            }
        }
    }, [content, open, loading]);

    return (
        <>
            <Dialog open={open} onOpenChange={onOpenChange}>
                <DialogContent className="max-w-[90vw] h-[90vh] flex flex-col p-0 gap-0" showCloseButton={false}>
                    <DialogHeader className="px-6 py-4 border-b shrink-0 flex flex-row items-center justify-between space-y-0">
                        <div>
                            <DialogTitle>{title}</DialogTitle>
                            <DialogDescription className="hidden">Preview of the document before printing</DialogDescription>
                        </div>
                        {bundleItems.length > 1 && (
                            <div className="flex items-center gap-1 bg-muted p-1 rounded-md">
                                <Button
                                    type="button"
                                    size="sm"
                                    variant={selectedDocIndex === 'all' ? 'default' : 'ghost'}
                                    className="h-7 px-2.5 text-xs"
                                    onClick={() => {
                                        setSelectedDocIndex('all');
                                        setContent(combineRenderedBundle(bundleItems));
                                    }}
                                >
                                    All ({bundleItems.length})
                                </Button>
                                {bundleItems.map((item, idx) => (
                                    <Button
                                        key={item.template_id}
                                        type="button"
                                        size="sm"
                                        variant={selectedDocIndex === idx ? 'default' : 'ghost'}
                                        className="h-7 px-2.5 text-xs"
                                        onClick={() => {
                                            setSelectedDocIndex(idx);
                                            setContent(item.html);
                                        }}
                                    >
                                        {item.template_name}
                                    </Button>
                                ))}
                            </div>
                        )}
                        <div className="flex items-center gap-2">
                            {enableBarcode && (voucherType === 'purchase_invoice' || voucherType === 'opening_stock') && invoiceItems.length > 0 && (
                                <Button
                                    variant="outline"
                                    size="sm"
                                    onClick={handlePrintLabels}
                                >
                                    <IconBarcode size={16} className="mr-2" />
                                    Print Labels
                                </Button>
                            )}
                            <Button
                                variant="outline"
                                size="sm"
                                onClick={() => onOpenChange(false)}
                            >
                                Close
                            </Button>
                            <Button
                                size="sm"
                                onClick={handlePrint}
                                disabled={loading || isPrinting || !content}
                            >
                                <IconPrinter size={16} className="mr-2" />
                                {isPrinting ? 'Printing...' : 'Print'}
                            </Button>
                        </div>
                    </DialogHeader>

                    <div className="flex-1 bg-muted/30 p-4 overflow-hidden relative">
                        {loading ? (
                            <div className="absolute inset-0 flex items-center justify-center">
                                <div className="animate-spin rounded-full h-8 w-8 border-b-2 border-primary"></div>
                            </div>
                        ) : (
                            <iframe
                                ref={frameRef}
                                className="w-full h-full bg-white shadow-sm rounded-md border"
                                title="Print Preview"
                            />
                        )}
                    </div>
                </DialogContent>
            </Dialog>

            <BarcodeLabelDialog
                open={barcodeDialogOpen}
                onOpenChange={setBarcodeDialogOpen}
                products={invoiceItems.map(item => ({
                    code: item.product_code,
                    name: item.product_name,
                    salesRate: item.rate,
                    quantity: item.count,
                    supplierCode: supplierInfo.code || '',
                    supplierName: supplierInfo.name || '',
                }))}
            />
        </>
    );
}
