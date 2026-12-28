import { useEffect, useMemo, useRef, useState, useCallback } from 'react';
import { useDispatch, useSelector } from 'react-redux';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import {
  setSalesCustomer,
  setSalesVoucherDate,
  setSalesReference,
  setSalesNarration,
  setSalesDiscountRate,
  setSalesDiscountAmount,
  setSalesFreightCharge,
  addSalesItem,
  setSalesItems,
  updateSalesItem,
  removeSalesItem,
  setSalesTotals,
  resetSalesForm,
  setSalesLoading,
  setSalesMode,
  setSalesCurrentVoucherId,
  setSalesCurrentVoucherNo,
  setSalesNavigationData,
  setSalesSalespersonId,
  setSalesHasUnsavedChanges,
  setSalesCreatedByName,
  setSalesReturnDraft,
  setActiveSectionWithParams,
  navigateTo,
  setSalesMarginScheme,
  setSalesForexInfo,
  setSalesExchangeRate,
  clearSalesForex,
  createNewSalesTab,
  switchSalesTab,
  closeSalesTab,
} from '@/store';
import type { RootState, AppDispatch } from '@/store';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';
import { Combobox } from '@/components/ui/combobox';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import {
  IconCheck,
  IconX,
  IconPlus,
  IconSettings2,
  IconReceiptRefund,
} from '@tabler/icons-react';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { Switch } from '@/components/ui/switch';
import { Checkbox } from '@/components/ui/checkbox';


// Global Voucher Components & Hooks
import { VoucherPageHeader } from '@/components/voucher/VoucherPageHeader';
import { VoucherShortcutPanel } from '@/components/voucher/VoucherShortcutPanel';
import { VoucherListViewSheet } from '@/components/voucher/VoucherListViewSheet';
// import { usePrint } from '@/hooks/usePrint';
import { useVoucherShortcuts } from '@/hooks/useVoucherShortcuts';

import { useVoucherNavigation } from '@/hooks/useVoucherNavigation';
import { useSyncRefresh } from '@/hooks/useSyncRefresh';
import { VoucherItemsSection, ColumnSettings, VoucherItemsSectionRef } from '@/components/voucher/VoucherItemsSection';
import { VoucherPartyBalance } from '@/components/voucher/VoucherPartyBalance';

import PaymentManagementDialog from '@/components/dialogs/PaymentManagementDialog';
import { usePrint } from '@/hooks/usePrint';
import CustomerDialog from '@/components/dialogs/CustomerDialog';
import ProductDialog from '@/components/dialogs/ProductDialog';
import { Product, ProductGroup, ProductUnitConversion, Unit, Employee, GstTaxSlab, api , triggerManualSync } from '@/lib/tauri';
import { buildProductUnitMap, getDefaultProductUnitId, getProductUnitConversion, getProductUnitRate } from '@/lib/product-units';
import { calculateVoucherDiscounts } from '@/lib/voucher-discount';
import { ShipToPopover, ShipToAddress } from '@/components/voucher/ShipToPopover';
import { ExportDetailsPopover, ExportDetails } from '@/components/voucher/ExportDetailsPopover';
import { PackingDetailsDialog, PackingItemDetail } from '@/components/voucher/PackingDetailsDialog';
import { useCurrencyLabel, useMoney, useForexMoney } from '@/hooks/useMoney';
import { useMultiCurrencyEnabled, useExportBusiness } from '@/hooks/useMultiCurrency';



interface Party {
  id: number;
  name: string;
  type: 'customer' | 'supplier';
  group: string;
  address_line_1?: string;
  phone?: string;
  country?: string;
}

