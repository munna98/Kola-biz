import { useState, useEffect } from 'react';
import * as XLSX from 'xlsx';
import { invoke } from '@tauri-apps/api/core';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Card, CardContent } from '@/components/ui/card';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { IconDownload, IconPrinter, IconRefresh, IconUserDown, IconUserUp } from '@tabler/icons-react';
import { api, Customer, Supplier, Route } from '@/lib/tauri';
import { useSelector } from 'react-redux';
import { RootState } from '@/store';
import { toast } from 'sonner';
import { formatDate } from '@/lib/utils';
import { useMoney } from '@/hooks/useMoney';
import { useSyncRefresh } from '@/hooks/useSyncRefresh';

interface PartyOutstanding {
  party_id: number;
  party_name: string;
  total_invoices: number;
  total_amount: number;
  paid_amount: number;
  outstanding_amount: number;
  oldest_invoice_date: string | null;
  days_outstanding: number | null;
}

interface InvoiceDetail {
  voucher_no: string;
  voucher_date: string;
  total_amount: number;
  paid_amount: number;
  outstanding_amount: number;
  days_outstanding: number;
}

export default function PartyOutstandingPage() {
  const [customers, setCustomers] = useState<PartyOutstanding[]>([]);
  const [suppliers, setSuppliers] = useState<PartyOutstanding[]>([]);
  const [allCustomers, setAllCustomers] = useState<Customer[]>([]);
  const [allSuppliers, setAllSuppliers] = useState<Supplier[]>([]);
  const [routes, setRoutes] = useState<Route[]>([]);
  const [selectedRouteId, setSelectedRouteId] = useState('');
  const [loading, setLoading] = useState(false);
  const [asOnDate, setAsOnDate] = useState(new Date().toISOString().split('T')[0]);
  const [selectedParty, setSelectedParty] = useState<{ id: number; name: string; type: 'customer' | 'supplier' } | null>(null);
  const [invoiceDetails, setInvoiceDetails] = useState<InvoiceDetail[]>([]);
  const [detailsLoading, setDetailsLoading] = useState(false);
  const money = useMoney();
  const companyProfile = useSelector((state: RootState) => state.companyProfile.profile);

  const fetchReport = async (silent = false) => {
    try {
      if (!silent) setLoading(true);
      const [customersData, suppliersData] = await Promise.all([
        invoke<PartyOutstanding[]>('get_party_outstanding', {
          partyType: 'customer',
          asOnDate,
        }),
        invoke<PartyOutstanding[]>('get_party_outstanding', {
          partyType: 'supplier',
          asOnDate,
        }),
      ]);
      setCustomers(customersData);
      setSuppliers(suppliersData);
    } catch (error) {
      if (!silent) toast.error('Failed to load outstanding report');
      console.error(error);
    } finally {
      if (!silent) setLoading(false);
    }
  };

  const loadReport = () => fetchReport(false);

  const loadInvoiceDetails = async (partyId: number, partyType: 'customer' | 'supplier') => {
    try {
      setDetailsLoading(true);
      const details = await invoke<InvoiceDetail[]>('get_party_invoice_details', {
        partyId,
        partyType,
        asOnDate,
      });
      setInvoiceDetails(details);
    } catch (error) {
      toast.error('Failed to load invoice details');
      console.error(error);
    } finally {
      setDetailsLoading(false);
    }
  };

  useEffect(() => {
    loadReport();
    api.routes.list().then(setRoutes).catch(console.error);
    api.customers.list().then(setAllCustomers).catch(console.error);
    api.suppliers.list().then(setAllSuppliers).catch(console.error);
  }, []);

  useSyncRefresh({
    onAnyChange: () => {
      fetchReport(true);
      api.routes.list().then(setRoutes).catch(console.error);
      api.customers.list().then(setAllCustomers).catch(console.error);
      api.suppliers.list().then(setAllSuppliers).catch(console.error);
    },
  });

  const handlePartyClick = (party: PartyOutstanding, type: 'customer' | 'supplier') => {
    setSelectedParty({ id: party.party_id, name: party.party_name, type });
    loadInvoiceDetails(party.party_id, type);
  };

  const handlePrint = async () => {
    if (filteredCustomers.length === 0 && filteredSuppliers.length === 0) {
      toast.error('No data to generate PDF');
      return;
    }
    try {
      const timestamp = new Date().toISOString().split('T')[0];
      const routeName = selectedRouteId
        ? (routes.find(r => r.id === selectedRouteId)?.name || '')
        : '';
      const routeSuffix = routeName ? `_${routeName.replace(/\s+/g, '_')}` : '';
      const fileName = `Party_Outstanding${routeSuffix}_${timestamp}.pdf`;
      const downloadsPath = await invoke<string>('get_downloads_path');
      const filePath = `${downloadsPath}/${fileName}`;

      const totalReceivables = filteredCustomers.reduce((sum, c) => sum + c.outstanding_amount, 0);
      const totalPayables = filteredSuppliers.reduce((sum, s) => sum + s.outstanding_amount, 0);

      await invoke('generate_outstanding_pdf', {
        data: {
          company_name: companyProfile?.company_name || 'Company',
          as_on_date: formatDate(asOnDate),
          route_label: routeName || 'All Routes',
          currency_symbol: companyProfile?.base_currency_symbol || '',
          total_receivables: totalReceivables,
          total_payables: totalPayables,
          customers: filteredCustomers.map(c => ({
            party_name: c.party_name,
            total_invoices: c.total_invoices,
            total_amount: c.total_amount,
            paid_amount: c.paid_amount,
            outstanding_amount: c.outstanding_amount,
            oldest_invoice_date: c.oldest_invoice_date ?? null,
            days_outstanding: c.days_outstanding ?? null,
          })),
          suppliers: filteredSuppliers.map(s => ({
            party_name: s.party_name,
            total_invoices: s.total_invoices,
            total_amount: s.total_amount,
            paid_amount: s.paid_amount,
            outstanding_amount: s.outstanding_amount,
            oldest_invoice_date: s.oldest_invoice_date ?? null,
            days_outstanding: s.days_outstanding ?? null,
          })),
        },
        filePath,
      });

      toast.success(`PDF saved to Downloads: ${fileName}`);
    } catch (error) {
      console.error('PDF error:', error);
      toast.error('Failed to generate PDF');
    }
  };

  const handleExport = () => {
    if (filteredCustomers.length === 0 && filteredSuppliers.length === 0) {
      toast.error('No data to export');
      return;
    }

    try {
      const companyName = companyProfile?.company_name || 'Company';
      const routeLabel = selectedRouteId
        ? routes.find(r => r.id === selectedRouteId)?.name || ''
        : 'All Routes';
      const dateLabel = `As on: ${formatDate(asOnDate)}`;

      const buildSheet = (
        data: PartyOutstanding[],
        sheetTitle: string,
        totalLabel: string,
        totalAmt: number
      ) => {
        const rows: any[][] = [];

        // Header block
        rows.push([`${companyName} — PARTY OUTSTANDING REPORT`]);
        rows.push([sheetTitle]);
        rows.push([dateLabel, '', `Route: ${routeLabel}`]);
        rows.push([]);

        // Column headers
        rows.push([
          'Party Name',
          'Invoices',
          'Total Amount',
          'Paid Amount',
          'Outstanding Amount',
          'Oldest Invoice Date',
          'Days Outstanding',
        ]);

        // Data rows
        for (const p of data) {
          rows.push([
            p.party_name,
            p.total_invoices,
            p.total_amount,
            p.paid_amount,
            Math.abs(p.outstanding_amount),
            p.oldest_invoice_date ? formatDate(p.oldest_invoice_date) : '-',
            p.days_outstanding ?? '-',
          ]);
        }

        // Total row
        rows.push([]);
        rows.push([`TOTAL ${totalLabel}`, '', '', '', Math.abs(totalAmt)]);

        const ws = XLSX.utils.aoa_to_sheet(rows);
        ws['!cols'] = [
          { wch: 32 }, // Party Name
          { wch: 10 }, // Invoices
          { wch: 18 }, // Total Amount
          { wch: 18 }, // Paid Amount
          { wch: 22 }, // Outstanding
          { wch: 20 }, // Oldest Invoice
          { wch: 18 }, // Days
        ];
        return ws;
      };

      const wb = XLSX.utils.book_new();

      if (filteredCustomers.length > 0) {
        XLSX.utils.book_append_sheet(
          wb,
          buildSheet(
            filteredCustomers,
            'Receivables (Customers)',
            'RECEIVABLES',
            totalReceivables
          ),
          'Customers'
        );
      }

      if (filteredSuppliers.length > 0) {
        XLSX.utils.book_append_sheet(
          wb,
          buildSheet(
            filteredSuppliers,
            'Payables (Suppliers)',
            'PAYABLES',
            totalPayables
          ),
          'Suppliers'
        );
      }

      const timestamp = new Date().toISOString().split('T')[0];
      const routeSuffix = selectedRouteId
        ? `_${routeLabel.replace(/\s+/g, '_')}`
        : '';
      const fileName = `Party_Outstanding${routeSuffix}_${timestamp}.xlsx`;
      XLSX.writeFile(wb, fileName);

      toast.success(`Exported as ${fileName}`);
    } catch (err) {
      console.error('Export error:', err);
      toast.error('Failed to export Party Outstanding Report');
    }
  };

  const filteredCustomers = selectedRouteId
    ? customers.filter(c => {
        const party = allCustomers.find(ac => ac.name.toUpperCase() === c.party_name.toUpperCase());
        return party?.route_id === selectedRouteId;
      })
    : customers;

  const filteredSuppliers = selectedRouteId
    ? suppliers.filter(s => {
        const party = allSuppliers.find(as => as.name.toUpperCase() === s.party_name.toUpperCase());
        return party?.route_id === selectedRouteId;
      })
    : suppliers;

  const totalReceivables = filteredCustomers.reduce((sum, c) => sum + c.outstanding_amount, 0);
  const totalPayables = filteredSuppliers.reduce((sum, s) => sum + s.outstanding_amount, 0);

  const PartyTable = ({ data, type }: { data: PartyOutstanding[]; type: 'customer' | 'supplier' }) => (
    <table className="w-full">
      <thead className="bg-muted/50 border-b">
        <tr>
          <th className="p-3 text-left text-sm font-semibold">Party Name</th>
          <th className="p-3 text-center text-sm font-semibold">Invoices</th>
          <th className="p-3 text-right text-sm font-semibold">Total Amount</th>
          <th className="p-3 text-right text-sm font-semibold">Paid</th>
          <th className="p-3 text-right text-sm font-semibold">Outstanding</th>
          <th className="p-3 text-center text-sm font-semibold">Days</th>
        </tr>
      </thead>
      <tbody>
        {data.length === 0 ? (
          <tr>
            <td colSpan={6} className="p-8 text-center text-muted-foreground">
              No outstanding {type === 'customer' ? 'receivables' : 'payables'}
            </td>
          </tr>
        ) : (
          data.map((party) => (
            <tr
              key={party.party_id}
              className="border-b hover:bg-muted/30 cursor-pointer"
              onClick={() => handlePartyClick(party, type)}
            >
              <td className="p-3 text-sm font-medium">{party.party_name}</td>
              <td className="p-3 text-center text-sm">
                <span className="px-2 py-1 rounded-full bg-primary/10 text-primary text-xs font-medium">
                  {party.total_invoices}
                </span>
              </td>
              <td className="p-3 text-right font-mono text-sm">
                {money(party.total_amount)}
              </td>
              <td className="p-3 text-right font-mono text-sm">
                {money(party.paid_amount)}
              </td>
              <td className="p-3 text-right font-mono text-sm font-bold">
                <span className={party.outstanding_amount < 0 ? 'text-blue-600' : ''}>
                  {money(Math.abs(party.outstanding_amount))}
                  {party.outstanding_amount < 0 ? (type === 'customer' ? ' Cr' : ' Dr') : ''}
                </span>
              </td>
              <td className="p-3 text-center text-sm">
                {party.days_outstanding ? (
                  <span className="flex items-center gap-1.5 px-2 py-1 rounded border bg-muted/30 text-[10px] font-bold uppercase tracking-wider text-muted-foreground outline-none">
                    <div className={`w-1.5 h-1.5 rounded-full ${party.days_outstanding > 90 ? 'bg-red-500' :
                      party.days_outstanding > 60 ? 'bg-orange-500' :
                        party.days_outstanding > 30 ? 'bg-yellow-500' :
                          'bg-green-500'
                      }`} />
                    {party.days_outstanding}d
                  </span>
                ) : '-'}
              </td>
            </tr>
          ))
        )}
      </tbody>
      <tfoot className="bg-muted/30 border-t-2 border-foreground/20">
        <tr>
          <td colSpan={4} className="p-3 font-bold text-sm">TOTAL</td>
          <td className="p-3 text-right font-mono font-bold text-sm">
            {money(data.reduce((sum, p) => sum + p.outstanding_amount, 0))}
          </td>
          <td></td>
        </tr>
      </tfoot>
    </table>
  );

  return (
    <div className="h-full flex flex-col bg-background">
      {/* Header */}
      <div className="border-b bg-card/50 px-6 py-4 backdrop-blur-sm print:hidden">
        <div className="flex items-center justify-between">
          <div>
            <h1 className="text-xl font-bold">Party Outstanding Report</h1>
            <p className="text-sm text-muted-foreground mt-1">
              Track receivables from customers and payables to suppliers
            </p>
          </div>
          <div className="flex gap-2">
            <Button variant="outline" size="sm" onClick={loadReport}>
              <IconRefresh size={16} />
              Refresh
            </Button>
            <Button
              variant="outline"
              size="sm"
              onClick={handleExport}
              disabled={filteredCustomers.length === 0 && filteredSuppliers.length === 0}
            >
              <IconDownload size={16} />
              Export
            </Button>
            <Button
              variant="outline"
              size="sm"
              onClick={handlePrint}
              disabled={filteredCustomers.length === 0 && filteredSuppliers.length === 0}
            >
              <IconPrinter size={16} />
              Print
            </Button>
          </div>
        </div>

        {/* Filters */}
        <div className="mt-4 flex gap-4 items-end">
          <div className="flex-1 max-w-xs">
            <Label className="text-xs mb-1 block">As On Date</Label>
            <Input
              type="date"
              value={asOnDate}
              onChange={(e) => setAsOnDate(e.target.value)}
              className="h-9"
            />
          </div>
          {routes.length > 0 && (
            <div>
              <Label className="text-xs mb-1 block">Route</Label>
              <Select value={selectedRouteId || 'all'} onValueChange={v => setSelectedRouteId(v === 'all' ? '' : v)}>
                <SelectTrigger className="h-9 w-44">
                  <SelectValue placeholder="All Routes" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="all">All Routes</SelectItem>
                  {routes.map(r => (
                    <SelectItem key={r.id} value={r.id}>{r.name}</SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          )}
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
            <h1 className="text-2xl font-bold">Party Outstanding Report</h1>
            <p className="text-sm text-muted-foreground mt-1">
              As on {formatDate(asOnDate)}
            </p>
          </div>

          {/* Summary Cards */}
          <div className="grid md:grid-cols-2 gap-4">
            <Card className="border-t-4 border-t-muted">
              <CardContent className="p-4">
                <div className="flex items-center justify-between">
                  <div>
                    <p className="text-sm text-muted-foreground">Total Receivables</p>
                    <p className="text-sm text-muted-foreground mt-1">(From Customers)</p>
                  </div>
                  <div className="text-right">
                    <p className="text-2xl font-bold font-mono">
                      {money(totalReceivables)}
                    </p>
                    <p className="text-xs text-muted-foreground mt-1">{filteredCustomers.length} parties</p>
                  </div>
                </div>
              </CardContent>
            </Card>

            <Card className="border-t-4 border-t-muted">
              <CardContent className="p-4">
                <div className="flex items-center justify-between">
                  <div>
                    <p className="text-sm text-muted-foreground">Total Payables</p>
                    <p className="text-sm text-muted-foreground mt-1">(To Suppliers)</p>
                  </div>
                  <div className="text-right">
                    <p className="text-2xl font-bold font-mono">
                      {money(totalPayables)}
                    </p>
                    <p className="text-xs text-muted-foreground mt-1">{filteredSuppliers.length} parties</p>
                  </div>
                </div>
              </CardContent>
            </Card>
          </div>

          {loading ? (
            <div className="flex items-center justify-center h-64">
              <p className="text-muted-foreground">Loading report...</p>
            </div>
          ) : (
            <Tabs defaultValue="customers" className="w-full">
              <TabsList className="grid w-full grid-cols-2">
                <TabsTrigger value="customers" className="gap-2">
                  <IconUserDown size={16} />
                  Customers ({filteredCustomers.length})
                </TabsTrigger>
                <TabsTrigger value="suppliers" className="gap-2">
                  <IconUserUp size={16} />
                  Suppliers ({filteredSuppliers.length})
                </TabsTrigger>
              </TabsList>

              <TabsContent value="customers">
                <Card>
                  <CardContent className="p-0">
                    <PartyTable data={filteredCustomers} type="customer" />
                  </CardContent>
                </Card>
              </TabsContent>

              <TabsContent value="suppliers">
                <Card>
                  <CardContent className="p-0">
                    <PartyTable data={filteredSuppliers} type="supplier" />
                  </CardContent>
                </Card>
              </TabsContent>
            </Tabs>
          )}

          {/* Invoice Details Modal/Section */}
          {selectedParty && (
            <Card className="border-primary">
              <CardContent className="p-0">
                <div className="bg-muted/50 border-b p-4 flex items-center justify-between">
                  <div>
                    <h3 className="font-bold text-lg">{selectedParty.name}</h3>
                    <p className="text-[10px] uppercase font-bold tracking-widest text-muted-foreground mt-0.5">Invoice Details</p>
                  </div>
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => setSelectedParty(null)}
                  >
                    Close
                  </Button>
                </div>
                <div className="p-4">
                  {detailsLoading ? (
                    <div className="text-center py-8 text-muted-foreground">Loading details...</div>
                  ) : invoiceDetails.length === 0 ? (
                    <div className="text-center py-8 text-muted-foreground">No invoice details found</div>
                  ) : (
                    <table className="w-full">
                      <thead className="bg-muted/30 border-b">
                        <tr>
                          <th className="p-2 text-left text-xs font-semibold">Invoice No</th>
                          <th className="p-2 text-left text-xs font-semibold">Date</th>
                          <th className="p-2 text-right text-xs font-semibold">Amount</th>
                          <th className="p-2 text-right text-xs font-semibold">Paid</th>
                          <th className="p-2 text-right text-xs font-semibold">Outstanding</th>
                          <th className="p-2 text-center text-xs font-semibold">Age</th>
                        </tr>
                      </thead>
                      <tbody>
                        {invoiceDetails.map((inv, idx) => (
                          <tr key={idx} className="border-b hover:bg-muted/20">
                            <td className="p-2 text-xs font-mono">{inv.voucher_no}</td>
                            <td className="p-2 text-xs">{formatDate(inv.voucher_date)}</td>
                            <td className="p-2 text-right text-xs font-mono">
                              {money(inv.total_amount)}
                            </td>
                            <td className="p-2 text-right text-xs font-mono">
                              {money(inv.paid_amount)}
                            </td>
                            <td className="p-2 text-right text-xs font-mono font-bold">
                              {money(inv.outstanding_amount)}
                            </td>
                            <td className="p-2 text-center text-xs font-bold text-muted-foreground">{inv.days_outstanding}d</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  )}
                </div>
              </CardContent>
            </Card>
          )}
        </div>
      </div>
    </div>
  );
}
