import { useState, useEffect } from 'react';
import { useSelector } from 'react-redux';
import { RootState } from '@/store';
import { useAppNavigation } from '@/hooks/useAppNavigation';
import { invoke } from '@tauri-apps/api/core';
import * as XLSX from 'xlsx';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Card, CardContent } from '@/components/ui/card';
import {
    Select,
    SelectContent,
    SelectItem,
    SelectTrigger,
    SelectValue,
} from '@/components/ui/select';
import {
    IconDownload,
    IconPrinter,
    IconRefresh,
    IconChevronDown,
    IconChevronRight,
    IconSearch,
    IconX,
} from '@tabler/icons-react';
import { toast } from 'sonner';
import { formatDate } from '@/lib/utils';
import { useMoney } from '@/hooks/useMoney';
import { useSyncRefresh } from '@/hooks/useSyncRefresh';

interface StockSummary {
    product_id: string;
    product_code: string;
    product_name: string;
    group_name: string | null;
    unit_symbol: string;
    current_stock: number;
    average_rate: number;
    sales_rate: number;
    stock_value: number;
    last_purchase_date: string | null;
    last_sale_date: string | null;
}

interface StockMovement {
    voucher_id: string;
    date: string;
    voucher_no: string;
    voucher_type: string;
    movement_type: string;
    quantity: number;
    rate: number;
    amount: number;
    balance: number;
    party_name: string | null;
}

interface ProductGroup {
    id: number;
    name: string;
}

