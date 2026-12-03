import { useState, useEffect } from 'react';
import * as XLSX from 'xlsx';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import { IconDownload, IconRefresh } from '@tabler/icons-react';
import { toast } from 'sonner';
import { api, GstSummaryRow, GstSettings } from '@/lib/tauri';
import { useMoney } from '@/hooks/useMoney';
import { useSyncRefresh } from '@/hooks/useSyncRefresh';

const today = new Date().toISOString().split('T')[0];
const firstOfMonth = new Date(new Date().getFullYear(), new Date().getMonth(), 1)
  .toISOString()
  .split('T')[0];

function fmtDate(d: string) {
  if (!d) return '';
  const date = new Date(d);
  if (isNaN(date.getTime())) return d;
  return date.toLocaleDateString('en-IN', { day: '2-digit', month: '2-digit', year: 'numeric' });
}

export default function Gstr1ReportPage() {
  const [fromDate, setFromDate] = useState(firstOfMonth);
  const [toDate, setToDate] = useState(today);
  const [loading, setLoading] = useState(false);
  const [rows, setRows] = useState<GstSummaryRow[]>([]);
  const [fetched, setFetched] = useState(false);
  const [gstSettings, setGstSettings] = useState<GstSettings | null>(null);
  const fmt = useMoney();

  useEffect(() => {
    api.gst.getSettings().then(setGstSettings).catch(() => {});
  }, []);

  const showMarginCol = gstSettings?.margin_scheme_enabled ?? false;

  const loadGstr1 = async (silent = false) => {
    try {
      if (!silent) setLoading(true);
      const data = await api.gst.getGstr1(fromDate, toDate);
      setRows(data);
      setFetched(true);
    } catch (e: any) {
      if (!silent) toast.error('Failed to load GSTR-1: ' + e);
    } finally {
      if (!silent) setLoading(false);
    }
  };

  const fetchData = () => loadGstr1(false);

  useSyncRefresh({
    onAnyChange: () => {
      if (fetched) loadGstr1(true);
    },
  });

  const totals = {
    qty: rows.reduce((s, r) => s + r.qty, 0),
    taxable: rows.reduce((s, r) => s + r.taxable_value, 0),
    cgst: rows.reduce((s, r) => s + r.cgst, 0),
    sgst: rows.reduce((s, r) => s + r.sgst, 0),
    igst: rows.reduce((s, r) => s + r.igst, 0),
    tax: rows.reduce((s, r) => s + r.total_tax, 0),
    total: rows.reduce((s, r) => s + r.total_value, 0),
  };

  const handleExport = () => {
    if (rows.length === 0) {
      toast.error('No data to export. Please fetch data first.');
      return;
    }

    const headers = [
      'Sl.', 'Invoice No', 'Invoice Date', 'Party', 'Party GST No',
      'Description', 'HSN/SAC', 'UQC', 'Qty', 'GST Rate (%)',
      ...(showMarginCol ? ['Margin Scheme'] : []),
      'Taxable Value', 'CGST', 'SGST', 'IGST', 'Total Tax', 'Invoice Value',
    ];
    const data = rows.map(r => [
      r.sl,
      r.invoice_no,
      fmtDate(r.invoice_date),
      r.party_name,
      r.party_gstin || '',
      r.description,
      r.hsn_sac_code || '',
      r.uqc,
      r.qty,
      r.gst_rate,
      ...(showMarginCol ? [r.is_margin_scheme ? 'Yes' : 'No'] : []),
      r.taxable_value,
      r.cgst,
      r.sgst,
      r.igst,
      r.total_tax,
      r.total_value,
    ]);
    const totalRow = [
      '', '', '', '', '', 'TOTAL', '', '', totals.qty, '',
      ...(showMarginCol ? [''] : []),
      totals.taxable,
      totals.cgst,
      totals.sgst,
      totals.igst,
      totals.tax,
      totals.total,
    ];

    const ws = XLSX.utils.aoa_to_sheet([headers, ...data, totalRow]);
    const colWidths = [8, 16, 14, 24, 18, 28, 14, 8, 10, 14];
    if (showMarginCol) colWidths.push(14);
    colWidths.push(16, 16, 16, 16, 14, 16);
    ws['!cols'] = colWidths.map(w => ({ wch: w }));
    const wb = XLSX.utils.book_new();
    XLSX.utils.book_append_sheet(wb, ws, 'GSTR-1');
    XLSX.writeFile(wb, `GSTR1_Report_${fromDate}_to_${toDate}.xlsx`);
    toast.success('GSTR-1 exported successfully!');
  };

  return (
    <div className="h-full overflow-auto p-6 space-y-5">
      <div>
        <h2 className="text-2xl font-bold">GSTR-1 Report</h2>
        <p className="text-sm text-muted-foreground mt-1">
          Outward supplies invoice-wise summary with party and HSN/SAC details
        </p>
      </div>

      {/* Date range bar */}
      <Card>
        <CardContent className="flex items-end gap-4 py-4">
          <div className="space-y-1.5">
            <Label className="text-xs">From Date</Label>
            <Input
              type="date"
              value={fromDate}
              onChange={e => setFromDate(e.target.value)}
              className="w-40"
            />
          </div>
          <div className="space-y-1.5">
            <Label className="text-xs">To Date</Label>
            <Input
              type="date"
              value={toDate}
              onChange={e => setToDate(e.target.value)}
              className="w-40"
            />
          </div>
          <Button onClick={fetchData} disabled={loading} className="mb-0.5">
            <IconRefresh size={14} className="mr-1.5" />
            {loading ? 'Loading...' : 'Fetch'}
          </Button>
        </CardContent>
      </Card>

      {/* Results */}
      {!fetched ? (
        <Card>
          <CardContent className="py-16 text-center text-muted-foreground text-sm">
            Select a date range and click "Fetch" to load GSTR-1 data.
          </CardContent>
        </Card>
      ) : rows.length === 0 ? (
        <Card>
          <CardContent className="py-16 text-center text-muted-foreground text-sm">
            No outward supply records found for the selected period.
          </CardContent>
        </Card>
      ) : (
        <Card>
          <CardHeader className="flex flex-row items-center justify-between pb-2">
            <CardTitle className="text-base">Invoice-wise Outward Supply Summary</CardTitle>
            <Button size="sm" variant="outline" onClick={handleExport}>
              <IconDownload size={14} className="mr-1" /> Export
            </Button>
          </CardHeader>
          <CardContent className="p-0">
            <div className="overflow-x-auto">
            <table className="w-full text-sm min-w-[1300px]">
              <thead className="border-b border-t bg-muted/40">
                <tr className="text-left">
                  <th className="px-3 py-2.5 font-medium w-10">Sl.</th>
                  <th className="px-3 py-2.5 font-medium whitespace-nowrap">Invoice No</th>
                  <th className="px-3 py-2.5 font-medium whitespace-nowrap">Invoice Date</th>
                  <th className="px-3 py-2.5 font-medium">Party</th>
                  <th className="px-3 py-2.5 font-medium whitespace-nowrap">Party GST No</th>
                  <th className="px-3 py-2.5 font-medium">Description</th>
                  <th className="px-3 py-2.5 font-medium">HSN/SAC</th>
                  <th className="px-3 py-2.5 font-medium">UQC</th>
                  <th className="px-3 py-2.5 font-medium text-right">Qty</th>
                  <th className="px-3 py-2.5 font-medium text-right">GST Rate</th>
                  {showMarginCol && (
                    <th className="px-3 py-2.5 font-medium text-center whitespace-nowrap">Margin Scheme</th>
                  )}
                  <th className="px-3 py-2.5 font-medium text-right">Taxable Value</th>
                  <th className="px-3 py-2.5 font-medium text-right">CGST</th>
                  <th className="px-3 py-2.5 font-medium text-right">SGST</th>
                  <th className="px-3 py-2.5 font-medium text-right">IGST</th>
                  <th className="px-3 py-2.5 font-medium text-right">Total Tax</th>
                  <th className="px-3 py-2.5 font-medium text-right">Invoice Value</th>
                </tr>
              </thead>
              <tbody>
                {rows.map((row, i) => (
                  <tr key={i} className="border-b hover:bg-muted/20">
                    <td className="px-3 py-2.5 text-center text-xs text-muted-foreground">{row.sl}</td>
                    <td className="px-3 py-2.5 font-mono text-xs whitespace-nowrap">{row.invoice_no}</td>
                    <td className="px-3 py-2.5 text-xs whitespace-nowrap">{fmtDate(row.invoice_date)}</td>
                    <td className="px-3 py-2.5">{row.party_name}</td>
                    <td className="px-3 py-2.5 font-mono text-xs">{row.party_gstin || '—'}</td>
                    <td className="px-3 py-2.5">{row.description}</td>
                    <td className="px-3 py-2.5 font-mono text-xs">{row.hsn_sac_code || '—'}</td>
                    <td className="px-3 py-2.5 text-xs font-medium">{row.uqc}</td>
                    <td className="px-3 py-2.5 text-right font-medium">{row.qty}</td>
                    <td className="px-3 py-2.5 text-right">{row.gst_rate}%</td>
                    {showMarginCol && (
                      <td className="px-3 py-2.5 text-center">
                        {row.is_margin_scheme ? (
                          <span className="inline-flex items-center rounded-full bg-amber-100 px-2 py-0.5 text-xs font-medium text-amber-800 dark:bg-amber-900/30 dark:text-amber-300">
                            Yes
                          </span>
                        ) : (
                          <span className="text-xs text-muted-foreground">—</span>
                        )}
                      </td>
                    )}
                    <td className="px-3 py-2.5 text-right">{fmt(row.taxable_value)}</td>
                    <td className="px-3 py-2.5 text-right">{fmt(row.cgst)}</td>
                    <td className="px-3 py-2.5 text-right">{fmt(row.sgst)}</td>
                    <td className="px-3 py-2.5 text-right">{fmt(row.igst)}</td>
                    <td className="px-3 py-2.5 text-right font-medium">{fmt(row.total_tax)}</td>
                    <td className="px-3 py-2.5 text-right font-medium">{fmt(row.total_value)}</td>
                  </tr>
                ))}
              </tbody>
              <tfoot className="border-t-2 bg-muted/40 font-semibold">
                <tr>
                  <td className="px-3 py-2.5" colSpan={8}>Total</td>
                  <td className="px-3 py-2.5 text-right">{totals.qty}</td>
                  <td className="px-3 py-2.5 text-right"></td>
                  {showMarginCol && <td className="px-3 py-2.5" />}
                  <td className="px-3 py-2.5 text-right">{fmt(totals.taxable)}</td>
                  <td className="px-3 py-2.5 text-right">{fmt(totals.cgst)}</td>
                  <td className="px-3 py-2.5 text-right">{fmt(totals.sgst)}</td>
                  <td className="px-3 py-2.5 text-right">{fmt(totals.igst)}</td>
                  <td className="px-3 py-2.5 text-right">{fmt(totals.tax)}</td>
                  <td className="px-3 py-2.5 text-right">{fmt(totals.total)}</td>
                </tr>
              </tfoot>
            </table>
            </div>
          </CardContent>
        </Card>
      )}
    </div>
  );
}
