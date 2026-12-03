import { useState } from 'react';
import * as XLSX from 'xlsx';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import { Separator } from '@/components/ui/separator';
import { IconDownload, IconRefresh } from '@tabler/icons-react';
import { toast } from 'sonner';
import { api, Gstr3bSummary } from '@/lib/tauri';
import { useMoney } from '@/hooks/useMoney';
import { useSyncRefresh } from '@/hooks/useSyncRefresh';

const today = new Date().toISOString().split('T')[0];
const firstOfMonth = new Date(new Date().getFullYear(), new Date().getMonth(), 1)
  .toISOString()
  .split('T')[0];

function Row({ label, value, bold }: { label: string; value: string; bold?: boolean }) {
  return (
    <div className={`flex justify-between text-sm ${bold ? 'font-semibold' : ''}`}>
      <span className="text-muted-foreground">{label}</span>
      <span>{value}</span>
    </div>
  );
}

function NetCard({ label, value }: { label: string; value: number }) {
  const isPositive = value > 0;
  const fmt = useMoney();
  return (
    <div
      className={`p-4 rounded-lg border-2 text-center ${
        isPositive
          ? 'border-red-200 bg-red-50 dark:bg-red-950/20'
          : 'border-green-200 bg-green-50 dark:bg-green-950/20'
      }`}
    >
      <p className="text-xs text-muted-foreground mb-1">{label}</p>
      <p className={`text-xl font-bold ${isPositive ? 'text-red-600' : 'text-green-600'}`}>
        {fmt(Math.abs(value))}
      </p>
      {!isPositive && value !== 0 && (
        <p className="text-xs text-green-600 mt-1">Credit Balance</p>
      )}
    </div>
  );
}

export default function Gstr3bReportPage() {
  const [fromDate, setFromDate] = useState(firstOfMonth);
  const [toDate, setToDate] = useState(today);
  const [loading, setLoading] = useState(false);
  const [data, setData] = useState<Gstr3bSummary | null>(null);
  const [fetched, setFetched] = useState(false);
  const fmt = useMoney();

  const loadGstr3b = async (silent = false) => {
    try {
      if (!silent) setLoading(true);
      const result = await api.gst.getGstr3b(fromDate, toDate);
      setData(result);
      setFetched(true);
    } catch (e: any) {
      if (!silent) toast.error('Failed to load GSTR-3B: ' + e);
    } finally {
      if (!silent) setLoading(false);
    }
  };

  const fetchData = () => loadGstr3b(false);

  useSyncRefresh({
    onAnyChange: () => {
      if (fetched) loadGstr3b(true);
    },
  });

  const handleExport = () => {
    if (!data) {
      toast.error('No data to export. Please fetch data first.');
      return;
    }

    const rows = [
      ['Section', 'Description', 'Amount'],
      ['3.1 – Outward', 'Taxable Value', data.outward_taxable],
      ['3.1 – Outward', 'CGST', data.outward_cgst],
      ['3.1 – Outward', 'SGST', data.outward_sgst],
      ['3.1 – Outward', 'IGST', data.outward_igst],
      ['3.1 – Outward', 'Total Output Tax', data.outward_cgst + data.outward_sgst + data.outward_igst],
      [],
      ['4 – ITC', 'Taxable Value', data.inward_taxable],
      ['4 – ITC', 'CGST Input Credit', data.inward_cgst],
      ['4 – ITC', 'SGST Input Credit', data.inward_sgst],
      ['4 – ITC', 'IGST Input Credit', data.inward_igst],
      ['4 – ITC', 'Total ITC Available', data.inward_cgst + data.inward_sgst + data.inward_igst],
      [],
      ['Net Payable', 'CGST Payable', data.net_cgst],
      ['Net Payable', 'SGST Payable', data.net_sgst],
      ['Net Payable', 'IGST Payable', data.net_igst],
    ];

    const ws = XLSX.utils.aoa_to_sheet(rows);
    ws['!cols'] = [{ wch: 18 }, { wch: 28 }, { wch: 18 }];
    const wb = XLSX.utils.book_new();
    XLSX.utils.book_append_sheet(wb, ws, 'GSTR-3B');
    XLSX.writeFile(wb, `GSTR3B_Report_${fromDate}_to_${toDate}.xlsx`);
    toast.success('GSTR-3B exported successfully!');
  };

  return (
    <div className="h-full overflow-auto p-6 space-y-5">
      <div>
        <h2 className="text-2xl font-bold">GSTR-3B Report</h2>
        <p className="text-sm text-muted-foreground mt-1">
          Net GST liability summary — output tax vs eligible input tax credit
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
          {data && (
            <Button variant="outline" onClick={handleExport} className="mb-0.5">
              <IconDownload size={14} className="mr-1.5" />
              Export
            </Button>
          )}
        </CardContent>
      </Card>

      {/* Results */}
      {!fetched ? (
        <Card>
          <CardContent className="py-16 text-center text-muted-foreground text-sm">
            Select a date range and click "Fetch" to load GSTR-3B data.
          </CardContent>
        </Card>
      ) : !data ? (
        <Card>
          <CardContent className="py-16 text-center text-muted-foreground text-sm">
            No GST data found for the selected period.
          </CardContent>
        </Card>
      ) : (
        <div className="grid grid-cols-2 gap-4">
          {/* Outward */}
          <Card>
            <CardHeader>
              <CardTitle className="text-sm text-green-600 dark:text-green-400">
                3.1 — Outward Tax Liability (Sales)
              </CardTitle>
            </CardHeader>
            <CardContent className="space-y-3">
              <Row label="Taxable Value" value={fmt(data.outward_taxable)} />
              <Separator />
              <Row label="CGST" value={fmt(data.outward_cgst)} />
              <Row label="SGST" value={fmt(data.outward_sgst)} />
              <Row label="IGST" value={fmt(data.outward_igst)} />
              <Separator />
              <Row
                label="Total Output Tax"
                value={fmt(data.outward_cgst + data.outward_sgst + data.outward_igst)}
                bold
              />
            </CardContent>
          </Card>

          {/* Inward / ITC */}
          <Card>
            <CardHeader>
              <CardTitle className="text-sm text-blue-600 dark:text-blue-400">
                4 — Eligible Input Tax Credit (Purchases)
              </CardTitle>
            </CardHeader>
            <CardContent className="space-y-3">
              <Row label="Taxable Value" value={fmt(data.inward_taxable)} />
              <Separator />
              <Row label="CGST Input Credit" value={fmt(data.inward_cgst)} />
              <Row label="SGST Input Credit" value={fmt(data.inward_sgst)} />
              <Row label="IGST Input Credit" value={fmt(data.inward_igst)} />
              <Separator />
              <Row
                label="Total ITC Available"
                value={fmt(data.inward_cgst + data.inward_sgst + data.inward_igst)}
                bold
              />
            </CardContent>
          </Card>

          {/* Net liability */}
          <Card className="col-span-2 border-primary/30">
            <CardHeader>
              <CardTitle className="text-sm">Net Tax Payable (Output Tax – ITC)</CardTitle>
            </CardHeader>
            <CardContent className="grid grid-cols-3 gap-4">
              <NetCard label="CGST Payable" value={data.net_cgst} />
              <NetCard label="SGST Payable" value={data.net_sgst} />
              <NetCard label="IGST Payable" value={data.net_igst} />
            </CardContent>
          </Card>
        </div>
      )}
    </div>
  );
}