export default function StockReportPage() {
    const { navigateTo } = useAppNavigation();
    const activeSectionParams = useSelector((state: RootState) => state.app.activeSectionParams);
    const companyProfile = useSelector((state: RootState) => state.companyProfile.profile);
    const [stockData, setStockData] = useState<StockSummary[]>([]);
    const [productGroups, setProductGroups] = useState<ProductGroup[]>([]);
    const [loading, setLoading] = useState(false);
    const [asOnDate, setAsOnDate] = useState(new Date().toISOString().split('T')[0]);
    const [selectedGroup, setSelectedGroup] = useState<string>('all');
    const [stockFilter, setStockFilter] = useState<'all' | 'positive' | 'negative' | 'zero'>('all');
    const [searchQuery, setSearchQuery] = useState('');
    const [showSalesRate, setShowSalesRate] = useState(false);
    const [expandedProduct, setExpandedProduct] = useState<string | null>(null);
    const [movements, setMovements] = useState<StockMovement[]>([]);
    const [movementsLoading, setMovementsLoading] = useState(false);
    const money = useMoney();

    useEffect(() => {
        loadProductGroups();
        loadReport();
    }, []);

    useEffect(() => {
        if (activeSectionParams?.productId) {
            setExpandedProduct(activeSectionParams.productId);
            loadMovements(activeSectionParams.productId);
        }
    }, [activeSectionParams?.productId]);

    const loadProductGroups = async () => {
        try {
            const groups = await invoke<ProductGroup[]>('get_product_groups');
            setProductGroups(groups);
        } catch (error) {
            console.error('Failed to load product groups:', error);
        }
    };

    const fetchReport = async (silent = false) => {
        try {
            if (!silent) setLoading(true);
            const groupId = selectedGroup === 'all' ? null : selectedGroup;
            const data = await invoke<StockSummary[]>('get_stock_report', {
                groupId,
                asOnDate,
            });
            setStockData(data);
        } catch (error) {
            if (!silent) toast.error('Failed to load stock report');
            console.error(error);
        } finally {
            if (!silent) setLoading(false);
        }
    };

    const loadReport = () => fetchReport(false);

    useSyncRefresh({
        onAnyChange: () => {
            loadProductGroups();
            fetchReport(true);
        },
    });

    const loadMovements = async (productId: string) => {
        try {
            setMovementsLoading(true);
            const data = await invoke<StockMovement[]>('get_stock_movements', {
                productId,
                fromDate: null,
                toDate: asOnDate,
            });
            setMovements(data);
        } catch (error) {
            toast.error('Failed to load stock movements');
            console.error(error);
        } finally {
            setMovementsLoading(false);
        }
    };

    const handleProductClick = (productId: string) => {
        if (expandedProduct === productId) {
            setExpandedProduct(null);
        } else {
            setExpandedProduct(productId);
            loadMovements(productId);
        }
    };

    const handleVoucherClick = (id: string, type: string) => {
        let section = '';
        switch (type) {
            case 'sales_invoice':
                section = 'sales';
                break;
            case 'sales_return':
                section = 'sales_return';
                break;
            case 'purchase_invoice':
                section = 'purchase';
                break;
            case 'purchase_return':
                section = 'purchase_return';
                break;
            case 'payment':
                section = 'payments';
                break;
            case 'receipt':
                section = 'receipts';
                break;
            case 'journal':
                section = 'journal';
                break;
            case 'opening_balance':
                section = 'opening';
                break;
            case 'opening_stock':
                section = 'opening_stock';
                break;
            case 'stock_journal':
                section = 'stock_journal';
                break;
            case 'delivery_note':
                section = 'delivery_note';
                break;
            case 'sales_quotation':
            case 'quotation':
                section = 'sales_quotation';
                break;
            default:
                toast.error(`Unknown voucher type: ${type}`);
                return;
        }

        navigateTo(section, { voucherId: id });
    };

    const handlePrint = async () => {
        if (filteredStockData.length === 0) {
            toast.error('No data to print');
            return;
        }

        try {
            const timestamp = new Date().toISOString().split('T')[0];
            const fileName = `StockReport_${asOnDate}_${timestamp}.pdf`;
            const downloadsPath = await invoke<string>('get_downloads_path');
            const filePath = `${downloadsPath}/${fileName}`;

            const pdfData = {
                company_name: companyProfile?.company_name || 'Company',
                as_on_date: asOnDate,
                currency_symbol: companyProfile?.base_currency_symbol || '',
                total_products: totalProducts,
                total_qty: totalQty,
                total_value: totalValue,
                show_sales_rate: showSalesRate,
                items: filteredStockData.map(s => ({
                    product_code: s.product_code,
                    product_name: s.product_name,
                    group_name: s.group_name || '',
                    unit_symbol: s.unit_symbol,
                    current_stock: s.current_stock,
                    average_rate: s.average_rate,
                    sales_rate: s.sales_rate,
                    stock_value: s.stock_value,
                    last_purchase_date: s.last_purchase_date || '',
                    last_sale_date: s.last_sale_date || '',
                })),
            };

            await invoke('generate_stock_report_pdf', {
                data: pdfData,
                filePath,
            });

            toast.success(`PDF saved to: ${filePath}`);
        } catch (error) {
            toast.error('Failed to generate PDF');
            console.error(error);
        }
    };

    const handleExport = () => {
        if (filteredStockData.length === 0) {
            toast.error('No stock data to export');
            return;
        }

        try {
            const companyName = companyProfile?.company_name || 'Company';
            const currencyCode = companyProfile?.base_currency || 'INR';

            const rows: any[][] = [];

            // Title & Header info
            rows.push([`${companyName} - STOCK REPORT`]);
            rows.push([`As On: ${formatDate(asOnDate)}`]);
            rows.push([]);

            // Column Headers
            rows.push([
                'Code',
                'Product Name',
                'Group',
                'Unit',
                'Stock Qty',
                `Avg Rate (${currencyCode})`,
                ...(showSalesRate ? [`Sales Rate (${currencyCode})`] : []),
                `Stock Value (${currencyCode})`,
                'Last Purchase',
                'Last Sale',
            ]);

            // Data Rows
            for (const item of filteredStockData) {
                rows.push([
                    item.product_code,
                    item.product_name,
                    item.group_name || '-',
                    item.unit_symbol,
                    item.current_stock,
                    item.average_rate,
                    ...(showSalesRate ? [item.sales_rate] : []),
                    item.stock_value,
                    item.last_purchase_date ? formatDate(item.last_purchase_date) : '-',
                    item.last_sale_date ? formatDate(item.last_sale_date) : '-',
                ]);
            }

            // Totals row
            rows.push([
                `TOTAL (${totalProducts} items)`, '', '', '',
                totalQty,
                '',
                ...(showSalesRate ? [''] : []),
                totalValue,
                '', '',
            ]);

            const ws = XLSX.utils.aoa_to_sheet(rows);
            ws['!cols'] = [
                { wch: 14 }, // Code
                { wch: 32 }, // Product Name
                { wch: 20 }, // Group
                { wch: 8  }, // Unit
                { wch: 12 }, // Stock Qty
                { wch: 18 }, // Avg Rate
                ...(showSalesRate ? [{ wch: 18 }] : []), // Sales Rate
                { wch: 18 }, // Stock Value
                { wch: 16 }, // Last Purchase
                { wch: 14 }, // Last Sale
            ];

            const wb = XLSX.utils.book_new();
            XLSX.utils.book_append_sheet(wb, ws, 'Stock Report');

            const timestamp = new Date().toISOString().split('T')[0];
            const fileName = `StockReport_${asOnDate}_${timestamp}.xlsx`;
            XLSX.writeFile(wb, fileName);

            toast.success(`Stock Report exported as ${fileName}`);
        } catch (err) {
            console.error('Export error:', err);
            toast.error('Failed to export Stock Report to Excel');
        }
    };

    // Filter stock data based on stock status and search query
    const filteredStockData = stockData.filter((item) => {
        // Stock Status Filter
        if (stockFilter === 'positive' && item.current_stock <= 0) return false;
        if (stockFilter === 'negative' && item.current_stock >= 0) return false;
        if (stockFilter === 'zero' && Math.abs(item.current_stock) > 0.0001) return false;

        // Search Query Filter
        if (!searchQuery) return true;
        const query = searchQuery.toLowerCase();
        return (
            item.product_code.toLowerCase().includes(query) ||
            item.product_name.toLowerCase().includes(query) ||
            (item.group_name && item.group_name.toLowerCase().includes(query))
        );
    });

    const totalProducts = filteredStockData.length;
    const totalQty = filteredStockData.reduce((sum, s) => sum + s.current_stock, 0);
    const totalValue = filteredStockData.reduce((sum, s) => sum + s.stock_value, 0);

    return (
        <div className="h-full flex flex-col bg-background">
            {/* Header */}
            <div className="border-b bg-card/50 px-6 py-4 backdrop-blur-sm print:hidden">
                <div className="flex items-center justify-between">
                    <div>
                        <h1 className="text-xl font-bold">Stock Report</h1>
                        <p className="text-sm text-muted-foreground mt-1">
                            Current inventory levels and stock movements
                        </p>
                    </div>
                    <div className="flex gap-2">
                        <Button variant="outline" size="sm" onClick={loadReport}>
                            <IconRefresh size={16} />
                            Refresh
                        </Button>
                        <Button variant="outline" size="sm" onClick={handleExport}>
                            <IconDownload size={16} />
                            Export
                        </Button>
                        <Button variant="outline" size="sm" onClick={handlePrint}>
                            <IconPrinter size={16} />
                            Print
                        </Button>
                    </div>
                </div>

                {/* Filters */}
                <div className="mt-4 flex flex-wrap gap-4 items-end">
                    <div className="w-44">
                        <Label className="text-xs mb-1 block">Product Group</Label>
                        <Select value={selectedGroup} onValueChange={setSelectedGroup}>
                            <SelectTrigger className="h-9">
                                <SelectValue />
                            </SelectTrigger>
                            <SelectContent>
                                <SelectItem value="all">All Groups</SelectItem>
                                {productGroups.map((group) => (
                                    <SelectItem key={group.id} value={group.id.toString()}>
                                        {group.name}
                                    </SelectItem>
                                ))}
                            </SelectContent>
                        </Select>
                    </div>
                    <div className="w-44">
                        <Label className="text-xs mb-1 block">Stock Status</Label>
                        <Select value={stockFilter} onValueChange={(val: any) => setStockFilter(val)}>
                            <SelectTrigger className="h-9">
                                <SelectValue />
                            </SelectTrigger>
                            <SelectContent>
                                <SelectItem value="all">All Stock</SelectItem>
                                <SelectItem value="positive">+ve Stock</SelectItem>
                                <SelectItem value="negative">-ve Stock</SelectItem>
                                <SelectItem value="zero">0 Stock</SelectItem>
                            </SelectContent>
                        </Select>
                    </div>
                    <div className="w-40">
                        <Label className="text-xs mb-1 block">As On Date</Label>
                        <Input
                            type="date"
                            value={asOnDate}
                            onChange={(e) => setAsOnDate(e.target.value)}
                            className="h-9"
                        />
                    </div>
                    <div className="flex-1 min-w-[200px] max-w-sm">
                        <Label className="text-xs mb-1 block">Search Products</Label>
                        <div className="relative">
                            <IconSearch size={16} className="absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground" />
                            <Input
                                type="text"
                                placeholder="Search by code, name, or group..."
                                value={searchQuery}
                                onChange={(e) => setSearchQuery(e.target.value)}
                                className="h-9 pl-9 pr-9"
                            />
                            {searchQuery && (
                                <button
                                    onClick={() => setSearchQuery('')}
                                    className="absolute right-3 top-1/2 -translate-y-1/2 text-muted-foreground hover:text-foreground"
                                >
                                    <IconX size={16} />
                                </button>
                            )}
                        </div>
                    </div>
                    <div className="flex items-center gap-2 pb-2">
                        <Checkbox
                            id="stock-report-sales-rate"
                            checked={showSalesRate}
                            onCheckedChange={(checked) => setShowSalesRate(checked === true)}
                        />
                        <Label htmlFor="stock-report-sales-rate" className="text-sm font-medium cursor-pointer">
                            Sales Rate
                        </Label>
                    </div>
                    <Button onClick={loadReport} size="sm">
                        Generate Report
                    </Button>
                </div>
            </div>

            {/* Report Content */}
            <div className="flex-1 overflow-auto p-6">
                <div className="max-w-7xl mx-auto space-y-6">
                    {/* Print Header */}
                    <div className="hidden print:block mb-6 text-center">
                        <h1 className="text-2xl font-bold">Stock Report</h1>
                        <p className="text-sm text-muted-foreground mt-1">
                            As on {formatDate(asOnDate)}
                        </p>
                    </div>

                    {loading ? (
                        <div className="flex items-center justify-center h-64">
                            <p className="text-muted-foreground">Loading report...</p>
                        </div>
                    ) : (
                        <Card>
                            <CardContent className="p-0">
                                <table className="w-full">
                                    <thead className="bg-muted/50 border-b">
                                        <tr>
                                            <th className="p-3 text-left text-sm font-semibold w-8"></th>
                                            <th className="p-3 text-left text-sm font-semibold">Code</th>
                                            <th className="p-3 text-left text-sm font-semibold">Product Name</th>
                                            <th className="p-3 text-left text-sm font-semibold">Group</th>
                                            <th className="p-3 text-center text-sm font-semibold">Unit</th>
                                            <th className="p-3 text-right text-sm font-semibold">Stock</th>
                                            <th className="p-3 text-right text-sm font-semibold">Avg Rate</th>
                                            {showSalesRate && (
                                                <th className="p-3 text-right text-sm font-semibold">Sales Rate</th>
                                            )}
                                            <th className="p-3 text-right text-sm font-semibold">Value</th>
                                            <th className="p-3 text-center text-sm font-semibold">Last Purchase</th>
                                            <th className="p-3 text-center text-sm font-semibold">Last Sale</th>
                                        </tr>
                                    </thead>
                                    <tbody>
                                        {filteredStockData.length === 0 ? (
                                            <tr>
                                                <td colSpan={showSalesRate ? 11 : 10} className="p-8 text-center text-muted-foreground">
                                                    {searchQuery ? 'No products found matching your search' : 'No stock data available'}
                                                </td>
                                            </tr>
                                        ) : (
                                            filteredStockData.map((item) => (
                                                <>
                                                    <tr
                                                        key={item.product_id}
                                                        className="border-b hover:bg-muted/30 cursor-pointer"
                                                        onClick={() => handleProductClick(item.product_id)}
                                                    >
                                                        <td className="p-3">
                                                            {expandedProduct === item.product_id ? (
                                                                <IconChevronDown size={16} className="text-muted-foreground" />
                                                            ) : (
                                                                <IconChevronRight size={16} className="text-muted-foreground" />
                                                            )}
                                                        </td>
                                                        <td className="p-3 text-sm font-mono">{item.product_code}</td>
                                                        <td className="p-3 text-sm font-medium">{item.product_name}</td>
                                                        <td className="p-3 text-sm text-muted-foreground">
                                                            {item.group_name || '-'}
                                                        </td>
                                                        <td className="p-3 text-center text-sm">{item.unit_symbol}</td>
                                                        <td className="p-3 text-right font-mono text-sm font-bold">
                                                            {item.current_stock.toLocaleString('en-IN', { maximumFractionDigits: 2 })}
                                                        </td>
                                                        <td className="p-3 text-right font-mono text-sm">
                                                            {money(item.average_rate)}
                                                        </td>
                                                        {showSalesRate && (
                                                            <td className="p-3 text-right font-mono text-sm">
                                                                {money(item.sales_rate)}
                                                            </td>
                                                        )}
                                                        <td className="p-3 text-right font-mono text-sm font-bold">
                                                            {money(item.stock_value)}
                                                        </td>
                                                        <td className="p-3 text-center text-xs text-muted-foreground">
                                                            {item.last_purchase_date ? formatDate(item.last_purchase_date) : '-'}
                                                        </td>
                                                        <td className="p-3 text-center text-xs text-muted-foreground">
                                                            {item.last_sale_date ? formatDate(item.last_sale_date) : '-'}
                                                        </td>
                                                    </tr>
                                                    {expandedProduct === item.product_id && (
                                                        <tr>
                                                            <td colSpan={showSalesRate ? 11 : 10} className="p-0 bg-muted/20">
                                                                <div className="p-4">
                                                                    <h3 className="font-bold text-sm mb-3">Stock Movement History</h3>
                                                                    {movementsLoading ? (
                                                                        <div className="text-center py-4 text-sm text-muted-foreground">
                                                                            Loading movements...
                                                                        </div>
                                                                    ) : movements.length === 0 ? (
                                                                        <div className="text-center py-4 text-sm text-muted-foreground">
                                                                            No movements found
                                                                        </div>
                                                                    ) : (
                                                                        <table className="w-full">
                                                                            <thead className="bg-muted/30 border-b">
                                                                                <tr>
                                                                                    <th className="p-2 text-left text-xs font-semibold">Date</th>
                                                                                    <th className="p-2 text-left text-xs font-semibold">Voucher No</th>
                                                                                    <th className="p-2 text-left text-xs font-semibold">Type</th>
                                                                                    <th className="p-2 text-left text-xs font-semibold">Party</th>
                                                                                    <th className="p-2 text-center text-xs font-semibold">Movement</th>
                                                                                    <th className="p-2 text-right text-xs font-semibold">Quantity</th>
                                                                                    <th className="p-2 text-right text-xs font-semibold">Rate</th>
                                                                                    <th className="p-2 text-right text-xs font-semibold">Amount</th>
                                                                                    <th className="p-2 text-right text-xs font-semibold">Balance</th>
                                                                                </tr>
                                                                            </thead>
                                                                            <tbody>
                                                                                {movements.map((movement, idx) => (
                                                                                    <tr
                                                                                        key={idx}
                                                                                        onClick={() => handleVoucherClick(movement.voucher_id, movement.voucher_type)}
                                                                                        className="border-b hover:bg-muted/40 cursor-pointer transition-colors group"
                                                                                        title="Click to view voucher"
                                                                                    >
                                                                                        <td className="p-2 text-xs">{formatDate(movement.date)}</td>
                                                                                        <td className="p-2 text-xs font-mono font-medium text-primary group-hover:underline">
                                                                                            {movement.voucher_no}
                                                                                        </td>
                                                                                        <td className="p-2 text-xs text-muted-foreground">
                                                                                            {movement.voucher_type.replace('_', ' ')}
                                                                                        </td>
                                                                                        <td className="p-2 text-xs">{movement.party_name || '-'}</td>
                                                                                        <td className="p-2 text-center">
                                                                                            <span
                                                                                                className={`px-2 py-1 rounded text-xs font-bold ${movement.movement_type === 'IN'
                                                                                                    ? 'bg-green-100 text-green-700 dark:bg-green-950 dark:text-green-400'
                                                                                                    : 'bg-red-100 text-red-700 dark:bg-red-950 dark:text-red-400'
                                                                                                    }`}
                                                                                            >
                                                                                                {movement.movement_type}
                                                                                            </span>
                                                                                        </td>
                                                                                        <td className="p-2 text-right text-xs font-mono">
                                                                                            {movement.quantity.toLocaleString('en-IN', { maximumFractionDigits: 2 })}
                                                                                        </td>
                                                                                        <td className="p-2 text-right text-xs font-mono">
                                                                                            {money(movement.rate)}
                                                                                        </td>
                                                                                        <td className="p-2 text-right text-xs font-mono">
                                                                                            {money(movement.amount)}
                                                                                        </td>
                                                                                        <td className="p-2 text-right text-xs font-mono font-bold">
                                                                                            {movement.balance.toLocaleString('en-IN', { maximumFractionDigits: 2 })}
                                                                                        </td>
                                                                                    </tr>
                                                                                ))}
                                                                            </tbody>
                                                                        </table>
                                                                    )}
                                                                </div>
                                                            </td>
                                                        </tr>
                                                    )}
                                                </>
                                            ))
                                        )}
                                    </tbody>
                                    <tfoot className="bg-muted/30 border-t-2 border-foreground/20">
                                        <tr>
                                            <td colSpan={5} className="p-3 font-bold text-sm">TOTAL ({totalProducts} Items)</td>
                                            <td className="p-3 text-right font-mono font-bold text-sm">
                                                {totalQty.toLocaleString('en-IN', { maximumFractionDigits: 2 })}
                                            </td>
                                            <td colSpan={showSalesRate ? 3 : 2} className="p-3 text-right font-mono font-bold text-sm">
                                                {money(totalValue)}
                                            </td>
                                            <td colSpan={2}></td>
                                        </tr>
                                    </tfoot>
                                </table>
                            </CardContent>
                        </Card>
                    )}
                </div>
            </div>
        </div>
    );
}