export default function SalesInvoicePage() {
  const dispatch = useDispatch<AppDispatch>();
  const salesState = useSelector((state: RootState) => state.salesInvoice);
  const activeSectionParams = useSelector((state: RootState) => state.app.activeSectionParams);
  const user = useSelector((state: RootState) => state.auth.user);
  const isExportBusiness = useMultiCurrencyEnabled();
  const isExportBusinessType = useExportBusiness();
  const companyProfile = useSelector((state: RootState) => state.companyProfile.profile);
  const money = useMoney();
  const currencyLabel = useCurrencyLabel();
  const forexMoney = useForexMoney(salesState.foreign_currency_code, salesState.foreign_currency_symbol);
  const [products, setProducts] = useState<Product[]>([]);
  const [productUnitConversions, setProductUnitConversions] = useState<ProductUnitConversion[]>([]);
  const [units, setUnits] = useState<Unit[]>([]);
  const [parties, setParties] = useState<Party[]>([]);
  const [employees, setEmployees] = useState<Employee[]>([]);
  const [isInitializing, setIsInitializing] = useState(true);
  const [showShortcuts, setShowShortcuts] = useState(false);
  const [showListView, setShowListView] = useState(false);
  const { print: printVoucher } = usePrint();
  const [productGroups, setProductGroups] = useState<ProductGroup[]>([]);
  const [showCreateProduct, setShowCreateProduct] = useState(false);
  const [newProductName, setNewProductName] = useState('');
  const [creatingProductRowIndex, setCreatingProductRowIndex] = useState<number | null>(null);
  const [showQuickPayment, setShowQuickPayment] = useState(false);
  const [savedInvoiceAmount, setSavedInvoiceAmount] = useState(0);
  const [savedInvoiceId, setSavedInvoiceId] = useState<string | undefined>(undefined);
  const [savedInvoiceNo, setSavedInvoiceNo] = useState<string | undefined>(undefined);
  const [savedInvoiceDate, setSavedInvoiceDate] = useState<string | undefined>(undefined);
  const [savedPartyName, setSavedPartyName] = useState<string>('');
  const [savedIsCashBankParty, setSavedIsCashBankParty] = useState(false);

  // Loaded voucher state for VoucherPartyBalance calculation (when editing an existing voucher)
  const [loadedPartyId, setLoadedPartyId] = useState<number | undefined>(undefined);
  const [loadedInvoiceAmount, setLoadedInvoiceAmount] = useState(0);
  const [loadedInvoiceForeignAmount, setLoadedInvoiceForeignAmount] = useState(0);
  const [voucherSettings, setVoucherSettings] = useState<{ columns: ColumnSettings[], autoPrint?: boolean, showPaymentModal?: boolean, skipToNextRowAfterQty?: boolean, skipToNextRowAfterProduct?: boolean, incrementQtyOnDuplicate?: boolean, taxInclusive?: boolean, enableFreightCharge?: boolean, showProductInfoOnHover?: boolean, showInvoiceProfit?: boolean, profitCostSource?: 'cost_rate' | 'product_master_cost', showShipTo?: boolean, enablePriceCategory?: boolean, priceCategoryFallback?: 'default_sales_rate' | 'show_zero', allowTotalInput?: boolean, autoFocusParty?: boolean, autoFocusProduct?: boolean, requireCustomer?: boolean } | undefined>(undefined);
  const [isTaxInclusive, setIsTaxInclusive] = useState(false);
  const [partyBalance, setPartyBalance] = useState<number | null>(null);
  const [partyForeignBalance, setPartyForeignBalance] = useState<number | null>(null);
  const [gstSlabs, setGstSlabs] = useState<GstTaxSlab[]>([]);
  const [gstDisabled, setGstDisabled] = useState(false);
  const [services, setServices] = useState<any[]>([]);
  const [masterProductsEnabled, setMasterProductsEnabled] = useState(false);
  const [linkedReturnSummary, setLinkedReturnSummary] = useState<{ id: string; total: number; count: number } | null>(null);
  /** Whether Margin Scheme is enabled globally in Tax Settings (controls visibility of the toggle) */
  const [marginSchemeEnabled, setMarginSchemeEnabled] = useState(false);

  // Price Category
  const [priceCategories, setPriceCategories] = useState<{ id: string; name: string }[]>([]);
  const [activePriceCategoryId, setActivePriceCategoryId] = useState<string | null>(null);

  const effectiveSettings = useMemo(() => {
    if (!voucherSettings || !voucherSettings.columns) return voucherSettings;
    if (isExportBusiness && salesState.currency_id) {
      const sym = salesState.foreign_currency_symbol || '$';
      return {
        ...voucherSettings,
        columns: voucherSettings.columns.map(c => {
          if (c.id === 'rate') return { ...c, label: `Rate (${sym})` };
          if (c.id === 'amount') return { ...c, label: `Amount (${sym})` };
          if (c.id === 'total') return { ...c, label: `Total (${sym})` };
          return c;
        })
      };
    }
    return voucherSettings;
  }, [voucherSettings, isExportBusiness, salesState.currency_id, salesState.foreign_currency_symbol]);

  const productUnitsByProduct = useMemo(
    () => buildProductUnitMap(productUnitConversions),
    [productUnitConversions]
  );
  const draftReturnTotal = salesState.returnDraft?.totals.grandTotal || 0;
  const linkedReturnTotal = draftReturnTotal || linkedReturnSummary?.total || 0;
  const linkedReturnCount = salesState.returnDraft?.items.length || linkedReturnSummary?.count || 0;
  const netPayableTotal = Math.max(0, salesState.totals.grandTotal - linkedReturnTotal);

  // ---- Invoice Profit Calculation ----
  // Revenue base: use subtotal minus bill-level discount (taxable base after item & bill discounts, excl. tax)
  // so that profit is compared on the same tax-exclusive footing as purchase cost.
  const profitStats = useMemo(() => {
    if (!voucherSettings?.showInvoiceProfit) return { totalCost: 0, grossProfit: 0, profitPercent: 0 };
    let totalCost = 0;
    salesState.items.forEach(item => {
      if (item.item_type === 'service' || !item.product_id) return; // skip services
      const product = products.find(p => String(p.id) === String(item.product_id));
      if (!product) return;
      const finalQty = item.initial_quantity - item.count * item.deduction_per_unit;
      if (finalQty <= 0) return;
      const unitCost =
        voucherSettings.profitCostSource === 'product_master_cost'
          ? (product.cost ?? product.purchase_rate ?? 0)
          : (product.purchase_rate ?? 0);
      totalCost += finalQty * unitCost;
    });
    // Net Subtotal = subtotal after item discounts minus bill-level discount (excl. tax)
    const netSubtotal = Math.max(0, salesState.totals.subtotal - (salesState.totals.discount || 0));
    // When forex is active, netSubtotal is in foreign currency (e.g. USD). Convert to base currency (INR) for profit calculation.
    const revenueBase = (isExportBusiness && salesState.currency_id)
      ? netSubtotal * salesState.exchange_rate
      : netSubtotal;
    const grossProfit = revenueBase - totalCost;
    const profitPercent = revenueBase > 0
      ? (grossProfit / revenueBase) * 100
      : 0;
    return { totalCost, grossProfit, profitPercent };
  }, [voucherSettings?.showInvoiceProfit, voucherSettings?.profitCostSource, salesState.items, salesState.totals.subtotal, salesState.totals.discount, salesState.currency_id, salesState.exchange_rate, isExportBusiness, products]);

  // Create Customer Shortcut State
  const [showCreateCustomer, setShowCreateCustomer] = useState(false);
  const [newCustomerName, setNewCustomerName] = useState('');

  // Ship To State
  const [shipToMap, setShipToMap] = useState<Record<string, ShipToAddress | undefined>>({});
  const activeShipTo = shipToMap[salesState.activeTabId];
  const setActiveShipTo = (shipTo: ShipToAddress | undefined) => {
    setShipToMap(prev => ({ ...prev, [salesState.activeTabId]: shipTo }));
    dispatch(setSalesHasUnsavedChanges(true));
  };

  // Export Details State
  const [exportDetailsMap, setExportDetailsMap] = useState<Record<string, ExportDetails | undefined>>({});
  const activeExportDetails = exportDetailsMap[salesState.activeTabId];
  const setActiveExportDetails = (details: ExportDetails | undefined) => {
    setExportDetailsMap(prev => ({ ...prev, [salesState.activeTabId]: details }));
    dispatch(setSalesHasUnsavedChanges(true));
  };

  // Packing Details State
  const [packingDetailsMap, setPackingDetailsMap] = useState<Record<string, PackingItemDetail[] | undefined>>({});
  const activePackingDetails = packingDetailsMap[salesState.activeTabId];
  const setActivePackingDetails = (details: PackingItemDetail[] | undefined) => {
    setPackingDetailsMap(prev => ({ ...prev, [salesState.activeTabId]: details }));
    dispatch(setSalesHasUnsavedChanges(true));
  };

  // Custom Orders Integration
  const [customOrdersEnabled, setCustomOrdersEnabled] = useState(false);
  const [linkedCustomOrder, setLinkedCustomOrder] = useState<{ id: string; order_no: string } | null>(null);

  // Auto Round Off State
  const [globalAutoRoundOff, setGlobalAutoRoundOff] = useState(false);
  const [autoRoundOff, setAutoRoundOff] = useState(false);
  const [roundOffAmount, setRoundOffAmount] = useState<number | undefined>(undefined);
  const [roundOffStrategy, setRoundOffStrategy] = useState<'standard' | 'down'>('standard');

  // Refs for focus management
  const formRef = useRef<HTMLFormElement>(null);
  const customerRef = useRef<HTMLDivElement>(null);
  const partyComboRef = useRef<HTMLButtonElement>(null);
  const voucherItemsRef = useRef<VoucherItemsSectionRef>(null);
  const loadingVoucherIdRef = useRef<string | null>(null);

  // Load initial data
  useEffect(() => {
    const loadData = async () => {
      try {
        const [productsData, unitsData, productUnitConversionsData, accountsData, settingsData, groupsData, employeesData, gstSettings, slabsData, servicesData, masterSettingVal, customOrdersSettingVal, roundOffSettingVal, roundOffStrategyVal] = await Promise.all([
          invoke<Product[]>('get_products'),
          invoke<Unit[]>('get_units'),
          invoke<ProductUnitConversion[]>('get_all_product_unit_conversions'),
          invoke<any[]>('get_accounts_by_groups', { groups: ['Accounts Receivable', 'Accounts Payable', 'Cash', 'Bank Account'] }),
          invoke<any>('get_voucher_settings', { voucherType: 'sales_invoice' }),
          invoke<ProductGroup[]>('get_product_groups'),
          invoke<Employee[]>('get_employees'),
          api.gst.getSettings().catch(() => null),
          api.gst.getSlabs().catch(() => [] as GstTaxSlab[]),
          invoke<any[]>('get_services').catch(() => []),
          invoke<string | null>('get_app_setting', { key: 'enable_master_products' }).catch(() => null),
          invoke<string | null>('get_app_setting', { key: 'custom_orders_enabled' }).catch(() => null),
          invoke<string | null>('get_app_setting', { key: 'auto_round_off_vouchers' }).catch(() => null),
          invoke<string | null>('get_app_setting', { key: 'round_off_strategy' }).catch(() => null),
        ]);
        setProducts(productsData);
        setUnits(unitsData);
        setProductUnitConversions(productUnitConversionsData);
        if (settingsData) {
          setVoucherSettings(settingsData);
          setIsTaxInclusive(!!settingsData.taxInclusive);
        }
        setProductGroups(groupsData);
        setEmployees(employeesData.filter((e: Employee) => e.status === 'active'));
        setServices(servicesData);
        setMasterProductsEnabled(masterSettingVal === 'true');
        setCustomOrdersEnabled(customOrdersSettingVal === 'true');
        const isRoundOffDefault = roundOffSettingVal === 'true';
        setGlobalAutoRoundOff(isRoundOffDefault);
        setAutoRoundOff(isRoundOffDefault);
        setRoundOffStrategy(roundOffStrategyVal === 'down' ? 'down' : 'standard');
        // Only show GST columns if GST is enabled for this voucher type (or globally if unset)
        const effectiveGstEnabled = settingsData?.enableTax !== undefined
          ? settingsData.enableTax
          : !!gstSettings?.gst_enabled;
        if (effectiveGstEnabled) {
          setGstSlabs(slabsData);
        }
        setMarginSchemeEnabled(gstSettings?.margin_scheme_enabled === true);

        const combinedParties = accountsData.map(acc => ({
          id: acc.id,
          name: acc.account_name,
          type: acc.account_group === 'Accounts Receivable' ? 'customer' as const : 'supplier' as const,
          group: acc.account_group as string,
          address_line_1: acc.address_line_1 as string | undefined,
          phone: acc.phone as string | undefined,
          country: acc.country as string | undefined,
        }));
        setParties(combinedParties);
      } catch (error) {
        toast.error('Failed to load data');
        console.error(error);
      } finally {
        setIsInitializing(false);
      }
    };

    loadData();
  }, [dispatch]);

  // Re-fetch products + re-check voucher navigation after background cloud sync pulls new data
  useSyncRefresh({
    onProductsChange: useCallback(() => {
      invoke<Product[]>('get_products').then(setProducts).catch(console.error);
      invoke<ProductUnitConversion[]>('get_all_product_unit_conversions').then(setProductUnitConversions).catch(console.error);
      invoke<any[]>('get_accounts_by_groups', { groups: ['Accounts Receivable', 'Accounts Payable', 'Cash', 'Bank Account'] })
        .then((accountsData) => {
          setParties(accountsData.map(acc => ({
            id: acc.id,
            name: acc.account_name,
            type: acc.account_group === 'Accounts Receivable' ? 'customer' as const : 'supplier' as const,
            group: acc.account_group as string,
            address_line_1: acc.address_line_1 as string | undefined,
            phone: acc.phone as string | undefined,
            country: acc.country as string | undefined,
          })));
        })
        .catch(console.error);
    }, []),
    onVouchersChange: useCallback(() => {
      // Refresh navigation arrows so vouchers created on other devices appear
      if (salesState.currentVoucherId) {
        Promise.all([
          invoke<string | null>('get_previous_voucher_id', { voucherType: 'sales_invoice', currentId: salesState.currentVoucherId }),
          invoke<string | null>('get_next_voucher_id', { voucherType: 'sales_invoice', currentId: salesState.currentVoucherId }),
        ]).then(([prevId, nextId]) => {
          dispatch(setSalesNavigationData({
            hasPrevious: prevId !== null,
            hasNext: nextId !== null,
            previousId: prevId,
            nextId: nextId,
          }));
        }).catch(console.error);
      }
    }, [salesState.currentVoucherId, dispatch]),
  });

  // Load price categories once (only if feature enabled)
  useEffect(() => {
    if (voucherSettings?.enablePriceCategory) {
      invoke<{ id: string; name: string }[]>('list_price_categories')
        .then(setPriceCategories)
        .catch(console.error);
    }
  }, [voucherSettings?.enablePriceCategory]);

  useEffect(() => {
    if (salesState.mode === 'new' && !salesState.currentVoucherId) {
      setIsTaxInclusive(!!voucherSettings?.taxInclusive);
    }
  }, [salesState.mode, salesState.currentVoucherId, voucherSettings?.taxInclusive]);

  // Auto-focus party or product when opening a new voucher (if setting enabled)
  useEffect(() => {
    if (salesState.mode === 'new' && !salesState.currentVoucherId) {
      const shouldFocusProduct = voucherSettings?.autoFocusProduct ?? (!voucherSettings?.autoFocusParty);
      if (shouldFocusProduct) {
        requestAnimationFrame(() => {
          voucherItemsRef.current?.focusFirstProduct();
        });
      } else if (voucherSettings?.autoFocusParty) {
        requestAnimationFrame(() => {
          partyComboRef.current?.focus();
        });
      }
    }
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [salesState.mode, salesState.currentVoucherId, voucherSettings?.autoFocusParty, voucherSettings?.autoFocusProduct]);

  // Lookup linked custom order for current sales voucher (if feature enabled)
  useEffect(() => {
    if (salesState.mode === 'viewing' && salesState.currentVoucherId && customOrdersEnabled) {
      invoke<any | null>('get_custom_order_by_invoice', { invoiceId: salesState.currentVoucherId })
        .then(order => {
          if (order) {
            setLinkedCustomOrder({ id: order.id, order_no: order.order_no });
          } else {
            setLinkedCustomOrder(null);
          }
        })
        .catch(() => setLinkedCustomOrder(null));
    } else {
      setLinkedCustomOrder(null);
    }
  }, [salesState.mode, salesState.currentVoucherId, customOrdersEnabled]);

  // Clear savedInvoice context when navigating to a different voucher (so we don't hold onto stale IDs)
  useEffect(() => {
    if (salesState.currentVoucherId) {
      setSavedInvoiceId(undefined);
      setSavedInvoiceNo(undefined);
      setSavedInvoiceDate(undefined);
      setSavedInvoiceAmount(0);
      setSavedPartyName('');
      setSavedIsCashBankParty(false);
    }
  }, [salesState.currentVoucherId]);

  // Sync partyBalance and forex info when customer_id changes (combobox select, tab switch, default selection, load saved)
  useEffect(() => {
    const fetchPartyData = async () => {
      if (salesState.form.customer_id && salesState.form.customer_id !== 0) {
        setPartyBalance(null);
        setPartyForeignBalance(null);
        // 1. Fetch balance
        try {
          const info = await invoke<{ base_balance: number; foreign_balance: number }>('get_account_balance_info', { accountId: salesState.form.customer_id });
          setPartyBalance(info.base_balance);
          setPartyForeignBalance(info.foreign_balance);
        } catch (err) {
          console.error("Failed to fetch customer balance:", err);
          setPartyBalance(null);
          setPartyForeignBalance(null);
        }

        // 2. Fetch currency info
        try {
          const currencyInfo = await invoke<{ id: string; code: string; name: string; symbol: string } | null>(
            'get_party_currency_info',
            { partyId: salesState.form.customer_id }
          );
          if (currencyInfo) {
            dispatch(setSalesForexInfo({ currency_id: currencyInfo.id, code: currencyInfo.code, symbol: currencyInfo.symbol }));
          } else {
            dispatch(clearSalesForex());
          }
        } catch (err) {
          console.error("Failed to fetch party currency info:", err);
          dispatch(clearSalesForex());
        }
      } else {
        setPartyBalance(null);
        setPartyForeignBalance(null);
        dispatch(clearSalesForex());
      }
    };

    fetchPartyData();
  }, [salesState.form.customer_id, dispatch]);

  // When customer changes, fetch their default price category (if feature enabled)
  useEffect(() => {
    if (!voucherSettings?.enablePriceCategory) return;
    if (!salesState.form.customer_id || String(salesState.form.customer_id) === '0') {
      setActivePriceCategoryId(null);
      return;
    }
    invoke<string | null>('get_account_price_category', { accountId: String(salesState.form.customer_id) })
      .then(catId => setActivePriceCategoryId(catId || null))
      .catch(console.error);
  }, [salesState.form.customer_id, voucherSettings?.enablePriceCategory]);

  // Helper to resolve rate for a product & unit considering active price category
  const resolveProductRate = async (productId: string, unitId: string | null | undefined, priceCatId: string | null): Promise<number> => {
    const product = products.find((p) => String(p.id) === String(productId));
    if (!product) return 0;

    const productConversions = productUnitsByProduct[String(product.id)];
    const defaultUnitId = unitId || getDefaultProductUnitId(
      productConversions,
      'sale',
      product.unit_id
    );
    const fallbackRate = getProductUnitRate(
      productConversions,
      defaultUnitId,
      'sale',
      product.sales_rate || 0
    );

    if (priceCatId && voucherSettings?.enablePriceCategory) {
      try {
        const catRate = await invoke<number | null>('get_price_for_product_unit', {
          priceCategoryId: priceCatId,
          productId: String(product.id),
          unitId: defaultUnitId || String(product.unit_id),
        });
        if (catRate !== null) {
          return catRate;
        } else if (voucherSettings.priceCategoryFallback === 'show_zero') {
          return 0;
        }
      } catch (err) {
        console.error('[PriceCategory] lookup error:', err);
      }
    }

    return fallbackRate;
  };

  // Sync existing invoice items' rates for a given price category
  const syncItemRatesForCategory = async (priceCatId: string | null, isMountedCheck?: () => boolean) => {
    if (!voucherSettings?.enablePriceCategory) return;
    if (salesState.items.length === 0) return;

    let changed = false;
    const updatedItems = await Promise.all(
      salesState.items.map(async (item) => {
        if (item.item_type !== 'product' || !item.product_id) return item;
        const newRate = await resolveProductRate(
          String(item.product_id),
          item.unit_id,
          priceCatId
        );
        if (newRate !== item.rate) {
          changed = true;
          return { ...item, rate: newRate };
        }
        return item;
      })
    );

    if ((!isMountedCheck || isMountedCheck()) && changed) {
      updatedItems.forEach((item, index) => {
        if (item.rate !== salesState.items[index]?.rate) {
          dispatch(updateSalesItem({ index, data: { rate: item.rate } }));
        }
      });
      updateTotalsWithItems(updatedItems);
    }
  };

  // Sync existing invoice items' rates whenever activePriceCategoryId changes (new vouchers only,
  // so already-saved vouchers preserve their stored rates when viewed or edited)
  useEffect(() => {
    if (!voucherSettings?.enablePriceCategory) return;
    if (salesState.mode !== 'new' || salesState.loading) return;
    if (salesState.items.length === 0) return;

    let isMounted = true;
    syncItemRatesForCategory(activePriceCategoryId, () => isMounted);

    return () => { isMounted = false; };
  }, [activePriceCategoryId, voucherSettings?.enablePriceCategory, salesState.mode, salesState.loading, products, productUnitsByProduct]);

  // Default Party Selection Effect
  useEffect(() => {
    if (salesState.mode === 'new' && salesState.form.customer_id === 0 && parties.length > 0) {
      // Default to "Cash Sale" account if available, otherwise first party
      const cashSaleAccount = parties.find(p => p.name === 'Cash');
      const defaultParty = cashSaleAccount || parties[0];

      if (defaultParty) {
        dispatch(setSalesCustomer({
          id: defaultParty.id,
          name: defaultParty.name,
          type: defaultParty.type
        }));
      }
    }
  }, [salesState.mode, salesState.form.customer_id, parties, dispatch]);

  // Auto-add first line if empty and in new mode
  useEffect(() => {
    if (salesState.mode === 'new' && salesState.items.length === 0 && products.length > 0) {
      handleAddItem();
    }
  }, [salesState.mode, products.length, salesState.items.length]);

  const handleAddItem = (insertAt?: number) => {
    // Get defaults from settings
    const getDesc = (id: string) => {
      const col = voucherSettings?.columns.find(c => c.id === id);
      if (col && col.defaultValue !== undefined && col.defaultValue !== "") {
        return col.defaultValue;
      }
      // Hardcoded defaults if not in settings or empty
      if (id === 'count') return 1;
      if (id === 'deduction') return 1.0;
      return 0;
    };

    // Helper to safely parse
    const parseNum = (val: string | number) => typeof val === 'string' ? parseFloat(val) || 0 : val;

    dispatch(
      addSalesItem({
        insertAt,
        product_id: 0,
        product_name: '',
        description: '',
        initial_quantity: parseNum(getDesc('quantity') as string | number),
        count: parseNum(getDesc('count') as string | number) || 1, // Fallback to 1 if 0/undefined
        deduction_per_unit: parseNum(getDesc('deduction') as string | number),
        rate: parseNum(getDesc('rate') as string | number),
        tax_rate: parseNum(getDesc('tax_rate') as string | number),
        discount_percent: 0,
        discount_amount: 0,
      })
    );
  };

  const handleRemoveItem = (index: number) => {
    if (salesState.items.length === 1) {
      toast.error('At least one item is required');
      return;
    }
    const updatedItems = salesState.items.filter((_, i) => i !== index);
    dispatch(removeSalesItem(index));
    updateTotalsWithItems(updatedItems);
    dispatch(setSalesHasUnsavedChanges(true));
  };

  const handleUpdateItem = (index: number, field: string, value: any, options?: { initialQuantity?: number }) => {
    let finalValue = value;

    if (field === 'product_id') {
      const product = products.find((p) => String(p.id) === String(value));
      if (product) {
        const productId = String(product.id);
        const productConversions = productUnitsByProduct[productId];
        const defaultUnitId = getDefaultProductUnitId(
          productConversions,
          'sale',
          product.unit_id
        );
        const rate = getProductUnitRate(
          productConversions,
          defaultUnitId,
          'sale',
          product.sales_rate || 0
        );
        finalValue = value;
        const isMarginDefault = product.is_margin_scheme_default === 1;
        const willBeMarginInvoice = salesState.form.is_margin_scheme_invoice || isMarginDefault;

        if (isMarginDefault && !salesState.form.is_margin_scheme_invoice) {
          dispatch(setSalesMarginScheme(true));
        }

        // Deduction precedence: Product > Voucher default
        const getVoucherDefaultDeduction = () => {
          const col = voucherSettings?.columns.find(c => c.id === 'deduction');
          if (col && col.defaultValue !== undefined && col.defaultValue !== "") {
            const parsed = typeof col.defaultValue === 'string' ? parseFloat(col.defaultValue) : col.defaultValue;
            return isNaN(parsed) ? 1.0 : parsed;
          }
          return 1.0;
        };

        const resolvedDeduction = (product.sales_deduction && product.sales_deduction > 0)
          ? product.sales_deduction
          : getVoucherDefaultDeduction();

        // If a price category is active, look up the category rate asynchronously
        const resolveRate = async () => {
          let resolvedRate = rate;
          if (activePriceCategoryId && voucherSettings?.enablePriceCategory) {
            try {
              const lookupArgs = {
                priceCategoryId: activePriceCategoryId,
                productId: String(product.id),
                unitId: defaultUnitId || String(product.unit_id),
              };
              console.log('[PriceCategory] lookup args:', lookupArgs);
              const catRate = await invoke<number | null>('get_price_for_product_unit', lookupArgs);
              console.log('[PriceCategory] result:', catRate);
              if (catRate !== null) {
                resolvedRate = catRate;
              } else if (voucherSettings.priceCategoryFallback === 'show_zero') {
                resolvedRate = 0;
              }
              // else: fallback = default_sales_rate => keep resolvedRate = rate
            } catch (err) {
              console.error('[PriceCategory] lookup error:', err);
              // silent fail — use product default
            }
          }

          const currentItem = salesState.items[index];
          const initialQty = options?.initialQuantity !== undefined ? options.initialQuantity : currentItem.initial_quantity;
          const currentCount = currentItem.count ?? 1;
          const grossAmount = (initialQty - currentCount * resolvedDeduction) * resolvedRate;
          let discountAmount = currentItem.discount_amount;
          let discountPercent = currentItem.discount_percent;
          if (currentItem.discount_type === 'percent' && currentItem.discount_percent > 0) {
            discountAmount = parseFloat(((grossAmount * currentItem.discount_percent) / 100).toFixed(2));
          } else if (grossAmount > 0 && discountAmount > 0) {
            discountPercent = parseFloat(((discountAmount / grossAmount) * 100).toFixed(2));
          }

          const updatedItems = [...salesState.items];
          const updatedItemData = {
            item_type: 'product' as const,
            product_id: value,
            service_id: null,
            product_name: product.name,
            unit_id: defaultUnitId,
            rate: resolvedRate,
            deduction_per_unit: resolvedDeduction,
            discount_amount: discountAmount,
            discount_percent: discountPercent,
            ...(willBeMarginInvoice ? { purchase_cost: product.purchase_rate || 0 } : {}),
            ...(options?.initialQuantity !== undefined ? { initial_quantity: options.initialQuantity } : {}),
          };
          updatedItems[index] = {
            ...updatedItems[index],
            ...updatedItemData,
          };
          dispatch(
            updateSalesItem({
              index,
              data: updatedItemData,
            })
          );
          updateTotalsWithItems(updatedItems);
          dispatch(setSalesHasUnsavedChanges(true));
        };
        resolveRate();
        return;
      }
    }

    if (field === 'service_id') {
      const service = services.find((s) => String(s.id) === String(value));
      if (service) {
        finalValue = value;
        const updatedItems = [...salesState.items];
        updatedItems[index] = {
          ...updatedItems[index],
          item_type: 'service',
          service_id: value,
          product_id: 0,
          product_name: service.name,
          unit_id: service.unit_id || null,
          hsn_sac_code: service.hsn_sac_code || '',
          gst_slab_id: service.gst_slab_id || '',
          rate: service.sales_rate || 0,
        };
        dispatch(
          updateSalesItem({
            index,
            data: {
              item_type: 'service',
              service_id: value,
              product_id: 0,
              product_name: service.name,
              unit_id: service.unit_id || null,
              hsn_sac_code: service.hsn_sac_code || '',
              gst_slab_id: service.gst_slab_id || '',
              rate: service.sales_rate || 0,
            },
          })
        );
        updateTotalsWithItems(updatedItems);
        dispatch(setSalesHasUnsavedChanges(true));
        return;
      }
    }

    if (field === 'unit_id') {
      const currentItem = salesState.items[index];
      const productId = String(currentItem.product_id);
      const product = products.find((p) => String(p.id) === productId);
      if (product) {
        finalValue = value;
        const resolveUnitRate = async () => {
          const rate = await resolveProductRate(productId, value, activePriceCategoryId);
          const updatedItems = [...salesState.items];
          updatedItems[index] = {
            ...updatedItems[index],
            unit_id: value,
            rate
          };
          dispatch(updateSalesItem({ index, data: { unit_id: value, rate } }));
          updateTotalsWithItems(updatedItems);
          dispatch(setSalesHasUnsavedChanges(true));
        };
        resolveUnitRate();
        return;
      }
    }

    const updatedItems = [...salesState.items];
    let item = { ...updatedItems[index], [field]: finalValue };

    // Discount Logic Sync
    if (field === 'discount_percent') {
      const grossAmount = (item.initial_quantity - item.count * item.deduction_per_unit) * item.rate;
      item.discount_type = 'percent';
      item.discount_amount = parseFloat(((grossAmount * (finalValue as number)) / 100).toFixed(2));
    } else if (field === 'discount_amount') {
      const grossAmount = (item.initial_quantity - item.count * item.deduction_per_unit) * item.rate;
      item.discount_type = 'amount';
      item.discount_percent = grossAmount > 0 ? parseFloat(((finalValue as number / grossAmount) * 100).toFixed(2)) : 0;
    } else if (field === 'rate' || field === 'initial_quantity' || field === 'count' || field === 'deduction_per_unit') {
      const grossAmount = (item.initial_quantity - item.count * item.deduction_per_unit) * item.rate;
      if (item.discount_type === 'percent' && item.discount_percent > 0) {
        item.discount_amount = parseFloat(((grossAmount * item.discount_percent) / 100).toFixed(2));
      } else if (grossAmount > 0 && item.discount_amount) {
        item.discount_percent = parseFloat(((item.discount_amount / grossAmount) * 100).toFixed(2));
      }
    }

    updatedItems[index] = item;
    dispatch(updateSalesItem({ index, data: item }));
    updateTotalsWithItems(updatedItems);
    dispatch(setSalesHasUnsavedChanges(true));
  };

  const updateTotalsWithItems = (
    items: typeof salesState.items,
    discountRate?: number,
    discountAmount?: number,
    isMarginSchemeOverride?: boolean,
    isGstDisabledOverride?: boolean,
    freightCharge?: number,
    autoRoundOffOverride?: boolean,
    manualRoundOffOverride?: number
  ) => {
    const isGstDisabledEffective = isGstDisabledOverride !== undefined ? isGstDisabledOverride : gstDisabled;

    // Slab-aware GST resolution
    const productMap: Record<string, Product> = {};
    products.forEach(p => { productMap[String(p.id)] = p; });
    const slabMap: Record<string, GstTaxSlab> = {};
    gstSlabs.forEach(s => { slabMap[s.id] = s; });

    const resolveItemGstRate = (item: typeof salesState.items[number]) => {
      if (isGstDisabledEffective) return 0;
      if (typeof item.resolved_gst_rate === 'number' && item.resolved_gst_rate > 0) {
        return item.resolved_gst_rate;
      }

      if (item.gst_slab_id) {
        const savedSlab = slabMap[item.gst_slab_id];
        if (savedSlab) {
          return savedSlab.is_dynamic === 1
            ? (item.rate <= savedSlab.threshold ? savedSlab.below_rate : savedSlab.above_rate)
            : savedSlab.fixed_rate;
        }
      }

      const product = productMap[String(item.product_id)];
      if (product?.gst_slab_id) {
        const slab = slabMap[product.gst_slab_id];
        if (slab) {
          return slab.is_dynamic === 1
            ? (item.rate <= slab.threshold ? slab.below_rate : slab.above_rate)
            : slab.fixed_rate;
        }
      }

      return item.tax_rate || 0;
    };

    // Use the override if provided (needed when toggling margin scheme before React re-renders)
    const isMarginScheme = isMarginSchemeOverride !== undefined
      ? isMarginSchemeOverride
      : salesState.form.is_margin_scheme_invoice;

    const effectiveFreight = freightCharge !== undefined ? freightCharge : (salesState.form.freight_charge || 0);
    const effectiveAutoRoundOff = autoRoundOffOverride !== undefined ? autoRoundOffOverride : autoRoundOff;
    const effectiveRoundOffAmount = manualRoundOffOverride !== undefined ? manualRoundOffOverride : roundOffAmount;

    const calculation = calculateVoucherDiscounts(items, {
      discountRate:
        discountRate !== undefined
          ? discountRate
          : discountAmount !== undefined
            ? undefined
            : (salesState.form.discount_rate || undefined),
      discountAmount:
        discountAmount !== undefined
          ? discountAmount
          : discountRate !== undefined
            ? undefined
            : (salesState.form.discount_amount || undefined),
      freightCharge: effectiveFreight,
      autoRoundOff: effectiveAutoRoundOff,
      manualRoundOff: effectiveRoundOffAmount,
      roundOffStrategy,
      taxInclusive: isTaxInclusive,
      resolveGstRate: resolveItemGstRate,
      isMarginScheme,
    });

    dispatch(setSalesDiscountRate(calculation.discountRate));
    dispatch(setSalesDiscountAmount(calculation.discountAmount));
    dispatch(setSalesFreightCharge(effectiveFreight));
    dispatch(setSalesTotals({
      subtotal: calculation.subtotal,
      discount: calculation.discountAmount,
      tax: calculation.tax,
      roundOff: calculation.roundOff,
      grandTotal: calculation.grandTotal
    }));
  };

  useEffect(() => {
    if (!isInitializing && salesState.items.length > 0) {
      updateTotalsWithItems(salesState.items);
    }
  }, [gstDisabled]);

  // Ref to track if auto-print is pending after payment dialog
  const autoPrintPending = useRef(false);

  const buildSalesReturnDraftPayload = () => (salesState.returnDraft?.items || []).map(item => ({
    item_type: 'product',
    product_id: item.product_id || null,
    service_id: null,
    unit_id: item.unit_id || null,
    description: item.description || item.product_name || '',
    initial_quantity: item.initial_quantity,
    count: item.count,
    deduction_per_unit: item.deduction_per_unit,
    rate: item.rate,
    tax_rate: item.tax_rate,
    discount_percent: item.discount_percent || null,
    discount_amount: item.discount_amount || null,
    remarks: null,
  }));

  const handleSubmit = async (e?: React.FormEvent) => {
    e?.preventDefault();

    if (salesState.items.length === 0) {
      toast.error('Add at least one item');
      return;
    }

    // Validate each item
    const hasInvalidItems = salesState.items.some(item => {
      const isService = item.item_type === 'service';
      const finalQty = item.initial_quantity - item.count * item.deduction_per_unit;
      if (isService) return !item.service_id || finalQty <= 0 || item.rate <= 0;
      return !item.product_id || finalQty <= 0 || item.rate <= 0;
    });

    if (hasInvalidItems) {
      toast.error('All items must have a product/service selected, a positive final quantity, and a non-zero rate');
      return;
    }

    if (!salesState.form.customer_id) {
      toast.error('Select a party');
      return;
    }

    if (voucherSettings?.requireCustomer) {
      const selectedParty = parties.find(p => p.id === salesState.form.customer_id);
      const isCashOrBank = selectedParty?.group === 'Cash' || selectedParty?.group === 'Bank Account' || ['cash', 'bank'].includes(selectedParty?.name.trim().toLowerCase() || '');
      if (!selectedParty || isCashOrBank) {
        toast.error('Please select a customer. Cash and Bank accounts are not allowed to save a sales voucher.');
        return;
      }
    }

    try {
      dispatch(setSalesLoading(true));
      if (salesState.mode === 'editing' && salesState.currentVoucherId) {
        await invoke('update_sales_invoice', {
          id: salesState.currentVoucherId,
          invoice: {
            customer_id: salesState.form.customer_id,
            salesperson_id: salesState.form.salesperson_id || null,
            currency_id: isExportBusiness ? salesState.currency_id : null,
            exchange_rate: isExportBusiness && salesState.currency_id ? salesState.exchange_rate : 1.0,
            party_type: salesState.form.party_type,
            voucher_date: salesState.form.voucher_date,
            reference: salesState.form.reference || null,
            narration: salesState.form.narration || null,
            discount_rate: salesState.form.discount_rate || null,
            discount_amount: salesState.form.discount_amount || null,
            freight_charge: salesState.form.freight_charge || null,
            round_off: salesState.totals.roundOff || null,
            items: salesState.items.map(item => ({
              id: item.id?.startsWith('loaded-') ? item.id.replace('loaded-', '') : (item.id || null),
              item_type: item.item_type || 'product',
              product_id: item.item_type === 'service' ? null : (item.product_id || null),
              service_id: item.item_type === 'service' ? (item.service_id || null) : null,
              unit_id: item.unit_id || null,
              description: item.description,
              initial_quantity: item.initial_quantity,
              count: item.count,
              deduction_per_unit: item.deduction_per_unit,
              rate: item.rate,
              tax_rate: item.tax_rate,
              discount_percent: item.discount_percent || null,
              discount_amount: item.discount_amount || null,
              purchase_cost: item.purchase_cost ?? 0,
            })),
            tax_inclusive: isTaxInclusive,
            gst_disabled: gstDisabled,
            is_margin_scheme_invoice: salesState.form.is_margin_scheme_invoice,
            return_items: buildSalesReturnDraftPayload(),
            ship_to: activeShipTo,
            export_details: activeExportDetails,
            packing_details: activePackingDetails,
          },
        });
        toast.success('Sales invoice updated successfully');
        triggerManualSync(null, false).catch(console.error);

        toast.success('Sales invoice updated successfully');

        // Prepare state for Payment Dialog & Print (persist before reset)
        setSavedInvoiceId(salesState.currentVoucherId);
        setSavedInvoiceNo(salesState.currentVoucherNo);
        setSavedInvoiceDate(salesState.form.voucher_date);
        setSavedInvoiceAmount(netPayableTotal);
        const customer = parties.find(p => p.id === salesState.form.customer_id);
        setSavedPartyName(customer?.name || 'Cash');

        // Check if party is a Cash or Bank account
        const isCashBankParty = customer?.group === 'Cash' || customer?.group === 'Bank Account';
        setSavedIsCashBankParty(isCashBankParty);

        // Always show payment dialog on edit (for Cash parties: allows split; for regular: normal payment)
        if (voucherSettings?.autoPrint) {
          autoPrintPending.current = true;
        }
        setShowQuickPayment(true);
      } else {
        const newInvoiceId = await invoke<string>('create_sales_invoice', {
          invoice: {
            customer_id: salesState.form.customer_id,
            salesperson_id: salesState.form.salesperson_id || null,
            currency_id: isExportBusiness ? salesState.currency_id : null,
            exchange_rate: isExportBusiness && salesState.currency_id ? salesState.exchange_rate : 1.0,
            party_type: salesState.form.party_type,
            voucher_date: salesState.form.voucher_date,
            reference: salesState.form.reference || null,
            narration: salesState.form.narration || null,
            discount_rate: salesState.form.discount_rate || null,
            discount_amount: salesState.form.discount_amount || null,
            freight_charge: salesState.form.freight_charge || null,
            round_off: salesState.totals.roundOff || null,
            items: salesState.items.map(item => ({
              id: item.id?.startsWith('loaded-') ? item.id.replace('loaded-', '') : (item.id || null),
              item_type: item.item_type || 'product',
              product_id: item.item_type === 'service' ? null : (item.product_id || null),
              service_id: item.item_type === 'service' ? (item.service_id || null) : null,
              unit_id: item.unit_id || null,
              description: item.description,
              initial_quantity: item.initial_quantity,
              count: item.count,
              deduction_per_unit: item.deduction_per_unit,
              rate: item.rate,
              tax_rate: item.tax_rate,
              discount_percent: item.discount_percent || null,
              discount_amount: item.discount_amount || null,
              purchase_cost: item.purchase_cost ?? 0,
            })),
            user_id: user?.id.toString(),
            tax_inclusive: isTaxInclusive,
            gst_disabled: gstDisabled,
            is_margin_scheme_invoice: salesState.form.is_margin_scheme_invoice,
            return_items: buildSalesReturnDraftPayload(),
            ship_to: activeShipTo,
            export_details: activeExportDetails,
            packing_details: activePackingDetails,
          },
        });
        toast.success('Sales invoice created successfully');
        triggerManualSync(null, false).catch(console.error);

        // Auto-prompt for payment after creating invoice
        setSavedInvoiceAmount(netPayableTotal);
        setSavedInvoiceId(newInvoiceId);
        setSavedInvoiceDate(salesState.form.voucher_date);

        // Fetch new invoice to get the generated voucher number
        const newInvoice = await invoke<any>('get_sales_invoice', { id: newInvoiceId });
        setSavedInvoiceNo(newInvoice.voucher_no);

        const customer = parties.find(p => p.id === salesState.form.customer_id);
        const partyName = customer?.name || 'Cash';
        setSavedPartyName(partyName);

        // Check if party is a Cash or Bank account
        const isCashBankParty = customer?.group === 'Cash' || customer?.group === 'Bank Account';
        setSavedIsCashBankParty(isCashBankParty);

        // Respect showPaymentModal setting for ALL party types including Cash/Bank
        const shouldShowPaymentModal = voucherSettings?.showPaymentModal !== false;

        if (shouldShowPaymentModal) {
          if (voucherSettings?.autoPrint) {
            autoPrintPending.current = true;
          }
          setShowQuickPayment(true);
        } else {
          // Payment modal disabled: invoice remains unpaid (auto-paid for Cash parties by backend or stays unpaid)
          if (voucherSettings?.autoPrint) {
            setTimeout(() => printVoucher({ voucherId: newInvoiceId, voucherType: 'sales_invoice', filename: newInvoice.voucher_no }), 100);
          }
        }
      }

      dispatch(setSalesHasUnsavedChanges(false));
      handleNewInvoice(true);
    } catch (error: any) {
      toast.error(`Failed to save sales invoice: ${error?.message || error}`);
      console.error(error);
    } finally {
      dispatch(setSalesLoading(false));
    }
  };


  const loadQuotationForConversion = async (id: string) => {
    try {
      dispatch(setSalesLoading(true));
      dispatch(setSalesHasUnsavedChanges(true)); // Mark as unsaved
      dispatch(setSalesMode('editing'));

      // Fetch header and items using quotation commands
      const quotation = await invoke<any>('get_sales_quotation', { id });
      const items = await invoke<any[]>('get_sales_quotation_items', { voucherId: id });

      dispatch(resetSalesForm()); // Clear right before hydrating to avoid race conditions with auto-add

      // Populate Form
      dispatch(setSalesCustomer({ id: quotation.customer_id, name: quotation.customer_name, type: 'customer' }));
      invoke<number>('get_account_balance', { accountId: quotation.customer_id })
        .then(bal => setPartyBalance(bal))
        .catch(console.error);
      
      // Use current date for the new invoice, keep quotation number as reference
      dispatch(setSalesReference(quotation.voucher_no || ''));
      dispatch(setSalesSalespersonId(quotation.salesperson_id || undefined));
      dispatch(setSalesNarration(quotation.narration || ''));
      dispatch(setSalesDiscountRate(quotation.discount_rate || 0));
      dispatch(setSalesDiscountAmount(quotation.discount_amount || 0));
      dispatch(setSalesFreightCharge(quotation.freight_charge || 0));
      
      const loadedTaxInclusive = Boolean(quotation.tax_inclusive);
      setIsTaxInclusive(loadedTaxInclusive);
      setLinkedReturnSummary(null);
      dispatch(setSalesReturnDraft(undefined));

      // Populate Items
      const mappedQuotationLines = items.map(item => {
        const storedGstRate = item.resolved_gst_rate || item.tax_rate || 0;
        const displayRate = loadedTaxInclusive
          ? item.rate * (1 + (storedGstRate / 100))
          : item.rate;
        return {
          item_type: item.item_type || (item.service_id ? 'service' : 'product'),
          product_id: item.product_id || 0,
          service_id: item.service_id || null,
          product_code: item.product_code,
          product_name: item.product_name || item.description,
          description: item.description || item.product_name || '',
          unit_id: item.unit_id,
          hsn_sac_code: item.hsn_sac_code,
          gst_slab_id: item.gst_slab_id,
          tax_rate: storedGstRate,
          rate: displayRate,
          initial_quantity: item.initial_quantity,
          deduction_per_unit: item.deduction_per_unit,
          count: item.count,
          discount_percent: item.discount_percent || 0,
          discount_amount: item.discount_amount || 0,
          resolved_gst_rate: storedGstRate,
        };
      });
      dispatch(setSalesItems(mappedQuotationLines as any));

      const loadedRoundOff = typeof (quotation as any).round_off === 'number' ? (quotation as any).round_off : 0;
      const hasRoundOff = Math.abs(loadedRoundOff) > 0.0001 || globalAutoRoundOff;
      setAutoRoundOff(hasRoundOff);
      setRoundOffAmount(Math.abs(loadedRoundOff) > 0.0001 ? loadedRoundOff : undefined);

      dispatch(setSalesTotals({
        subtotal: quotation.grand_total - quotation.tax_amount - loadedRoundOff + (quotation.discount_amount || 0) - (quotation.freight_charge || 0),
        discount: quotation.discount_amount || 0,
        tax: quotation.tax_amount,
        roundOff: loadedRoundOff,
        grandTotal: quotation.grand_total,
      }));

      if (quotation.metadata) {
        try {
          const meta = JSON.parse(quotation.metadata);
          if (meta.ship_to) {
            setShipToMap(prev => ({ ...prev, [salesState.activeTabId]: meta.ship_to }));
          }
          if (meta.export_details) {
            setExportDetailsMap(prev => ({ ...prev, [salesState.activeTabId]: meta.export_details }));
          }
        } catch (e) {
          console.error("Failed to parse quotation metadata", e);
        }
      }
      
      // Clear the param so it doesn't trigger on every mount
      dispatch(setActiveSectionWithParams({ section: 'sales', params: undefined }));
      toast.success("Quotation converted to Invoice format");

    } catch (e) {
      console.error(e);
      toast.error("Failed to load quotation for conversion");
    } finally {
      dispatch(setSalesLoading(false));
    }
  };

  const loadVoucher = async (id: string) => {
    if (loadingVoucherIdRef.current === id) return;
    loadingVoucherIdRef.current = id;
    try {
      dispatch(setSalesLoading(true));
      dispatch(setSalesHasUnsavedChanges(false));
      dispatch(clearSalesForex());

      // Fetch header and items using existing commands
      const invoice = await invoke<any>('get_sales_invoice', { id });
      const items = await invoke<any[]>('get_sales_invoice_items', { voucherId: id });

      // Set the actual voucher number
      dispatch(setSalesCurrentVoucherNo(invoice.voucher_no));

      // Populate Form
      dispatch(setSalesCustomer({ id: invoice.customer_id, name: invoice.customer_name, type: 'customer' })); // Assuming customer only for now
      invoke<number>('get_account_balance', { accountId: invoice.customer_id })
        .then(bal => setPartyBalance(bal))
        .catch(console.error);
      setLoadedInvoiceAmount(invoice.grand_total || 0);
      setLoadedInvoiceForeignAmount(invoice.foreign_total || 0);
      setLoadedPartyId(invoice.customer_id);
      dispatch(setSalesVoucherDate(invoice.voucher_date));
      dispatch(setSalesSalespersonId(invoice.salesperson_id || undefined));
      dispatch(setSalesReference(invoice.reference || ''));
      dispatch(setSalesNarration(invoice.narration || ''));
      dispatch(setSalesDiscountRate(invoice.discount_rate || 0));
      dispatch(setSalesDiscountAmount(invoice.discount_amount || 0));
      dispatch(setSalesFreightCharge(invoice.freight_charge || 0));
      const loadedTaxInclusive = Boolean(invoice.tax_inclusive);
      setIsTaxInclusive(loadedTaxInclusive);
      const loadedIsMarginScheme = Boolean(invoice.is_margin_scheme_invoice);
      dispatch(setSalesMarginScheme(loadedIsMarginScheme));
      dispatch(setSalesReturnDraft(undefined));
      if (invoice.linked_return_id) {
        const [linkedReturn, linkedReturnItems] = await Promise.all([
          invoke<any>('get_sales_return', { id: invoice.linked_return_id }),
          invoke<any[]>('get_sales_return_items', { voucherId: invoice.linked_return_id }),
        ]);
        setLinkedReturnSummary({
          id: invoice.linked_return_id,
          total: linkedReturn.grand_total || 0,
          count: linkedReturnItems.length,
        });
      } else {
        setLinkedReturnSummary(null);
      }

      // Set Creator Name
      dispatch(setSalesCreatedByName(invoice.created_by_name));

      if (invoice.currency_id) {
        dispatch(setSalesForexInfo({
          currency_id: invoice.currency_id,
          code: invoice.foreign_currency_code || '',
          symbol: invoice.foreign_currency_symbol || '',
        }));
        dispatch(setSalesExchangeRate(invoice.exchange_rate || 1.0));
      } else {
        dispatch(clearSalesForex());
      }

      // Parse Ship To Address & Export Details
      if (invoice.metadata) {
        try {
          const meta = JSON.parse(invoice.metadata);
          // These maps are keyed by the active tab ID (not the invoice ID).
          const tabId = salesState.activeTabId;
          if (meta.ship_to) {
            setShipToMap(prev => ({ ...prev, [tabId]: meta.ship_to }));
          } else {
            setShipToMap(prev => ({ ...prev, [tabId]: undefined }));
          }
          if (meta.export_details) {
            setExportDetailsMap(prev => ({ ...prev, [tabId]: meta.export_details }));
          } else {
            setExportDetailsMap(prev => ({ ...prev, [tabId]: undefined }));
          }
          if (meta.packing_details) {
            setPackingDetailsMap(prev => ({ ...prev, [tabId]: meta.packing_details }));
          } else {
            setPackingDetailsMap(prev => ({ ...prev, [tabId]: undefined }));
          }
        } catch (e) {
          console.error("Failed to parse metadata", e);
          setShipToMap(prev => ({ ...prev, [id]: undefined }));
          setExportDetailsMap(prev => ({ ...prev, [id]: undefined }));
          setPackingDetailsMap(prev => ({ ...prev, [id]: undefined }));
        }
      } else {
        setShipToMap(prev => ({ ...prev, [id]: undefined }));
        setExportDetailsMap(prev => ({ ...prev, [id]: undefined }));
        setPackingDetailsMap(prev => ({ ...prev, [id]: undefined }));
      }

      // Populate Items
      // Clear default empty item
      // Note: resetSalesForm sets items to [], so we just add
      const loadedItems = items.map(item => {
        const storedGstRate = item.resolved_gst_rate || item.tax_rate || 0;
        const displayRate = loadedTaxInclusive
          ? item.rate * (1 + (storedGstRate / 100))
          : item.rate;
        return {
          id: `loaded-${item.id}`,
          item_type: item.item_type || (item.service_id ? 'service' : 'product'),
          product_id: item.product_id || 0,
          service_id: item.service_id || null,
          product_code: item.product_code,
          product_name: item.product_name || item.description,
          unit_id: item.unit_id,
          hsn_sac_code: item.hsn_sac_code,
          gst_slab_id: item.gst_slab_id,
          resolved_gst_rate: item.resolved_gst_rate,
          cgst_rate: item.cgst_rate,
          sgst_rate: item.sgst_rate,
          igst_rate: item.igst_rate,
          cgst_amount: item.cgst_amount,
          sgst_amount: item.sgst_amount,
          igst_amount: item.igst_amount,
          base_quantity: item.base_quantity,
          description: item.description,
          initial_quantity: item.initial_quantity,
          count: item.count,
          deduction_per_unit: item.deduction_per_unit,
          rate: displayRate,
          tax_rate: item.tax_rate,
          discount_percent: item.discount_percent || 0,
          discount_amount: item.discount_amount || 0,
          purchase_cost: item.purchase_cost ?? 0,
        };
      });
      dispatch(setSalesItems(loadedItems as any));

      const loadedGstDisabled = (invoice as any).gst_disabled !== undefined && (invoice as any).gst_disabled !== null
        ? Boolean((invoice as any).gst_disabled)
        : (invoice.tax === 0 && items.length > 0 && items.every((i: any) => i.resolved_gst_rate === 0 || i.tax_amount === 0));
      setGstDisabled(loadedGstDisabled);

      const loadedRoundOff = typeof (invoice as any).round_off === 'number' ? (invoice as any).round_off : 0;
      const hasRoundOff = Math.abs(loadedRoundOff) > 0.0001;
      setAutoRoundOff(hasRoundOff);
      setRoundOffAmount(hasRoundOff ? loadedRoundOff : undefined);

      updateTotalsWithItems(
        loadedItems,
        invoice.discount_amount ? undefined : invoice.discount_rate,
        invoice.discount_amount || undefined,
        loadedIsMarginScheme,
        loadedGstDisabled,
        invoice.freight_charge || 0,
        hasRoundOff,
        hasRoundOff ? loadedRoundOff : undefined
      );

      dispatch(setSalesMode('viewing'));
      dispatch(setSalesHasUnsavedChanges(false));

    } catch (error) {
      console.error("Failed to load invoice", error);
      toast.error("Failed to load invoice");
    } finally {
      dispatch(setSalesLoading(false));
      loadingVoucherIdRef.current = null;
    }
  };

  useEffect(() => {
    const vId = activeSectionParams?.voucherId || activeSectionParams?.refreshInvoiceId;
    if (vId) {
      dispatch(setSalesMode('viewing'));
      dispatch(setSalesCurrentVoucherId(String(vId)));
      loadVoucher(String(vId));
      dispatch(setActiveSectionWithParams({ section: 'sales', params: undefined }));
    } else if (activeSectionParams?.sourceQuotationId) {
      loadQuotationForConversion(String(activeSectionParams.sourceQuotationId));
    }
  }, [activeSectionParams?.voucherId, activeSectionParams?.refreshInvoiceId, activeSectionParams?.refreshKey, activeSectionParams?.sourceQuotationId]);

  const {
    handleNavigatePrevious,
    handleNavigateNext,
    handleListSelect,
    handleNew,
    handleEdit,
    handleCancel,
    handleDelete,
    nextVoucherNo,
    hasLastVoucher,
    handleNavigateToLast,
  } = useVoucherNavigation({
    voucherType: 'sales_invoice',
    sliceState: salesState,
    actions: {
      setMode: setSalesMode,
      setCurrentVoucherId: setSalesCurrentVoucherId,
      setCurrentVoucherNo: setSalesCurrentVoucherNo,
      setNavigationData: setSalesNavigationData,
      setHasUnsavedChanges: setSalesHasUnsavedChanges,
      resetForm: resetSalesForm
    },
    onLoadVoucher: loadVoucher,
    onDelete: () => handleDeleteVoucher()
  });

  const handleNewInvoice = (skipConfirm?: boolean) => {
    setLinkedReturnSummary(null);
    dispatch(setSalesReturnDraft(undefined));
    dispatch(clearSalesForex());
    setAutoRoundOff(globalAutoRoundOff);
    setRoundOffAmount(undefined);
    setLoadedInvoiceAmount(0);
    setLoadedInvoiceForeignAmount(0);
    setLoadedPartyId(undefined);
    handleNew(skipConfirm);
  };

  const handleOpenSalesReturn = () => {
    dispatch(navigateTo({
      section: 'sales_return',
      params: {
        source: 'sales_invoice',
        draftReturn: !salesState.currentVoucherId,
        invoiceId: salesState.currentVoucherId,
        invoiceNo: salesState.currentVoucherNo,
        customerId: salesState.form.customer_id,
        customerName: salesState.form.customer_name,
        partyType: salesState.form.party_type,
        voucherDate: salesState.form.voucher_date,
        linkedReturnId: linkedReturnSummary?.id,
        returnDraft: salesState.returnDraft,
        isMarginSchemeInvoice: salesState.form.is_margin_scheme_invoice,
      },
    }));
  };

  const handleDeleteVoucher = async () => {
    const confirmed = await handleDelete();
    if (confirmed && salesState.currentVoucherId) {
      try {
        dispatch(setSalesLoading(true));
        // Delete the invoice (backend will handle cleanup of related data)
        await invoke('delete_sales_invoice', { id: salesState.currentVoucherId });
        toast.success('Voucher and all associated entries deleted');
        triggerManualSync(null, false).catch(console.error);
        handleNewInvoice();
      } catch (e) {
        toast.error('Failed to delete voucher');
        console.error(e);
      } finally {
        dispatch(setSalesLoading(false));
      }
    }
  };

  const handlePrint = () => {
    if (salesState.mode === 'new' || !salesState.currentVoucherId) {
      toast.error("Please save the invoice before printing");
      return;
    }
    printVoucher({ voucherId: salesState.currentVoucherId, voucherType: 'sales_invoice', filename: salesState.currentVoucherNo });
  };

  const handleSend = async () => {
    if (!salesState.currentVoucherId) {
      toast.error('Save the invoice before sending');
      return;
    }
    try {
      // 1. Fetch party phone
      const phone = await invoke<string | null>('get_party_phone_for_voucher', {
        voucherId: salesState.currentVoucherId,
      });

      // Normalise: strip non-digits, prepend 91 if 10-digit Indian number
      let normPhone = '';
      if (phone && phone.trim() !== '') {
        const digits = phone.replace(/\D/g, '');
        normPhone = digits.length === 10 ? `91${digits}` : digits;
      }

      // 2. Build pre-filled WhatsApp message
      const customerName = parties.find(p => p.id === salesState.form.customer_id)?.name || '';
      const invoiceNo    = salesState.currentVoucherNo || '';
      const amount       = salesState.totals.grandTotal;
      const dateStr      = salesState.form.voucher_date
        ? new Date(salesState.form.voucher_date).toLocaleDateString('en-IN', { day: '2-digit', month: 'short', year: 'numeric' })
        : '';

      const lines: string[] = [];
      if (customerName && customerName.toLowerCase() !== 'cash') {
        lines.push(`Dear ${customerName},`);
        lines.push('');
      }
      lines.push(
        `Your invoice *${invoiceNo}*${dateStr ? ` dated ${dateStr}` : ''} for *\u20B9${amount.toLocaleString('en-IN', { minimumFractionDigits: 2 })}* is ready.`
      );
      lines.push('');
      lines.push('Thank you for your business!');
      const message = lines.join('\n');

      // 3. Render invoice HTML and save to Downloads (user attaches in WhatsApp)
      try {
        const html = await invoke<string>('render_invoice', {
          voucherId: salesState.currentVoucherId,
          voucherType: 'sales_invoice',
          templateId: null,
        });
        const savedPath = await invoke<string>('save_invoice_pdf', {
          html,
          fileName: invoiceNo || salesState.currentVoucherId,
        });
        // 4. Open WhatsApp
        await invoke('open_whatsapp_url', { phone: normPhone, message });
        toast.success(
          `WhatsApp opened! Invoice saved to:\n${savedPath}\nAttach it in the chat.`,
          { duration: 6000 }
        );
      } catch {
        // Still open WhatsApp even if PDF save fails
        await invoke('open_whatsapp_url', { phone: normPhone, message });
        toast.success('Opening WhatsApp…');
      }
    } catch (err) {
      console.error(err);
      toast.error('Failed to open WhatsApp');
    }
  };



  // Global keyboard shortcuts hook
  useVoucherShortcuts({
    onSave: () => formRef.current?.requestSubmit(),
    onNewItem: handleAddItem,
    onClear: handleNew,
    onToggleShortcuts: () => setShowShortcuts(prev => !prev),
    onCloseShortcuts: () => setShowShortcuts(false),
    onNewTab: () => dispatch(createNewSalesTab()),
    onCloseTab: () => dispatch(closeSalesTab(salesState.activeTabId)),
    onNextTab: () => {
      const allTabs = [
        ...(salesState.inactiveTabs || []).map(t => ({...t, isActive: false})),
        { id: salesState.activeTabId || 'tab-1', isActive: true }
      ].sort((a, b) => a.id.localeCompare(b.id, undefined, { numeric: true }));
      const activeIndex = allTabs.findIndex(t => t.isActive);
      if (activeIndex !== -1 && activeIndex < allTabs.length - 1) {
        dispatch(switchSalesTab(allTabs[activeIndex + 1].id));
      } else if (allTabs.length > 1) {
        dispatch(switchSalesTab(allTabs[0].id));
      }
    },
    onPrevTab: () => {
      const allTabs = [
        ...(salesState.inactiveTabs || []).map(t => ({...t, isActive: false})),
        { id: salesState.activeTabId || 'tab-1', isActive: true }
      ].sort((a, b) => a.id.localeCompare(b.id, undefined, { numeric: true }));
      const activeIndex = allTabs.findIndex(t => t.isActive);
      if (activeIndex > 0) {
        dispatch(switchSalesTab(allTabs[activeIndex - 1].id));
      } else if (allTabs.length > 1) {
        dispatch(switchSalesTab(allTabs[allTabs.length - 1].id));
      }
    },

    showShortcuts
  });

  // Global "Alt+C" Shortcut for creating customer
  // Using e.code for physical key detection (more reliable across keyboard layouts)
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.altKey && e.code === 'KeyC') {
        e.preventDefault();
        setNewCustomerName(''); // Reset name for blank create
        setShowCreateCustomer(true);
      }
    };

    window.addEventListener('keydown', handleKeyDown, true);
    return () => window.removeEventListener('keydown', handleKeyDown, true);
  }, []);

  const handleCreateCustomerSave = async (newCustomer?: any) => {
    // Refresh parties list
    try {
      const accountsData = await invoke<any[]>('get_accounts_by_groups', { groups: ['Accounts Receivable', 'Accounts Payable', 'Cash', 'Bank Account'] });
      const combinedParties = accountsData.map(acc => ({
        id: acc.id,
        name: acc.account_name,
        type: acc.account_group === 'Accounts Receivable' ? 'customer' as const : 'supplier' as const,
        group: acc.account_group as string,
        address_line_1: acc.address_line_1 as string | undefined,
        phone: acc.phone as string | undefined,
        country: acc.country as string | undefined,
      }));
      setParties(combinedParties);

      // If a new customer was returned (created), select it
      if (newCustomer) {
        // Find the party in the new list by name to ensure we get the correct Account ID (which might differ from Customer ID)
        const createdParty = combinedParties.find(p => p.name === newCustomer.name);

        if (createdParty) {
          dispatch(setSalesCustomer({
            id: createdParty.id,
            name: createdParty.name,
            type: 'customer'
          }));
          setPartyBalance(0);
        }
      }
    } catch (e) {
      console.error("Failed to refresh parties after create", e);
    }
    setShowCreateCustomer(false);
  };

  const handleProductCreate = (name: string, rowIndex: number) => {
    setNewProductName(name);
    setCreatingProductRowIndex(rowIndex);
    setShowCreateProduct(true);
  };

  const handleCreateProductSave = async () => {
    try {
      // Refresh products
      const [productsData, productUnitConversionsData] = await Promise.all([
        invoke<Product[]>('get_products'),
        invoke<ProductUnitConversion[]>('get_all_product_unit_conversions')
      ]);
      setProducts(productsData);
      setProductUnitConversions(productUnitConversionsData);

      // If we have a pending row index and a name, try to find and select the new product
      if (creatingProductRowIndex !== null && newProductName) {
        // We match by name since we don't get the ID back directly reliably without a return from dialog
        // But since we just created it, it should be there.
        // Actually, the dialog doesn't return the product, but we can search for it.
        // Ideally the dialog should return it, but for now we look up by name.
        // Wait, the ProductDialog calls onSucccess but doesn't pass the product. 
        // We'll trust the name is unique enough or just use the last created one if we could.
        // Searching by name_is_exact match is safest.

        // Wait, the newProductName state might hold the name we typed, but the USER might have changed it in the dialog.
        // So this is imperfect. 
        // However, standard flow is user types "NewProd", dialog opens with "NewProd", user saves "NewProd".
        // Use a heuristic: find product with this name.

        // BETTER APPROACH: get_products returns most recent? or we sort?
        // Let's just look for the name we initialized with. If user changed it, they might need to select manually.
        // OR better: we can't easily know. 
        // But for "Quick Add", likely they keep the name.

        const createdProduct = productsData.find(p => p.name.toLowerCase() === newProductName.toLowerCase());
        if (createdProduct) {
          handleUpdateItem(creatingProductRowIndex, 'product_id', createdProduct.id);
        }
      }
    } catch (e) {
      console.error("Failed to refresh products", e);
    }
    setShowCreateProduct(false);
    setCreatingProductRowIndex(null);
  };



  const gstSlabMap = useMemo(() => new Map(gstSlabs.map(s => [s.id, s])), [gstSlabs]);
  const productGstMap = useMemo(() => new Map(products.map(p => [String(p.id), p.gst_slab_id])), [products]);

  const discountCalculation = useMemo(() => {
    return calculateVoucherDiscounts(salesState.items, {
      discountRate: salesState.form.discount_rate,
      discountAmount: salesState.form.discount_amount,
      taxInclusive: isTaxInclusive,
      resolveGstRate: (item) => {
        if (gstDisabled) return 0;
        if (typeof item.resolved_gst_rate === 'number' && item.resolved_gst_rate > 0) {
          return item.resolved_gst_rate;
        }
        if (item.tax_rate) {
          return item.tax_rate;
        }
        const slabId = item.gst_slab_id || (item.product_id ? productGstMap.get(String(item.product_id)) : undefined);
        if (slabId) {
          const savedSlab = gstSlabMap.get(slabId);
          if (savedSlab) {
            return savedSlab.is_dynamic === 1
              ? (item.rate <= savedSlab.threshold ? savedSlab.below_rate : savedSlab.above_rate)
              : savedSlab.fixed_rate;
          }
        }
        return 0;
      },
      isMarginScheme: salesState.form.is_margin_scheme_invoice,
    });
  }, [salesState.items, salesState.form.discount_rate, salesState.form.discount_amount, isTaxInclusive, gstDisabled, gstSlabMap, productGstMap, salesState.form.is_margin_scheme_invoice]);

  const lineAmountsMap = useMemo(() => {
    const map = new Map<string, { finalQty: number; amount: number; taxAmount: number; total: number }>();
    discountCalculation.lines.forEach((line, idx) => {
      const it = salesState.items[idx];
      if (it) {
        const idKey = it.id ? String(it.id) : String(idx);
        map.set(idKey, {
          finalQty: line.finalQty,
          amount: line.netBeforeInvoiceDiscount,
          taxAmount: line.taxAmount,
          total: line.total,
        });
      }
    });
    return map;
  }, [discountCalculation, salesState.items]);

  const getItemAmount = useCallback((item: typeof salesState.items[0]) => {
    const key = item.id ? String(item.id) : '';
    const cached = key ? lineAmountsMap.get(key) : undefined;
    if (cached) return cached;
    const finalQty = item.initial_quantity - (item.count ?? 1) * (item.deduction_per_unit ?? 0);
    const gross = finalQty * (item.rate ?? 0);
    return {
      finalQty,
      amount: gross,
      taxAmount: 0,
      total: gross,
    };
  }, [lineAmountsMap]);

  if (isInitializing) {
    return (
      <div className="flex items-center justify-center h-full bg-background">
        <p className="text-sm text-muted-foreground">Loading...</p>
      </div>
    );
  }

  const isReadOnly = salesState.mode === 'viewing';

  // Compute isCashBankParty dynamically so 'Manage Payments' in view mode also routes correctly.
  const currentCustomerParty = parties.find(p => p.id === salesState.form.customer_id);
  const currentPartyIsCashBank = currentCustomerParty?.group === 'Cash' || currentCustomerParty?.group === 'Bank Account';
  const isCashOrBankParty = currentPartyIsCashBank || ['cash', 'bank'].includes(currentCustomerParty?.name.trim().toLowerCase() || '');
  const shouldShowPartyBalance = currentCustomerParty ? !isCashOrBankParty : false;
  const isShowingSavedInvoiceContext = !!savedInvoiceId;
  const effectiveIsCashBankParty = isShowingSavedInvoiceContext ? savedIsCashBankParty : currentPartyIsCashBank;


  const isSameLoadedParty = salesState.mode !== 'new' && Boolean(salesState.currentVoucherId) && String(salesState.form.customer_id) === String(loadedPartyId);
  const isForexDisplay = Boolean(isExportBusiness && salesState.currency_id && partyForeignBalance !== null && partyForeignBalance !== 0);

  const currentEffectiveBalance = isForexDisplay
    ? (partyForeignBalance !== null ? (isSameLoadedParty ? partyForeignBalance - loadedInvoiceForeignAmount : partyForeignBalance) : null)
    : (partyBalance !== null ? (isSameLoadedParty ? partyBalance - loadedInvoiceAmount : partyBalance) : null);

  const voucherPartyImpact = isForexDisplay
    ? netPayableTotal
    : (isExportBusiness && salesState.currency_id ? netPayableTotal * (salesState.exchange_rate || 1) : netPayableTotal);

  const newEffectiveBalance = currentEffectiveBalance !== null
    ? currentEffectiveBalance + voucherPartyImpact
    : null;

  return (
    <div className="h-full flex flex-col bg-background">
      <VoucherPageHeader
        title="Sales Invoice"
        description="Create and manage sales invoices"
        mode={salesState.mode}
        voucherNo={salesState.currentVoucherNo}
        voucherDate={salesState.form.voucher_date}
        createdBy={salesState.created_by_name}
        isUnsaved={salesState.hasUnsavedChanges}
        nextVoucherNo={nextVoucherNo}
        hasPrevious={salesState.mode === 'new' ? hasLastVoucher : salesState.navigationData.hasPrevious}
        onNavigateToLast={handleNavigateToLast}
        hasNext={salesState.navigationData.hasNext}
        onToggleShortcuts={() => setShowShortcuts(!showShortcuts)}
        onNavigatePrevious={handleNavigatePrevious}
        onNavigateNext={handleNavigateNext}
        onEdit={handleEdit}
        onSave={() => formRef.current?.requestSubmit()}
        onCancel={handleCancel}
        onDelete={handleDeleteVoucher}
        onPrint={handlePrint}
        onSend={salesState.mode === 'viewing' ? handleSend : undefined}
        onNew={handleNewInvoice}
        onListView={() => setShowListView(true)}
        onManagePayments={salesState.mode !== 'new' ? () => setShowQuickPayment(true) : undefined}
        onViewCustomOrder={customOrdersEnabled && linkedCustomOrder ? () => {
          dispatch(navigateTo({ section: 'custom_orders', params: { orderId: linkedCustomOrder.id } }));
        } : undefined}
        customOrderNo={linkedCustomOrder?.order_no}
        loading={salesState.loading}
        customActionsPrefix={salesState.mode === 'new' ? (
          <div className="flex items-center gap-1 overflow-x-auto max-w-[40vw] pr-2 border-r mr-1">
            {(()=>{
              const allTabs = [
                ...(salesState.inactiveTabs || []).map(t => ({...t, isActive: false})),
                {
                  id: salesState.activeTabId || 'tab-1',
                  title: salesState.form?.customer_name || salesState.currentVoucherNo || "New Invoice",
                  isActive: true
                }
              ].sort((a, b) => a.id.localeCompare(b.id, undefined, { numeric: true }));

              return allTabs.map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  onClick={() => !tab.isActive && dispatch(switchSalesTab(tab.id))}
                  className={`flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-md transition-colors ${
                    tab.isActive
                      ? 'bg-primary text-primary-foreground shadow-sm'
                      : 'text-muted-foreground hover:bg-muted-foreground/10 bg-transparent'
                  }`}
                >
                  <span className="truncate max-w-[120px]">{tab.title}</span>
                  <div
                    role="button"
                    tabIndex={0}
                    className={`p-0.5 rounded-full cursor-pointer transition-colors ${tab.isActive ? 'hover:bg-primary-foreground/20' : 'hover:bg-muted-foreground/20 text-muted-foreground/70 hover:text-foreground'}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      e.preventDefault();
                      dispatch(closeSalesTab(tab.id));
                    }}
                  >
                    <IconX size={12} stroke={2.5} />
                  </div>
                </button>
              ));
            })()}
            <button
              type="button"
              onClick={() => dispatch(createNewSalesTab())}
              className="p-1 px-2 text-muted-foreground hover:bg-muted-foreground/10 hover:text-foreground rounded-md transition-colors flex-shrink-0 mx-1 border border-dashed border-muted-foreground/30"
              title="New Tab"
            >
              <IconPlus size={14} />
            </button>
          </div>
        ) : undefined}
      />

      <VoucherShortcutPanel
        show={showShortcuts}
      />

      <VoucherListViewSheet
        open={showListView}
        onOpenChange={setShowListView}
        voucherType="sales_invoice"
        onSelectVoucher={handleListSelect}
      />

      <PaymentManagementDialog
        mode="receipt"
        open={showQuickPayment}
        onOpenChange={(open) => {
          setShowQuickPayment(open);
          if (!open) {
            const idToPrint = savedInvoiceId || salesState.currentVoucherId;
            const noToPrint = savedInvoiceNo || salesState.currentVoucherNo;
            if (autoPrintPending.current && idToPrint) {
              autoPrintPending.current = false;
              setTimeout(() => printVoucher({ voucherId: idToPrint, voucherType: 'sales_invoice', filename: noToPrint }), 100);
            }
            setSavedInvoiceId(undefined);
            setSavedInvoiceNo(undefined);
            setSavedInvoiceDate(undefined);
            setSavedInvoiceAmount(0);
            setSavedPartyName('');
            setSavedIsCashBankParty(false);
          }
        }}
        invoiceId={savedInvoiceId || salesState.currentVoucherId || undefined}
        invoiceNo={savedInvoiceNo || salesState.currentVoucherNo}
        invoiceAmount={savedInvoiceId ? savedInvoiceAmount : (loadedInvoiceAmount || netPayableTotal)}
        invoiceDate={savedInvoiceDate || salesState.form.voucher_date}
        partyName={savedPartyName || parties.find(p => p.id === salesState.form.customer_id)?.name || ''}
        readOnly={salesState.mode === 'viewing'}
        isCashBankParty={effectiveIsCashBankParty}
        onSuccess={() => {
          toast.success('Payment saved!');
        }}
      />


      <CustomerDialog
        open={showCreateCustomer}
        onOpenChange={setShowCreateCustomer}
        customerToEdit={null}
        onSave={handleCreateCustomerSave}
        initialName={newCustomerName}
      />

      <ProductDialog
        open={showCreateProduct}
        onOpenChange={setShowCreateProduct}
        units={units}
        groups={productGroups}
        onSuccess={handleCreateProductSave}
        product={undefined} // Always new
        masterProductsEnabled={masterProductsEnabled}
      />


      {/* Form Content */}
      <div className="flex-1 min-h-0 overflow-y-auto flex flex-col">
        <form ref={formRef} onSubmit={handleSubmit} className="flex-1 min-h-0 p-2.5 xl:p-5 max-w-7xl w-full mx-auto flex flex-col gap-2 xl:gap-4">
          {/* Master Section */}
          <div className="bg-card border rounded-lg p-2 xl:p-3 shrink-0">
            <div className="flex flex-wrap lg:flex-nowrap items-end gap-3 w-full">
              {/* Customer */}
              <div ref={customerRef} className="flex-[3] min-w-[320px] flex gap-2 items-end">
                <div className="flex-1 min-w-0">
                  <Label className="text-xs font-medium mb-1 block">
                    Party *
                  </Label>
                  <Combobox
                    ref={partyComboRef}
                    popoverClassName="w-[460px]"
                    options={parties.map(p => ({
                      value: p.id,
                      label: p.name,
                      subLabel: [p.phone, p.address_line_1].filter(Boolean).join(' • ') || undefined,
                      searchString: `${p.name} ${p.phone || ''} ${p.address_line_1 || ''}`.trim(),
                      keywords: p.phone ? [p.phone, p.phone.replace(/\D/g, '')].filter(Boolean) : undefined,
                    }))}
                    value={salesState.form.customer_id}
                    onChange={async (value) => {
                      const party = parties.find((p) => p.id === value);
                      if (party) {
                        dispatch(setSalesCustomer({ id: party.id, name: party.name, type: party.type }));
                        dispatch(setSalesHasUnsavedChanges(true));

                        // Auto-focus first product after party selection
                        setTimeout(() => {
                          voucherItemsRef.current?.focusFirstProduct();
                        }, 100);
                      }
                    }}
                    placeholder="Select party"
                    searchPlaceholder="Search party by name, phone..."
                    disabled={isReadOnly}
                    onActionClick={() => {
                      setNewCustomerName('');
                      setShowCreateCustomer(true);
                    }}
                    onCreate={(name) => {
                      setNewCustomerName(name);
                      setShowCreateCustomer(true);
                    }}
                  />
                </div>
                {salesState.currency_id && (
                  <Popover>
                    <PopoverTrigger asChild>
                      <Button
                        type="button"
                        variant="outline"
                        className="h-8 px-2.5 flex items-center gap-1 shrink-0 font-medium text-xs rounded-md transition-colors"
                      >
                        <span className="font-semibold">{salesState.foreign_currency_code}</span>
                        <span className="text-[10px] text-muted-foreground">@ {salesState.exchange_rate}</span>
                      </Button>
                    </PopoverTrigger>
                    <PopoverContent className="w-64 p-3" align="end">
                      <div className="space-y-2">
                        <h4 className="font-semibold text-xs text-foreground">Exchange Rate Settings</h4>
                        <p className="text-[10px] text-muted-foreground leading-normal">
                          Set conversion rate from {salesState.foreign_currency_code} to base currency ({currencyLabel || 'INR'}).
                        </p>
                        <div className="flex items-center gap-2 pt-1">
                          <span className="text-xs font-semibold text-foreground shrink-0">1 {salesState.foreign_currency_code} =</span>
                          <Input
                            type="number"
                            min="0.0001"
                            step="0.0001"
                            value={salesState.exchange_rate}
                            onChange={(e) => {
                              dispatch(setSalesExchangeRate(parseFloat(e.target.value) || 1.0));
                              dispatch(setSalesHasUnsavedChanges(true));
                            }}
                            className="h-7 text-xs flex-1 bg-white focus-visible:ring-primary"
                            disabled={isReadOnly}
                          />
                          <span className="text-xs font-medium text-muted-foreground shrink-0">{currencyLabel || 'INR'}</span>
                        </div>
                      </div>
                    </PopoverContent>
                  </Popover>
                )}
                {voucherSettings?.showShipTo && (
                  <ShipToPopover
                    shipTo={activeShipTo}
                    onChange={setActiveShipTo}
                    defaultAddress={salesState.form.customer_id ? {
                      name: salesState.form.customer_name,
                      address_line_1: parties.find(p => p.id === salesState.form.customer_id)?.address_line_1
                    } : undefined}
                    disabled={isReadOnly || !salesState.form.customer_id}
                    partyId={salesState.form.customer_id ? String(salesState.form.customer_id) : undefined}
                  />
                )}
                {isExportBusinessType && (
                  <ExportDetailsPopover
                    exportDetails={activeExportDetails}
                    onChange={setActiveExportDetails}
                    defaultOriginCountry={companyProfile?.country || 'India'}
                    defaultDestinationCountry={parties.find(p => p.id === salesState.form.customer_id)?.country}
                    disabled={isReadOnly || !salesState.form.customer_id}
                    partyId={salesState.form.customer_id ? String(salesState.form.customer_id) : undefined}
                  />
                )}
                {isExportBusinessType && (
                  <PackingDetailsDialog
                    items={salesState.items.map(it => {
                      const conv = it.product_id
                        ? getProductUnitConversion(productUnitsByProduct[String(it.product_id)], it.unit_id)
                        : undefined;
                      return {
                        product_id: it.product_id,
                        // Prefer the product master name for packing slips; the
                        // line description can be blank or contain custom text.
                        description:
                          (it.product_id
                            ? products.find(p => String(p.id) === String(it.product_id))?.name
                            : undefined) ||
                          it.product_name ||
                          it.description ||
                          '',
                        initial_quantity: it.initial_quantity,
                        unit_name: units.find(u => u.id === it.unit_id)?.symbol,
                        factor_to_base: conv?.factor_to_base ?? null,
                      };
                    })}
                    packingDetails={activePackingDetails}
                    onChange={setActivePackingDetails}
                    disabled={isReadOnly || !salesState.form.customer_id}
                  />
                )}
              </div>

              {/* Price Category dropdown — only when feature is enabled */}
              {voucherSettings?.enablePriceCategory && priceCategories.length > 0 && (
                <div className="w-36 shrink-0">
                  <Label className="text-xs font-medium mb-1 block">Price Category</Label>
                  <Select
                    value={activePriceCategoryId || '__none__'}
                    onValueChange={v => {
                      const nextCatId = v === '__none__' ? null : v;
                      setActivePriceCategoryId(nextCatId);
                      if (salesState.mode === 'editing') {
                        syncItemRatesForCategory(nextCatId);
                      }
                    }}
                    disabled={isReadOnly}
                  >
                    <SelectTrigger className="h-8 text-sm w-full">
                      <SelectValue placeholder="Default" />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="__none__">Default</SelectItem>
                      {priceCategories.map(cat => (
                        <SelectItem key={cat.id} value={cat.id}>{cat.name}</SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
              )}

              {/* Invoice Date */}
              <div className="w-36 shrink-0">
                <Label className="text-xs font-medium mb-1 block">Invoice Date *</Label>
                <Input
                  type="date"
                  value={salesState.form.voucher_date}
                  onChange={(e) => {
                    dispatch(setSalesVoucherDate(e.target.value));
                    dispatch(setSalesHasUnsavedChanges(true));
                  }}
                  className="h-8 text-sm"
                  disabled={isReadOnly}
                />
              </div>

              {/* Sales Rep (Salesperson) */}
              <div className="w-40 shrink-0">
                <Label className="text-xs font-medium mb-1 block">Sales Rep</Label>
                <Combobox
                  options={employees.map(e => ({
                    value: e.id,
                    label: e.name
                  }))}
                  value={salesState.form.salesperson_id || ''}
                  onChange={(value) => {
                    dispatch(setSalesSalespersonId(value as string || undefined));
                    dispatch(setSalesHasUnsavedChanges(true));
                  }}
                  placeholder="Select Sales Rep"
                  searchPlaceholder="Search employees..."
                  disabled={isReadOnly}
                />
              </div>

              {/* Reference */}
              <div className="flex-1 min-w-[140px]">
                <Label className="text-xs font-medium mb-1 block">Reference No</Label>
                <Input
                  value={salesState.form.reference}
                  onChange={(e) => {
                    dispatch(setSalesReference(e.target.value));
                    dispatch(setSalesHasUnsavedChanges(true));
                  }}
                  placeholder="PO or reference no"
                  className="h-8 text-sm"
                  disabled={isReadOnly}
                />
              </div>
            </div>
          </div>

          {/* Items Section */}
          {/* Items Section */}
          <VoucherItemsSection
            ref={voucherItemsRef}
            items={salesState.items}
            products={masterProductsEnabled ? products.filter(p => (p as any).is_master !== 1) : products}
            units={units}
            productUnitsByProduct={productUnitsByProduct}
            isReadOnly={isReadOnly}
            onAddItem={handleAddItem}
            onRemoveItem={handleRemoveItem}
            onUpdateItem={handleUpdateItem}
            getItemAmount={getItemAmount}
            addItemLabel="Add Item (Ctrl+N)"
            disableAdd={isReadOnly}
            settings={effectiveSettings}
            moneyFormatter={isExportBusiness && salesState.currency_id ? forexMoney : undefined}
            isMarginSchemeInvoice={salesState.form.is_margin_scheme_invoice}
            onProductCreate={handleProductCreate}
            services={services}
            onServiceCreate={(_name, _idx) => { /* TODO: service quick-create dialog */ }}
            onSectionExit={() => {
              // Focus discount amount input
              setTimeout(() => {
                document.getElementById('voucher-discount-amount')?.focus();
              }, 50);
            }}
            defaultUnitKind="sale"
            gstSlabs={gstDisabled ? [] : gstSlabs}
            fullProducts={products as any}
            taxInclusive={isTaxInclusive}
            footerRightContent={
              shouldShowPartyBalance && currentEffectiveBalance !== null ? (
                <VoucherPartyBalance
                  balance={currentEffectiveBalance}
                  newBalance={newEffectiveBalance}
                  moneyFormatter={isForexDisplay ? forexMoney : money}
                />
              ) : null
            }
            footerLeftContent={
              <div className="flex items-center gap-1">
                {!isReadOnly && gstSlabs.length > 0 ? (
                  <Popover>
                    <PopoverTrigger asChild>
                      <button
                        type="button"
                        title="GST Settings"
                        className={`h-7 w-7 flex items-center justify-center rounded-md transition-colors border ${
                          gstDisabled
                            ? 'bg-amber-100 border-amber-400 text-amber-700 dark:bg-amber-900/30 dark:border-amber-600 dark:text-amber-400'
                            : 'border-border text-muted-foreground hover:bg-muted hover:text-foreground'
                        }`}
                      >
                        <IconSettings2 size={14} />
                      </button>
                    </PopoverTrigger>
                    <PopoverContent side="top" align="start" className="w-64 p-3">
                        <p className="text-xs font-semibold mb-2 text-foreground">GST Options</p>
                        <div className="flex items-center justify-between gap-2">
                          <label className="text-xs text-muted-foreground cursor-pointer select-none" htmlFor="sales-gst-disable-switch">
                            Disable GST for this voucher
                          </label>
                          <Switch
                            id="sales-gst-disable-switch"
                            checked={gstDisabled}
                            onCheckedChange={setGstDisabled}
                          />
                        </div>
                        {gstDisabled && (
                          <p className="text-xs text-amber-600 dark:text-amber-400 mt-2">
                            GST columns hidden. Invoice will be saved without tax.
                          </p>
                        )}
                        {marginSchemeEnabled && !gstDisabled && (
                          <>
                            <div className="border-t my-2" />
                            <div className="flex items-center justify-between gap-2">
                              <label className="text-xs text-muted-foreground cursor-pointer select-none" htmlFor="sales-margin-scheme-switch">
                                Margin Scheme invoice
                              </label>
                              <Switch
                                id="sales-margin-scheme-switch"
                                checked={salesState.form.is_margin_scheme_invoice}
                                onCheckedChange={v => {
                                  dispatch(setSalesMarginScheme(v));
                                  updateTotalsWithItems(salesState.items, undefined, undefined, v);
                                }}
                              />
                            </div>
                            {salesState.form.is_margin_scheme_invoice && (
                              <p className="text-xs text-blue-600 dark:text-blue-400 mt-1">
                                GST calculated on (Selling Price − Purchase Cost) per item.
                              </p>
                            )}
                          </>
                        )}
                      </PopoverContent>
                  </Popover>
                ) : null}
                <button
                  type="button"
                  title="Sales Return"
                  onClick={handleOpenSalesReturn}
                  className="h-7 px-2 flex items-center gap-1 rounded-md border border-border text-muted-foreground hover:bg-muted hover:text-foreground transition-colors"
                >
                  <IconReceiptRefund size={14} />
                  <span className="text-xs">Return</span>
                  {linkedReturnCount > 0 && (
                    <span className="min-w-4 h-4 px-1 rounded-full bg-primary text-primary-foreground text-[10px] leading-4 text-center">
                      {linkedReturnCount}
                    </span>
                  )}
                </button>
              </div>
            }
          />

          {/* Totals and Notes */}
          <div className="grid grid-cols-3 gap-2 xl:gap-4 shrink-0">
            {/* Notes */}
            <div className="col-span-1 bg-card border rounded-lg p-2 xl:p-2.5">
              <Label className="text-xs font-medium mb-1 block">Notes / Narration</Label>
              <Textarea
                value={salesState.form.narration}
                onChange={(e) => { dispatch(setSalesNarration(e.target.value)); dispatch(setSalesHasUnsavedChanges(true)); }}
                placeholder="Additional notes or remarks..."
                className="min-h-7 h-8 xl:min-h-8 text-xs"
                disabled={isReadOnly}
              />
            </div>

            {/* Totals */}
            <div className="col-span-2 bg-card border rounded-lg p-2 xl:p-3 shrink-0">
              <div className="flex justify-between items-end">
                <div className="flex gap-3 items-end">
                  <div>
                    <Label className="text-xs font-medium mb-1 block">Discount %</Label>
                    <Input
                      type="number"
                      value={salesState.form.discount_rate || ''}
                      onChange={(e) => {
                        const rate = parseFloat(e.target.value) || 0;
                        dispatch(setSalesHasUnsavedChanges(true));
                        updateTotalsWithItems(salesState.items, rate, undefined);
                      }}
                      placeholder="0.00"
                      className="h-7 w-24 font-mono text-xs"
                      step="0.01"
                      disabled={isReadOnly}
                    />
                  </div>
                  <div>
                    <Label className="text-xs font-medium mb-1 block">
                      Discount ({isExportBusiness && salesState.currency_id ? (salesState.foreign_currency_code || salesState.foreign_currency_symbol || '$') : (currencyLabel || 'INR')})
                    </Label>
                    <Input
                      type="number"
                      value={salesState.form.discount_amount || ''}
                      onChange={(e) => {
                        const amount = parseFloat(e.target.value) || 0;
                        updateTotalsWithItems(salesState.items, undefined, amount);
                        dispatch(setSalesHasUnsavedChanges(true));
                      }}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') {
                          e.preventDefault();
                          document.getElementById('voucher-save-btn')?.focus();
                        }
                      }}
                      placeholder="0.00"
                      className="h-7 w-28 font-mono text-xs"
                      step="0.01"
                      disabled={isReadOnly}
                      id="voucher-discount-amount"
                    />
                  </div>
                  {voucherSettings?.enableFreightCharge && (
                    <div>
                      <Label className="text-xs font-medium mb-1 block">
                        Freight Charge ({isExportBusiness && salesState.currency_id ? (salesState.foreign_currency_code || salesState.foreign_currency_symbol || '$') : (currencyLabel || 'INR')})
                      </Label>
                      <Input
                        type="number"
                        value={salesState.form.freight_charge || ''}
                        onChange={(e) => {
                          const fc = parseFloat(e.target.value) || 0;
                          dispatch(setSalesHasUnsavedChanges(true));
                          updateTotalsWithItems(salesState.items, undefined, undefined, undefined, undefined, fc);
                        }}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') {
                            e.preventDefault();
                            document.getElementById('voucher-save-btn')?.focus();
                          }
                        }}
                        placeholder="0.00"
                        className="h-7 w-28 font-mono text-xs"
                        step="0.01"
                        disabled={isReadOnly}
                        id="voucher-freight-charge"
                      />
                    </div>
                  )}
                  <div className="flex flex-col justify-end">
                    <div className="flex items-center gap-1.5 mb-1">
                      <Checkbox
                        id="sales-round-off-toggle"
                        checked={autoRoundOff}
                        onCheckedChange={(checked) => {
                          const val = !!checked;
                          setAutoRoundOff(val);
                          setRoundOffAmount(undefined);
                          dispatch(setSalesHasUnsavedChanges(true));
                          updateTotalsWithItems(
                            salesState.items,
                            undefined,
                            undefined,
                            undefined,
                            undefined,
                            undefined,
                            val,
                            undefined
                          );
                        }}
                        disabled={isReadOnly}
                      />
                      <label htmlFor="sales-round-off-toggle" className="text-xs font-medium cursor-pointer select-none">
                        Round Off (.00)
                      </label>
                    </div>
                    {autoRoundOff && (
                      <Input
                        type="number"
                        value={roundOffAmount !== undefined ? roundOffAmount : (salesState.totals.roundOff ?? '')}
                        onChange={(e) => {
                          dispatch(setSalesHasUnsavedChanges(true));
                          if (e.target.value === '') {
                            setRoundOffAmount(undefined);
                            updateTotalsWithItems(
                              salesState.items,
                              undefined,
                              undefined,
                              undefined,
                              undefined,
                              undefined,
                              true,
                              undefined
                            );
                            return;
                          }
                          const val = parseFloat(e.target.value);
                          if (!isNaN(val)) {
                            setRoundOffAmount(val);
                            updateTotalsWithItems(
                              salesState.items,
                              undefined,
                              undefined,
                              undefined,
                              undefined,
                              undefined,
                              true,
                              val
                            );
                          }
                        }}
                        placeholder="0.00"
                        className="h-7 w-24 font-mono text-xs"
                        step="0.01"
                        disabled={isReadOnly}
                        title="Manual Round Off adjustment"
                      />
                    )}
                  </div>
                </div>
                <div className="text-right space-y-0.5">
                  <div className="flex justify-between items-center gap-2 text-xs">
                    <span className="text-muted-foreground">Subtotal:</span>
                    <span className="font-mono font-medium">
                      {isExportBusiness && salesState.currency_id
                        ? forexMoney(salesState.totals.subtotal)
                        : money(salesState.totals.subtotal)}
                    </span>
                  </div>
                  {salesState.totals.discount > 0 && (
                    <div className="text-xs font-mono text-muted-foreground">
                      Discount: {isExportBusiness && salesState.currency_id
                        ? forexMoney(salesState.totals.discount)
                        : money(salesState.totals.discount)}
                    </div>
                  )}
                  {salesState.form.freight_charge > 0 && (
                    <div className="text-xs font-mono text-muted-foreground">
                      Freight Charge: {isExportBusiness && salesState.currency_id
                        ? forexMoney(salesState.form.freight_charge)
                        : money(salesState.form.freight_charge)}
                    </div>
                  )}
                  {salesState.totals.tax > 0 && (
                    <div className="text-xs font-mono text-muted-foreground">
                      Tax: {isExportBusiness && salesState.currency_id
                        ? forexMoney(salesState.totals.tax)
                        : money(salesState.totals.tax)}
                    </div>
                  )}
                  {salesState.totals.roundOff !== undefined && Math.abs(salesState.totals.roundOff) > 0.0001 && (
                    <div className="flex justify-between items-center gap-2 text-xs font-mono text-muted-foreground">
                      <span>Round Off:</span>
                      <span>
                        {salesState.totals.roundOff > 0 ? '+' : ''}
                        {isExportBusiness && salesState.currency_id
                          ? forexMoney(salesState.totals.roundOff)
                          : money(salesState.totals.roundOff)}
                      </span>
                    </div>
                  )}
                  {linkedReturnTotal > 0 && (
                    <div className="flex justify-between items-center gap-2 text-xs font-mono text-red-600">
                      <span>Less Returns ({linkedReturnCount}):</span>
                      <span>-{isExportBusiness && salesState.currency_id ? forexMoney(linkedReturnTotal) : money(linkedReturnTotal)}</span>
                    </div>
                  )}
                  {linkedReturnTotal > 0 && (
                    <div className="text-xs font-mono text-muted-foreground">
                      Invoice Total: {isExportBusiness && salesState.currency_id
                        ? forexMoney(salesState.totals.grandTotal)
                        : money(salesState.totals.grandTotal)}
                    </div>
                  )}
                  {isExportBusiness && salesState.currency_id ? (
                    <div>
                      <div className="font-bold text-lg">{forexMoney(netPayableTotal)}</div>
                      <div className="text-xs text-muted-foreground">{money(netPayableTotal * salesState.exchange_rate)}</div>
                    </div>
                  ) : (
                    <div className="text-lg font-mono font-bold">{money(netPayableTotal)}</div>
                  )}
                </div>
              </div>
            </div>
          </div>

          {/* Bottom Actions - Hidden in viewing mode as they are in header */}
          {!isReadOnly && (
            <div className="flex justify-between items-center gap-2 pt-2 xl:pt-4 border-t shrink-0">
              {/* Left: Profit display (only when setting is enabled) */}
              {voucherSettings?.showInvoiceProfit ? (
                <div className="flex items-center gap-5 px-3 py-1.5 bg-muted/40 rounded-md border">
                  <div className="flex items-center gap-2 text-xs">
                    <span className="text-muted-foreground">Cost:</span>
                    <span className="font-mono font-medium text-orange-500">
                      {money(profitStats.totalCost)}
                    </span>
                  </div>
                  <div className="w-px h-4 bg-border" />
                  <div className="flex items-center gap-2 text-xs">
                    <span className="text-muted-foreground">Profit:</span>
                    <span className={`font-mono font-semibold ${profitStats.grossProfit >= 0 ? 'text-green-600' : 'text-red-600'}`}>
                      {money(profitStats.grossProfit)}
                      <span className="ml-1 text-[10px] opacity-70">({profitStats.profitPercent.toFixed(1)}%)</span>
                    </span>
                  </div>
                </div>
              ) : <div />}

              {/* Right: Action buttons */}
              <div className="flex gap-2">
                <Button
                  type="button"
                  variant="outline"
                  onClick={handleCancel}
                  className="h-9"
                  title="Cancel"
                >
                  <IconX size={16} />
                  Cancel
                </Button>
                <Button
                  type="submit"
                  disabled={salesState.loading}
                  className="h-9"
                  title="Save (Ctrl+S)"
                  id="voucher-save-btn"
                >
                  <IconCheck size={16} />
                  {salesState.loading ? 'Saving...' : (salesState.mode === 'editing' ? 'Update Invoice' : 'Save Invoice')}
                </Button>
              </div>
            </div>
          )}
        </form>
      </div>
    </div >
  );
}
