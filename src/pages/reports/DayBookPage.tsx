import { useState, useEffect } from 'react';
import { invoke } from '@tauri-apps/api/core';
import * as XLSX from 'xlsx';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Card, CardContent } from '@/components/ui/card';
import { Checkbox } from '@/components/ui/checkbox';
import { IconDownload, IconPrinter, IconRefresh } from '@tabler/icons-react';
import { toast } from 'sonner';
import { formatDate } from '@/lib/utils';
import { useMoney } from '@/hooks/useMoney';
import { useSelector } from 'react-redux';
import { RootState } from '@/store';
import { useAppNavigation } from '@/hooks/useAppNavigation';
import { useSyncRefresh } from '@/hooks/useSyncRefresh';

interface DayBookEntry {
  voucher_id: string;
  voucher_no: string;
  voucher_type: string;
  voucher_date: string;
  party_name: string | null;
  account_name: string;
  debit: number;
  credit: number;
  narration: string;
}

export default function DayBookPage() {
  const { navigateTo } = useAppNavigation();
  const companyProfile = useSelector((state: RootState) => state.companyProfile.profile);
  const [entries, setEntries] = useState<DayBookEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [fromDate, setFromDate] = useState(new Date().toISOString().split('T')[0]);
  const [toDate, setToDate] = useState(new Date().toISOString().split('T')[0]);
  const [detailed, setDetailed] = useState(false);
  const money = useMoney();

  const fetchDayBook = async (silent = false) => {
    try {
      if (!silent) setLoading(true);
      const result = await invoke<DayBookEntry[]>('get_day_book', {
        fromDate,
        toDate,
        detailed,
      });
      setEntries(result);
    } catch (error) {
      if (!silent) toast.error('Failed to load day book');
      console.error(error);
    } finally {
      if (!silent) setLoading(false);
    }
  };

  const loadDayBook = () => fetchDayBook(false);

  useEffect(() => {
    loadDayBook();
  }, [fromDate, toDate, detailed]);

  useSyncRefresh({
    onAnyChange: () => fetchDayBook(true),
  });

  const totalDebit = entries.reduce((sum, row) => sum + row.debit, 0);
  const totalCredit = entries.reduce((sum, row) => sum + row.credit, 0);

  const handlePrint = async () => {
    if (entries.length === 0) {
      toast.error('No data to print');
      return;
    }

    try {
      const timestamp = new Date().toISOString().split('T')[0];
      const fileName = `DayBook_${fromDate}_to_${toDate}_${timestamp}.pdf`;
      const downloadsPath = await invoke<string>('get_downloads_path');
      const filePath = `${downloadsPath}/${fileName}`;

      const pdfData = {
        company_name: companyProfile?.company_name || 'Company',
        period_from: formatDate(fromDate),
        period_to: formatDate(toDate),
        detailed,
        currency_symbol: companyProfile?.base_currency_symbol || '',
        total_debit: totalDebit,
        total_credit: totalCredit,
        entries: entries.map(e => ({
          voucher_date: e.voucher_date,
          voucher_no: e.voucher_no,
          voucher_type: e.voucher_type,
          party_name: e.party_name || '',
          account_name: e.account_name,
          narration: e.narration || '',
          debit: e.debit,
          credit: e.credit,
        })),
      };

      await invoke('generate_day_book_pdf', {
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
    if (entries.length === 0) {
      toast.error('No day book data to export');
      return;
    }

    try {
      const companyName = companyProfile?.company_name || 'Company';
      const currencyCode = companyProfile?.base_currency || 'INR';

      const rows: any[][] = [];

      // Title & Header info
      rows.push([`${companyName} - DAY BOOK`]);
      rows.push([`Period: ${formatDate(fromDate)} to ${formatDate(toDate)}`]);
      rows.push([`Mode: ${detailed ? 'Detailed' : 'Summary'}`]);
      rows.push([]);

      // Column Headers
      rows.push([
        'Date',
        'Voucher No',
        'Type',
        'Party',
        'Account',
        'Narration',
        `Debit (${currencyCode})`,
        `Credit (${currencyCode})`,
      ]);

      // Entry Rows
      for (const entry of entries) {
        rows.push([
          formatDate(entry.voucher_date),
          entry.voucher_no,
          getVoucherTypeLabel(entry.voucher_type),
          entry.party_name || '-',
          entry.account_name,
          entry.narration || '-',
          entry.debit > 0 ? entry.debit : '',
          entry.credit > 0 ? entry.credit : '',
        ]);
      }

      // Totals Row
      rows.push([
        'TOTAL', '', '', '', '', '',
        totalDebit,
        totalCredit,
      ]);

      // Create sheet
      const ws = XLSX.utils.aoa_to_sheet(rows);
      ws['!cols'] = [
        { wch: 14 }, // Date
        { wch: 18 }, // Voucher No
        { wch: 16 }, // Type
        { wch: 24 }, // Party
        { wch: 28 }, // Account
        { wch: 36 }, // Narration
        { wch: 16 }, // Debit
        { wch: 16 }, // Credit
      ];

      const wb = XLSX.utils.book_new();
      XLSX.utils.book_append_sheet(wb, ws, 'Day Book');

      const timestamp = new Date().toISOString().split('T')[0];
      const fileName = `DayBook_${fromDate}_to_${toDate}_${timestamp}.xlsx`;
      XLSX.writeFile(wb, fileName);

      toast.success(`Day Book exported as ${fileName}`);
    } catch (err) {
      console.error('Export error:', err);
      toast.error('Failed to export Day Book to Excel');
    }
  };

  const handleVoucherClick = (id: string, type: string) => {
    let section = '';
    switch (type) {
      case 'sales_invoice':
        section = 'sales';
        break;
      case 'co_invoice':
        section = 'custom_orders';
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
      case 'delivery_note':
        section = 'delivery_note';
        break;
      case 'sales_quotation':
      case 'quotation':
        section = 'sales_quotation';
        break;
      case 'stock_journal':
        section = 'stock_journal';
        break;
      case 'opening_stock':
        section = 'opening_stock';
        break;
      default:
        toast.error(`Unknown voucher type: ${type}`);
        return;
    }

    navigateTo(section, { voucherId: id });
  };

  const getVoucherTypeLabel = (type: string) => {
    const labels: Record<string, string> = {
      'sales_invoice': 'Sales',
      'co_invoice': 'Custom Order',
      'purchase_invoice': 'Purchase',
      'payment': 'Payment',
      'receipt': 'Receipt',
      'journal': 'Journal',
      'opening_balance': 'Opening',
      'sales_return': 'Sales Return',
      'purchase_return': 'Purchase Return',
      'stock_journal': 'Stock Journal',
      'opening_stock': 'Opening Stock',
      'delivery_note': 'Delivery Note',
      'sales_quotation': 'Quotation',
      'quotation': 'Quotation',
    };
    return labels[type] || type;
  };

  return (
    <div className="h-full flex flex-col bg-background">
      {/* Header */}
      <div className="border-b bg-card/50 px-6 py-4 backdrop-blur-sm print:hidden">
        <div className="flex items-center justify-between">
          <div>
            <h1 className="text-xl font-bold">Day Book</h1>
            <p className="text-sm text-muted-foreground mt-1">
              Chronological record of all daily transactions
            </p>
          </div>
          <div className="flex gap-2">
            <Button variant="outline" size="sm" onClick={loadDayBook}>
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
        <div className="mt-4 flex gap-4 items-end">
          <div className="flex-1 max-w-xs">
            <Label className="text-xs mb-1 block">From Date</Label>
            <Input
              type="date"
              value={fromDate}
              onChange={(e) => setFromDate(e.target.value)}
              className="h-9"
            />
          </div>
          <div className="flex-1 max-w-xs">
            <Label className="text-xs mb-1 block">To Date</Label>
            <Input
              type="date"
              value={toDate}
              onChange={(e) => setToDate(e.target.value)}
              className="h-9"
            />
          </div>
          <div className="flex items-center gap-2 pb-2">
            <Checkbox
              id="day-book-detailed"
              checked={detailed}
              onCheckedChange={(checked) => setDetailed(checked === true)}
            />
            <Label htmlFor="day-book-detailed" className="text-sm font-medium cursor-pointer">
              Detailed
            </Label>
          </div>
          <Button onClick={loadDayBook} size="sm">
            Generate Report
          </Button>
        </div>
      </div>

      {/* Report Content */}
      <div className="flex-1 overflow-auto p-6">
        <div className="max-w-7xl mx-auto">
          {/* Print Header */}
          <div className="hidden print:block mb-6 text-center">
            <h1 className="text-2xl font-bold">Day Book</h1>
            <p className="text-sm text-muted-foreground mt-1">
              Period: {formatDate(fromDate)} to {formatDate(toDate)}
            </p>
            <p className="text-xs text-muted-foreground mt-1">
              Mode: {detailed ? 'Detailed' : 'Summary'}
            </p>
          </div>

          {loading ? (
            <div className="flex items-center justify-center h-64">
              <p className="text-muted-foreground">Loading day book...</p>
            </div>
          ) : (
            <Card>
              <CardContent className="p-0">
                <table className="w-full">
                  <thead className="bg-muted/50 border-b">
                    <tr>
                      <th className="p-3 text-left text-sm font-semibold">Date</th>
                      <th className="p-3 text-left text-sm font-semibold">Voucher</th>
                      <th className="p-3 text-left text-sm font-semibold">Type</th>
                      <th className="p-3 text-left text-sm font-semibold">Party</th>
                      <th className="p-3 text-left text-sm font-semibold">Account</th>
                      <th className="p-3 text-left text-sm font-semibold">Narration</th>
                      <th className="p-3 text-right text-sm font-semibold">Debit</th>
                      <th className="p-3 text-right text-sm font-semibold">Credit</th>
                    </tr>
                  </thead>
                  <tbody>
                    {entries.length === 0 ? (
                      <tr>
                        <td colSpan={8} className="p-8 text-center text-muted-foreground">
                          No transactions found for this period
                        </td>
                      </tr>
                    ) : (
                      entries.map((entry, idx) => (
                        <tr key={idx} className="border-b hover:bg-muted/30">
                          <td className="p-3 text-sm">{formatDate(entry.voucher_date)}</td>
                          <td className="p-3 font-mono text-sm">
                            <button
                              type="button"
                              onClick={() => handleVoucherClick(entry.voucher_id, entry.voucher_type)}
                              className="text-primary hover:underline font-mono font-medium text-left cursor-pointer focus:outline-none"
                            >
                              {entry.voucher_no}
                            </button>
                          </td>
                          <td className="p-3 text-sm">
                            <span className="px-2 py-0.5 rounded border text-[10px] font-bold uppercase tracking-wider bg-muted/50 text-muted-foreground">
                              {getVoucherTypeLabel(entry.voucher_type)}
                            </span>
                          </td>
                          <td className="p-3 text-sm">{entry.party_name || '-'}</td>
                          <td className="p-3 text-sm">{entry.account_name}</td>
                          <td className="p-3 text-sm text-muted-foreground">{entry.narration || '-'}</td>
                          <td className="p-3 text-right font-mono text-sm">
                            {entry.debit > 0 ? money(entry.debit) : '-'}
                          </td>
                          <td className="p-3 text-right font-mono text-sm">
                            {entry.credit > 0 ? money(entry.credit) : '-'}
                          </td>
                        </tr>
                      ))
                    )}
                  </tbody>
                  <tfoot className="bg-muted/30 border-t-2 border-foreground/20">
                    <tr>
                      <td colSpan={6} className="p-3 font-bold text-sm">TOTAL</td>
                      <td className="p-3 text-right font-mono font-bold text-sm">
                        {money(totalDebit)}
                      </td>
                      <td className="p-3 text-right font-mono font-bold text-sm">
                        {money(totalCredit)}
                      </td>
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
