import { useEffect, useMemo, useRef, useState, useCallback } from 'react';
import { useDispatch, useSelector } from 'react-redux';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import {
  setSupplier,
  setVoucherDate,
  setReference,
  setNarration,
  setDiscountRate,
  setDiscountAmount,
  setFreightCharge,
  addItem,
  setPurchaseItems,
  updateItem,
  removeItem,
  setTotals,
  resetForm,
  setLoading,
  // Navigation Actions
  setPurchaseMode,
  setPurchaseCurrentVoucherId,
  setPurchaseCurrentVoucherNo,
  setPurchaseHasUnsavedChanges,
  setPurchaseNavigationData,
  setPurchaseCreatedByName,
  setActiveSectionWithParams,
  setPurchaseForexInfo,
  setPurchaseExchangeRate,
  clearPurchaseForex,
} from '@/store';
import type { RootState, AppDispatch } from '@/store';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Checkbox } from '@/components/ui/checkbox';
import { Textarea } from '@/components/ui/textarea';
import { Combobox } from '@/components/ui/combobox';
import {
  IconCheck,
  IconX,
  IconSettings2,
  IconBarcode,
} from '@tabler/icons-react';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { Switch } from '@/components/ui/switch';

// Global Voucher Components & Hooks
import { VoucherPageHeader } from '@/components/voucher/VoucherPageHeader';
import { VoucherShortcutPanel } from '@/components/voucher/VoucherShortcutPanel';
import { VoucherListViewSheet } from '@/components/voucher/VoucherListViewSheet';
import { useVoucherShortcuts } from '@/hooks/useVoucherShortcuts';

import { useVoucherNavigation } from '@/hooks/useVoucherNavigation';
import { useSyncRefresh } from '@/hooks/useSyncRefresh';
import { VoucherItemsSection, ColumnSettings, VoucherItemsSectionRef } from '@/components/voucher/VoucherItemsSection';
import { VoucherPartyBalance } from '@/components/voucher/VoucherPartyBalance';
import PaymentManagementDialog from '@/components/dialogs/PaymentManagementDialog';
import { usePrint } from '@/hooks/usePrint';
import SupplierDialog from '@/components/dialogs/SupplierDialog';
import ProductDialog from '@/components/dialogs/ProductDialog';
import BarcodeLabelDialog from '@/components/dialogs/BarcodeLabelDialog';
import PriceCategoryQuickEditDialog from '@/components/dialogs/PriceCategoryQuickEditDialog';
import { Product, ProductGroup, ProductUnitConversion, Unit, GstTaxSlab, api , triggerManualSync } from '@/lib/tauri';
import { buildProductUnitMap, getDefaultProductUnitId, getProductUnitRate } from '@/lib/product-units';
import { calculateVoucherDiscounts } from '@/lib/voucher-discount';
import { useCurrencyLabel, useMoney, useForexMoney } from '@/hooks/useMoney';
import { useMultiCurrencyEnabled } from '@/hooks/useMultiCurrency';

interface Party {
  id: number;
  name: string;
  type: 'customer' | 'supplier';
  group: string;
  address_line_1?: string;
  phone?: string;
}

export default function PurchaseInvoicePage() {
  const dispatch = useDispatch<AppDispatch>();
  const purchaseState = useSelector((state: RootState) => state.purchaseInvoice);
  const user = useSelector((state: RootState) => state.auth.user);
  const activeSectionParams = useSelector((state: RootState) => state.app.activeSectionParams);
  const isMultiCurrencyEnabled = useMultiCurrencyEnabled();
  const money = useMoney();
  const forexMoney = useForexMoney(
    purchaseState.foreign_currency_code || 'USD',
    purchaseState.foreign_currency_symbol || '$'
  );
  const currencyLabel = useCurrencyLabel();
  const [products, setProducts] = useState<Product[]>([]);
  const [productUnitConversions, setProductUnitConversions] = useState<ProductUnitConversion[]>([]);
  const [units, setUnits] = useState<Unit[]>([]);
  const [parties, setParties] = useState<Party[]>([]);
  const [isInitializing, setIsInitializing] = useState(true);
  const [showShortcuts, setShowShortcuts] = useState(false);
  const [showListView, setShowListView] = useState(false);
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
  const [voucherSettings, setVoucherSettings] = useState<{ columns: ColumnSettings[], autoPrint?: boolean, showPaymentModal?: boolean, enableBarcodePrinting?: boolean, enableFreightCharge?: boolean, skipToNextRowAfterQty?: boolean, skipToNextRowAfterProduct?: boolean, incrementQtyOnDuplicate?: boolean, taxInclusive?: boolean, updateRatesOnPurchase?: boolean, updatePurchaseRate?: boolean, updateSalesRate?: boolean, updateMrp?: boolean, updateCost?: boolean, updateSupplierOnPurchase?: boolean, showProductInfoOnHover?: boolean, allowTotalInput?: boolean, autoFocusParty?: boolean, autoFocusProduct?: boolean } | undefined>(undefined);
  const [partyBalance, setPartyBalance] = useState<number | null>(null);
  const [gstSlabs, setGstSlabs] = useState<GstTaxSlab[]>([]);
  const [gstDisabled, setGstDisabled] = useState(false);
  const [services, setServices] = useState<any[]>([]);

  const [productGroups, setProductGroups] = useState<ProductGroup[]>([]);
  const [showCreateProduct, setShowCreateProduct] = useState(false);
  const [newProductName, setNewProductName] = useState('');
  const [creatingProductRowIndex, setCreatingProductRowIndex] = useState<number | null>(null);
  const [masterProductsEnabled, setMasterProductsEnabled] = useState(false);

  const { print: printVoucher } = usePrint();

  // Create Supplier Shortcut State
  const [showCreateSupplier, setShowCreateSupplier] = useState(false);
  const [newSupplierName, setNewSupplierName] = useState('');

  // Barcode dialog state
  const [showBarcodeDialog, setShowBarcodeDialog] = useState(false);
  const [barcodeProducts, setBarcodeProducts] = useState<{ code: string; name: string; salesRate: number; quantity: number; supplierCode?: string; supplierName?: string }[]>([]);

  // Price Category Quick-Edit dialog state
  const [showPriceCatDialog, setShowPriceCatDialog] = useState(false);
  const [priceCatTargetProductId, setPriceCatTargetProductId] = useState('');
  const [priceCatTargetProductName, setPriceCatTargetProductName] = useState('');
  const [priceCatTargetUnitId, setPriceCatTargetUnitId] = useState('');
  const productUnitsByProduct = useMemo(
    () => buildProductUnitMap(productUnitConversions),
    [productUnitConversions]
  );
  const purchaseProductOptions = useMemo(() => {
    if (!masterProductsEnabled) return products;

    const selectableProducts = products.filter(product => !product.parent_product_id);
    const selectableIds = new Set(selectableProducts.map(product => String(product.id)));
    const referencedProductIds = new Set(
      purchaseState.items
        .filter(item => item.item_type !== 'service' && item.product_id)
        .map(item => String(item.product_id))
    );

    const referencedChildProducts = products.filter(product =>
      product.parent_product_id &&
      referencedProductIds.has(String(product.id)) &&
      !selectableIds.has(String(product.id))
    );

    return [...selectableProducts, ...referencedChildProducts];
  }, [masterProductsEnabled, products, purchaseState.items]);

  // Refs for focus management
  const formRef = useRef<HTMLFormElement>(null);
  const supplierRef = useRef<HTMLDivElement>(null);
  const partyComboRef = useRef<HTMLButtonElement>(null);
  const voucherItemsRef = useRef<VoucherItemsSectionRef>(null);

  // Ref to track if auto-print is pending after payment dialog
  const autoPrintPending = useRef(false);
  // Ref to track if barcode dialog should open after print preview / payment
  const barcodePending = useRef(false);
  const loadingVoucherIdRef = useRef<string | null>(null);

  // Auto Round Off State
  const [globalAutoRoundOff, setGlobalAutoRoundOff] = useState(false);
  const [autoRoundOff, setAutoRoundOff] = useState(false);
  const [roundOffAmount, setRoundOffAmount] = useState<number | undefined>(undefined);
  const [roundOffStrategy, setRoundOffStrategy] = useState<'standard' | 'down'>('standard');

  // Load initial data
  useEffect(() => {
    const loadData = async () => {
      try {
        const [productsData, unitsData, productUnitConversionsData, accountsData, settingsData, groupsData, gstSettings, slabsData, servicesData, masterSettingVal, globalBarcodeVal, roundOffSettingVal, roundOffStrategyVal] = await Promise.all([
          invoke<Product[]>('get_products'),
          invoke<Unit[]>('get_units'),
          invoke<ProductUnitConversion[]>('get_all_product_unit_conversions'),
          invoke<any[]>('get_accounts_by_groups', { groups: ['Accounts Receivable', 'Accounts Payable', 'Cash', 'Bank Account'] }),
          invoke<any>('get_voucher_settings', { voucherType: 'purchase_invoice' }).catch(() => null),
          invoke<ProductGroup[]>('get_product_groups'),
          api.gst.getSettings().catch(() => null),
          api.gst.getSlabs().catch(() => [] as GstTaxSlab[]),
          invoke<any[]>('get_services').catch(() => []),
          invoke<string | null>('get_app_setting', { key: 'enable_master_products' }).catch(() => null),
          invoke<string | null>('get_app_setting', { key: 'enable_barcode_printing' }).catch(() => null),
          invoke<string | null>('get_app_setting', { key: 'auto_round_off_vouchers' }).catch(() => null),
          invoke<string | null>('get_app_setting', { key: 'round_off_strategy' }).catch(() => null),
        ]);
        setProducts(productsData);
        setUnits(unitsData);
        setProductUnitConversions(productUnitConversionsData);
        const isRoundOffDefault = roundOffSettingVal === 'true';
        setGlobalAutoRoundOff(isRoundOffDefault);
        setAutoRoundOff(isRoundOffDefault);
        if (roundOffStrategyVal === 'down') {
          setRoundOffStrategy('down');
        }
        const isGlobalBarcodeEnabled = globalBarcodeVal === 'true';
        if (settingsData) {
          setVoucherSettings({
            ...settingsData,
            enableBarcodePrinting: settingsData.enableBarcodePrinting !== undefined ? settingsData.enableBarcodePrinting : isGlobalBarcodeEnabled
          });
        } else if (isGlobalBarcodeEnabled) {
          setVoucherSettings({ columns: [], enableBarcodePrinting: true });
        }
        setProductGroups(groupsData);
        setServices(servicesData);
        setMasterProductsEnabled(masterSettingVal === 'true');
        // Only show GST columns if GST is enabled for this voucher type (or globally if unset)
        const effectiveGstEnabled = settingsData?.enableTax !== undefined
          ? settingsData.enableTax
          : !!gstSettings?.gst_enabled;
        if (effectiveGstEnabled) {
          setGstSlabs(slabsData);
        }

        const combinedParties = accountsData.map(acc => ({
          id: acc.id,
          name: acc.account_name,
          type: acc.account_group === 'Accounts Payable' ? 'supplier' as const : 'customer' as const,
          group: acc.account_group as string,
          address_line_1: acc.address_line_1 as string | undefined,
          phone: acc.phone as string | undefined,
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
            type: acc.account_group === 'Accounts Payable' ? 'supplier' as const : 'customer' as const,
            group: acc.account_group as string,
            address_line_1: acc.address_line_1 as string | undefined,
            phone: acc.phone as string | undefined,
          })));
        })
        .catch(console.error);
    }, []),
    onVouchersChange: useCallback(() => {
      if (purchaseState.currentVoucherId) {
        Promise.all([
          invoke<string | null>('get_previous_voucher_id', { voucherType: 'purchase_invoice', currentId: purchaseState.currentVoucherId }),
          invoke<string | null>('get_next_voucher_id', { voucherType: 'purchase_invoice', currentId: purchaseState.currentVoucherId }),
        ]).then(([prevId, nextId]) => {
          dispatch(setPurchaseNavigationData({
            hasPrevious: prevId !== null,
            hasNext: nextId !== null,
            previousId: prevId,
            nextId: nextId,
          }));
        }).catch(console.error);
      }
    }, [purchaseState.currentVoucherId, dispatch]),
  });


  useEffect(() => {
    if (purchaseState.currentVoucherId) {
      setSavedInvoiceId(undefined);
      setSavedInvoiceNo(undefined);
      setSavedInvoiceDate(undefined);
      setSavedInvoiceAmount(0);
      setSavedPartyName('');
      setSavedIsCashBankParty(false);
    }
  }, [purchaseState.currentVoucherId]);

  // Default Party Selection Effect
  useEffect(() => {
    if (purchaseState.mode === 'new' && purchaseState.form.supplier_id === 0 && parties.length > 0) {
      // Default to "Cash Purchase" account if available, otherwise first party
      const cashPurchaseAccount = parties.find(p => p.name === 'Cash');
      const defaultParty = cashPurchaseAccount || parties[0];

      if (defaultParty) {
        dispatch(setSupplier({
          id: defaultParty.id,
          name: defaultParty.name,
          type: defaultParty.type
        }));
        invoke<number>('get_account_balance', { accountId: defaultParty.id })
          .then(bal => setPartyBalance(bal))
          .catch(console.error);
      }
    }
  }, [purchaseState.mode, purchaseState.form.supplier_id, parties, dispatch]);

  // Auto-focus party or product when opening a new voucher (if setting enabled)
  useEffect(() => {
    if (purchaseState.mode === 'new' && !purchaseState.currentVoucherId) {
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
  }, [purchaseState.mode, purchaseState.currentVoucherId, voucherSettings?.autoFocusParty, voucherSettings?.autoFocusProduct]);

  // Auto-add first line if empty and in new mode.
  // NOTE: we also guard on !isInitializing so that voucherSettings (column defaults)
  // are guaranteed to be loaded before handleAddItem reads them. Without this guard,
  // the effect fires as soon as products.length > 0 — before the settings are set —
  // and the user's configured Count/Deduction defaults are silently ignored.
  useEffect(() => {
    if (!isInitializing && purchaseState.mode === 'new' && purchaseState.items.length === 0 && products.length > 0) {
      handleAddItem();
    }
  }, [isInitializing, purchaseState.mode, products.length, purchaseState.items.length]);

  const markUnsaved = () => {
    if (!purchaseState.hasUnsavedChanges && purchaseState.mode !== 'viewing') {
      dispatch(setPurchaseHasUnsavedChanges(true));
    }
  };

  const handleLoadVoucher = async (id: string) => {
    if (loadingVoucherIdRef.current === id) return;
    loadingVoucherIdRef.current = id;
    try {
      dispatch(setLoading(true));
      dispatch(setPurchaseHasUnsavedChanges(false));

      // Fetch voucher header
      const voucher = await invoke<any>('get_purchase_invoice', { id });

      // Fetch items
      const items = await invoke<any[]>('get_purchase_invoice_items', { voucherId: id });

      // Setup Items

      // Set the actual voucher number (after resetForm to prevent it from being cleared)
      dispatch(setPurchaseCurrentVoucherNo(voucher.voucher_no));

      // Re-dispatch form data because resetForm cleared it
      dispatch(setSupplier({
        id: voucher.supplier_id,
        name: voucher.supplier_name,
        type: voucher.party_type
      }));
      invoke<number>('get_account_balance', { accountId: voucher.supplier_id })
        .then(bal => setPartyBalance(bal))
        .catch(console.error);
      setLoadedInvoiceAmount(voucher.grand_total || 0);
      setLoadedPartyId(voucher.supplier_id);
      dispatch(setVoucherDate(voucher.voucher_date));
      dispatch(setReference(voucher.reference || ''));
      dispatch(setNarration(voucher.narration || ''));

      // Load discount fields from backend
      dispatch(setDiscountRate(voucher.discount_rate || 0));
      dispatch(setDiscountAmount(voucher.discount_amount || 0));
      dispatch(setFreightCharge(voucher.freight_charge || 0));

      // Set Creator Name
      dispatch(setPurchaseCreatedByName(voucher.created_by_name));

      if (voucher.currency_id) {
        dispatch(
          setPurchaseForexInfo({
            currency_id: voucher.currency_id,
            code: voucher.foreign_currency_code || '',
            symbol: voucher.foreign_currency_symbol || '',
          })
        );
        dispatch(setPurchaseExchangeRate(voucher.exchange_rate || 1.0));
      } else {
        dispatch(clearPurchaseForex());
      }

      // Add items
      const mappedItems = items.map(item => ({
        item_type: item.item_type || (item.service_id ? 'service' : 'product'),
        service_id: item.service_id || null,
        product_id: item.product_id || 0,
        product_code: item.product_code,
        product_name: item.product_name || item.description,
        unit_id: item.unit_id,
        base_quantity: item.base_quantity,
        hsn_sac_code: item.hsn_sac_code,
        gst_slab_id: item.gst_slab_id,
        resolved_gst_rate: item.resolved_gst_rate,
        cgst_rate: item.cgst_rate,
        sgst_rate: item.sgst_rate,
        igst_rate: item.igst_rate,
        cgst_amount: item.cgst_amount,
        sgst_amount: item.sgst_amount,
        igst_amount: item.igst_amount,
        description: item.description || '',
        initial_quantity: item.initial_quantity,
        count: item.count,
        deduction_per_unit: item.deduction_per_unit,
        rate: item.rate,
        tax_rate: item.tax_rate,
        discount_percent: item.discount_percent || 0,
        discount_amount: item.discount_amount || 0,
        sales_rate: item.sales_rate, // NOTE: backend currently doesn't return this in invoice item so it might be undefined initially, but that's fine
        mrp: item.mrp,
        id: item.id.toString() // Ensure ID is string for UI
      }));



      dispatch(setPurchaseItems(mappedItems));

      const loadedGstDisabled = (voucher as any).gst_disabled !== undefined && (voucher as any).gst_disabled !== null
        ? Boolean((voucher as any).gst_disabled)
        : (voucher.tax_amount === 0 && items.length > 0 && items.every((i: any) => i.resolved_gst_rate === 0 || i.tax_amount === 0));
      setGstDisabled(loadedGstDisabled);

      const loadedRoundOff = typeof (voucher as any).round_off === 'number' ? (voucher as any).round_off : 0;
      const hasRoundOff = Math.abs(loadedRoundOff) > 0.0001;
      setAutoRoundOff(hasRoundOff);
      setRoundOffAmount(hasRoundOff ? loadedRoundOff : undefined);

      // Recalculate totals from the exact saved discount amount when present.
      updateTotalsWithItems(
        mappedItems,
        voucher.discount_amount ? undefined : voucher.discount_rate,
        voucher.discount_amount || undefined,
        loadedGstDisabled,
        voucher.freight_charge || 0,
        hasRoundOff,
        hasRoundOff ? loadedRoundOff : undefined
      );

      dispatch(setPurchaseHasUnsavedChanges(false));
    } catch (e) {
      console.error(e);
      toast.error('Failed to load voucher');
    } finally {
      dispatch(setLoading(false));
      loadingVoucherIdRef.current = null;
    }
  };

  const nav = useVoucherNavigation({
    voucherType: 'purchase_invoice',
    sliceState: purchaseState,
    actions: {
      setMode: setPurchaseMode,
      setCurrentVoucherId: setPurchaseCurrentVoucherId,
      setCurrentVoucherNo: setPurchaseCurrentVoucherNo,
      setNavigationData: setPurchaseNavigationData,
      setHasUnsavedChanges: setPurchaseHasUnsavedChanges,
      resetForm: resetForm
    },
    onLoadVoucher: handleLoadVoucher,
    onDelete: () => handleDelete()
  });

  useEffect(() => {
    if (activeSectionParams?.voucherId) {
      const vId = activeSectionParams.voucherId;
      dispatch(setPurchaseMode('viewing'));
      dispatch(setPurchaseCurrentVoucherId(vId));
      handleLoadVoucher(vId);
      dispatch(setActiveSectionWithParams({ section: 'purchase', params: undefined }));
    }
  }, [activeSectionParams?.voucherId]);

  const handleAddItem = (insertAt?: number) => {
    // Get defaults from settings.
    // IMPORTANT: 0 is a valid user-configured default (e.g. no deduction).
    // We only fall back to hardcoded values when the column has NO defaultValue set at all.
    const getDesc = (id: string) => {
      const col = voucherSettings?.columns.find(c => c.id === id);
      if (col && col.defaultValue != null && col.defaultValue !== '') {
        // User explicitly saved a value — use it even if it's 0
        return col.defaultValue;
      }
      // Hardcoded fallbacks when no setting exists
      if (id === 'count') return 1;
      if (id === 'deduction') return 1.5;
      return 0;
    };

    // Helper to safely parse
    const parseNum = (val: string | number) => typeof val === 'string' ? parseFloat(val) : val;

    dispatch(
      addItem({
        insertAt,
        product_id: 0,
        product_name: '',
        description: '',
        initial_quantity: parseNum(getDesc('quantity') as string | number),
        // No || 1 fallback — if the user set count=0 that is intentional
        count: parseNum(getDesc('count') as string | number),
        deduction_per_unit: parseNum(getDesc('deduction') as string | number),
        rate: parseNum(getDesc('rate') as string | number),
        tax_rate: parseNum(getDesc('tax_rate') as string | number),
        discount_percent: 0,
        discount_amount: 0,
      })
    );
    markUnsaved();
  };

  const handleRemoveItem = (index: number) => {
    if (purchaseState.items.length === 1) {
      toast.error('At least one item is required');
      return;
    }
    const updatedItems = purchaseState.items.filter((_, i) => i !== index);
    dispatch(removeItem(index));
    updateTotalsWithItems(updatedItems);
    markUnsaved();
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
          'purchase',
          product.unit_id
        );
        const rate = getProductUnitRate(
          productConversions,
          defaultUnitId,
          'purchase',
          product.purchase_rate || 0
        );
        const isMasterProduct = masterProductsEnabled && product.is_master === 1;
        const salesRate = isMasterProduct ? undefined : product.sales_rate;
        const mrp = isMasterProduct ? undefined : product.mrp;
        finalValue = value;

        // Deduction precedence: Product > Voucher default
        const getVoucherDefaultDeduction = () => {
          const col = voucherSettings?.columns.find(c => c.id === 'deduction');
          if (col && col.defaultValue != null && col.defaultValue !== '') {
            const parsed = typeof col.defaultValue === 'string' ? parseFloat(col.defaultValue) : col.defaultValue;
            return isNaN(parsed) ? 1.5 : parsed;
          }
          return 1.5;
        };

        const resolvedDeduction = (product.purchase_deduction && product.purchase_deduction > 0)
          ? product.purchase_deduction
          : getVoucherDefaultDeduction();

        const currentItem = purchaseState.items[index];
        const initialQty = options?.initialQuantity !== undefined ? options.initialQuantity : currentItem.initial_quantity;
        const currentCount = currentItem.count ?? 1;
        const grossAmount = (initialQty - currentCount * resolvedDeduction) * rate;
        let discountAmount = currentItem.discount_amount;
        let discountPercent = currentItem.discount_percent;
        if (currentItem.discount_type === 'percent' && currentItem.discount_percent > 0) {
          discountAmount = parseFloat(((grossAmount * currentItem.discount_percent) / 100).toFixed(2));
        } else if (grossAmount > 0 && discountAmount > 0) {
          discountPercent = parseFloat(((discountAmount / grossAmount) * 100).toFixed(2));
        }

        const updatedItems = [...purchaseState.items];
        const updatedItemData = {
          item_type: 'product' as const,
          product_id: value,
          service_id: null,
          product_name: product.name,
          unit_id: defaultUnitId,
          rate,
          deduction_per_unit: resolvedDeduction,
          discount_amount: discountAmount,
          discount_percent: discountPercent,
          sales_rate: salesRate,
          mrp,
          ...(options?.initialQuantity !== undefined ? { initial_quantity: options.initialQuantity } : {}),
        };
        updatedItems[index] = {
          ...updatedItems[index],
          ...updatedItemData,
        };
        dispatch(
          updateItem({
            index,
            data: updatedItemData,
          })
        );
        updateTotalsWithItems(updatedItems);
        markUnsaved();
        return;
      }
    }

    if (field === 'service_id') {
      const service = services.find((s) => String(s.id) === String(value));
      if (service) {
        finalValue = value;
        const updatedItems = [...purchaseState.items];
        updatedItems[index] = {
          ...updatedItems[index],
          item_type: 'service',
          service_id: value,
          product_id: 0,
          product_name: service.name,
          unit_id: service.unit_id || null,
          hsn_sac_code: service.hsn_sac_code || '',
          gst_slab_id: service.gst_slab_id || '',
          rate: service.purchase_rate || 0,
        };
        dispatch(
          updateItem({
            index,
            data: {
              item_type: 'service',
              service_id: value,
              product_id: 0,
              product_name: service.name,
              unit_id: service.unit_id || null,
              hsn_sac_code: service.hsn_sac_code || '',
              gst_slab_id: service.gst_slab_id || '',
              rate: service.purchase_rate || 0,
            },
          })
        );
        updateTotalsWithItems(updatedItems);
        markUnsaved();
        return;
      }
    }

    if (field === 'unit_id') {
      const currentItem = purchaseState.items[index];
      const productId = String(currentItem.product_id);
      const product = products.find((p) => String(p.id) === productId);
      const rate = getProductUnitRate(
        productUnitsByProduct[productId],
        value,
        'purchase',
        product?.purchase_rate || currentItem.rate || 0
      );
      finalValue = value;
      const updatedItems = [...purchaseState.items];
      updatedItems[index] = {
        ...updatedItems[index],
        unit_id: value,
        rate
      };
      dispatch(updateItem({ index, data: { unit_id: value, rate } }));
      updateTotalsWithItems(updatedItems);
      markUnsaved();
      return;
    }

    const updatedItems = [...purchaseState.items];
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
    dispatch(updateItem({ index, data: item }));
    updateTotalsWithItems(updatedItems);
    markUnsaved();
  };

  const updateTotalsWithItems = (
    items: any[],
    discountRate?: number,
    discountAmount?: number,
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

    const resolveItemGstRate = (item: any) => {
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

    const effectiveFreight = freightCharge !== undefined ? freightCharge : (purchaseState.form.freight_charge || 0);
    const effectiveAutoRoundOff = autoRoundOffOverride !== undefined ? autoRoundOffOverride : autoRoundOff;
    const effectiveRoundOffAmount = manualRoundOffOverride !== undefined ? manualRoundOffOverride : roundOffAmount;

    const calculation = calculateVoucherDiscounts(items, {
      discountRate:
        discountRate !== undefined
          ? discountRate
          : discountAmount !== undefined
            ? undefined
            : (purchaseState.form.discount_rate || undefined),
      discountAmount:
        discountAmount !== undefined
          ? discountAmount
          : discountRate !== undefined
            ? undefined
            : (purchaseState.form.discount_amount || undefined),
      freightCharge: effectiveFreight,
      autoRoundOff: effectiveAutoRoundOff,
      manualRoundOff: effectiveRoundOffAmount,
      roundOffStrategy,
      taxInclusive: !!voucherSettings?.taxInclusive,
      resolveGstRate: resolveItemGstRate,
    });

    dispatch(setDiscountRate(calculation.discountRate));
    dispatch(setDiscountAmount(calculation.discountAmount));
    dispatch(setFreightCharge(effectiveFreight));
    dispatch(setTotals({
      subtotal: calculation.subtotal,
      discount: calculation.discountAmount,
      tax: calculation.tax,
      roundOff: calculation.roundOff,
      grandTotal: calculation.grandTotal
    }));
  };

  useEffect(() => {
    if (!isInitializing && purchaseState.items.length > 0) {
      updateTotalsWithItems(purchaseState.items);
    }
  }, [gstDisabled]);

  const handleSubmit = async (e?: React.FormEvent) => {
    e?.preventDefault();

    if (purchaseState.items.length === 0) {
      toast.error('Add at least one item');
      return;
    }

    // Validate each item
    const hasInvalidItems = purchaseState.items.some(item => {
      const isService = item.item_type === 'service';
      const finalQty = item.initial_quantity - item.count * item.deduction_per_unit;
      if (isService) return !item.service_id || finalQty <= 0 || item.rate <= 0;
      return !item.product_id || finalQty <= 0 || item.rate <= 0;
    });

    if (hasInvalidItems) {
      toast.error('All items must have a product/service selected, a positive final quantity, and a non-zero rate');
      return;
    }

    if (!purchaseState.form.supplier_id) {
      toast.error('Select a party');
      return;
    }

    try {
      dispatch(setLoading(true));
      // Snapshot items NOW before any async ops or state resets, indexed by submission order.
      // Used in barcode capture below to get sales_rate even for master-product rows
      // (where the backend replaces master product_id with a new child product_id).
      const submittedItemsSnapshot = purchaseState.items.map(it => ({
        product_id: String(it.product_id || ''),
        sales_rate: it.sales_rate,
        product_name: it.product_name,
        quantity: it.initial_quantity - it.count * it.deduction_per_unit,
      }));
      // Will be set by whichever save branch runs, for use in barcode capture & products refresh.
      let savedVoucherIdForBarcode: string | null = null;
      let hasMasterProductItems = false;
      if (purchaseState.mode === 'editing' && purchaseState.currentVoucherId) {
        await invoke('update_purchase_invoice', {
          id: purchaseState.currentVoucherId,
          invoice: {
            supplier_id: purchaseState.form.supplier_id,
            party_type: purchaseState.form.party_type,
            voucher_date: purchaseState.form.voucher_date,
            reference: purchaseState.form.reference || null,
            narration: purchaseState.form.narration || null,
            discount_rate: purchaseState.form.discount_rate || null,
            discount_amount: purchaseState.form.discount_amount || null,
            freight_charge: purchaseState.form.freight_charge || null,
            round_off: purchaseState.totals.roundOff || null,
            currency_id: isMultiCurrencyEnabled ? purchaseState.currency_id : null,
            exchange_rate: isMultiCurrencyEnabled && purchaseState.currency_id ? purchaseState.exchange_rate : 1.0,
            items: purchaseState.items.map(item => ({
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
              // Passed to backend for master product child creation
              sales_rate: item.sales_rate !== undefined ? item.sales_rate : null,
              mrp: item.mrp !== undefined ? item.mrp : null,
            })),
            tax_inclusive: voucherSettings?.taxInclusive ?? false,
            gst_disabled: gstDisabled,
          },
        });

        toast.success('Purchase invoice updated successfully');
        triggerManualSync(null, false).catch(console.error);

        if (voucherSettings?.updateRatesOnPurchase || masterProductsEnabled) {
          const ratesToUpdate = purchaseState.items
            .filter(item => item.product_id && item.item_type !== 'service')
            .map(item => {
              const product = products.find(p => String(p.id) === String(item.product_id));
              return {
                id: item.product_id?.toString() || '',
                purchase_rate: voucherSettings?.updatePurchaseRate !== false ? item.rate : (product?.purchase_rate || 0),
                sales_rate: voucherSettings?.updateSalesRate !== false ? (item.sales_rate !== undefined ? item.sales_rate : product?.sales_rate || 0) : (product?.sales_rate || 0),
                mrp: voucherSettings?.updateMrp !== false ? (item.mrp !== undefined ? item.mrp : product?.mrp || 0) : (product?.mrp || 0),
                cost: voucherSettings?.updateCost !== false ? item.rate : (product?.cost || 0),
              };
            });
          
          if (ratesToUpdate.length > 0) {
            await invoke('update_multiple_product_rates', { rates: ratesToUpdate }).catch(console.error);
          }
        }

        if (voucherSettings?.updateSupplierOnPurchase && purchaseState.form.supplier_id) {
          const suppliersToUpdate = purchaseState.items
            .filter(item => item.product_id && item.item_type !== 'service')
            .map(item => ({
              id: item.product_id?.toString() || '',
              supplier_id: String(purchaseState.form.supplier_id),
            }));

          if (suppliersToUpdate.length > 0) {
            await api.products.updateMultipleSuppliers(suppliersToUpdate).catch(console.error);
          }
        }

        // Capture the voucher ID for barcode product fetch after the branch
        savedVoucherIdForBarcode = purchaseState.currentVoucherId;
        hasMasterProductItems = masterProductsEnabled && purchaseState.items.some(
          it => it.item_type !== 'service' && products.find(p => String(p.id) === String(it.product_id))?.is_master === 1
        );

        // Prepare state for Payment Dialog & Print (persist before reset)
        setSavedInvoiceId(purchaseState.currentVoucherId);
        setSavedInvoiceNo(purchaseState.currentVoucherNo);
        setSavedInvoiceDate(purchaseState.form.voucher_date);
        setSavedInvoiceAmount(purchaseState.totals.grandTotal);
        const supplier = parties.find(p => p.id === purchaseState.form.supplier_id);
        setSavedPartyName(supplier?.name || 'Cash');

        // Check if party is a Cash or Bank account
        const isCashBankParty = supplier?.group === 'Cash' || supplier?.group === 'Bank Account';
        setSavedIsCashBankParty(isCashBankParty);

        // Show payment dialog if enabled
        const shouldShowPaymentModal = voucherSettings?.showPaymentModal !== false;
        if (shouldShowPaymentModal) {
          if (voucherSettings?.autoPrint) {
            autoPrintPending.current = true;
          }
          if (voucherSettings?.enableBarcodePrinting) {
            barcodePending.current = true;
          }
          setShowQuickPayment(true);
        } else {
          // Payment modal disabled: skip to print/barcode
          if (voucherSettings?.autoPrint) {
            if (voucherSettings?.enableBarcodePrinting) {
              barcodePending.current = true;
            }
            const idToPrint = purchaseState.currentVoucherId;
            if (idToPrint) setTimeout(() => {
              printVoucher({ voucherId: idToPrint, voucherType: 'purchase_invoice', filename: purchaseState.currentVoucherNo }).then(() => {
                if (barcodePending.current) { barcodePending.current = false; setShowBarcodeDialog(true); }
              });
            }, 100);
          } else if (voucherSettings?.enableBarcodePrinting) {
            setShowBarcodeDialog(true);
          }
        }
      } else {
        const newInvoiceId = await invoke<string>('create_purchase_invoice', {
          invoice: {
            supplier_id: purchaseState.form.supplier_id,
            party_type: purchaseState.form.party_type,
            voucher_date: purchaseState.form.voucher_date,
            reference: purchaseState.form.reference || null,
            narration: purchaseState.form.narration || null,
            discount_rate: purchaseState.form.discount_rate || null,
            discount_amount: purchaseState.form.discount_amount || null,
            freight_charge: purchaseState.form.freight_charge || null,
            round_off: purchaseState.totals.roundOff || null,
            currency_id: isMultiCurrencyEnabled ? purchaseState.currency_id : null,
            exchange_rate: isMultiCurrencyEnabled && purchaseState.currency_id ? purchaseState.exchange_rate : 1.0,
            items: purchaseState.items.map(item => ({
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
              // Passed to backend for master product child creation
              sales_rate: item.sales_rate !== undefined ? item.sales_rate : null,
              mrp: item.mrp !== undefined ? item.mrp : null,
            })),
            user_id: user?.id.toString(),
            tax_inclusive: voucherSettings?.taxInclusive ?? false,
            gst_disabled: gstDisabled,
          },
        });
        toast.success('Purchase invoice created successfully');
        triggerManualSync(null, false).catch(console.error);

        // Capture the new voucher ID for barcode product fetch after the branch
        savedVoucherIdForBarcode = newInvoiceId;
        hasMasterProductItems = masterProductsEnabled && purchaseState.items.some(
          it => it.item_type !== 'service' && products.find(p => String(p.id) === String(it.product_id))?.is_master === 1
        );

        // Auto-prompt for payment after creating invoice
        setSavedInvoiceAmount(purchaseState.totals.grandTotal);
        setSavedInvoiceId(newInvoiceId);
        setSavedInvoiceDate(purchaseState.form.voucher_date);

        // Fetch new invoice to get the generated voucher number
        const newInvoice = await invoke<any>('get_purchase_invoice', { id: newInvoiceId });
        setSavedInvoiceNo(newInvoice.voucher_no);

        const supplier = parties.find(p => p.id === purchaseState.form.supplier_id);
        const partyName = supplier?.name || 'Cash';
        setSavedPartyName(partyName);

        // Check if party is a Cash or Bank account
        const isCashBankParty = supplier?.group === 'Cash' || supplier?.group === 'Bank Account';
        setSavedIsCashBankParty(isCashBankParty);

        if (voucherSettings?.updateRatesOnPurchase || masterProductsEnabled) {
          const ratesToUpdate = purchaseState.items
            .filter(item => item.product_id && item.item_type !== 'service')
            .map(item => {
              const product = products.find(p => String(p.id) === String(item.product_id));
              return {
                id: item.product_id?.toString() || '',
                purchase_rate: voucherSettings?.updatePurchaseRate !== false ? item.rate : (product?.purchase_rate || 0),
                sales_rate: voucherSettings?.updateSalesRate !== false ? (item.sales_rate !== undefined ? item.sales_rate : product?.sales_rate || 0) : (product?.sales_rate || 0),
                mrp: voucherSettings?.updateMrp !== false ? (item.mrp !== undefined ? item.mrp : product?.mrp || 0) : (product?.mrp || 0),
                cost: voucherSettings?.updateCost !== false ? item.rate : (product?.cost || 0),
              };
            });
          
          if (ratesToUpdate.length > 0) {
            await invoke('update_multiple_product_rates', { rates: ratesToUpdate }).catch(console.error);
          }
        }

        if (voucherSettings?.updateSupplierOnPurchase && purchaseState.form.supplier_id) {
          const suppliersToUpdate = purchaseState.items
            .filter(item => item.product_id && item.item_type !== 'service')
            .map(item => ({
              id: item.product_id?.toString() || '',
              supplier_id: String(purchaseState.form.supplier_id),
            }));

          if (suppliersToUpdate.length > 0) {
            await api.products.updateMultipleSuppliers(suppliersToUpdate).catch(console.error);
          }
        }

        if (isCashBankParty) {
          const shouldShowPaymentModal = voucherSettings?.showPaymentModal !== false;
          if (shouldShowPaymentModal) {
            // Cash/Bank party: show payment modal for split opportunity
            if (voucherSettings?.autoPrint) {
              autoPrintPending.current = true;
            }
            if (voucherSettings?.enableBarcodePrinting) {
              barcodePending.current = true;
            }
            setShowQuickPayment(true);
          } else {
            // Payment modal disabled: skip to print/barcode
            if (voucherSettings?.autoPrint) {
              if (voucherSettings?.enableBarcodePrinting) {
                barcodePending.current = true;
              }
              setTimeout(() => {
                printVoucher({ voucherId: newInvoiceId, voucherType: 'purchase_invoice', filename: newInvoice.voucher_no }).then(() => {
                  if (barcodePending.current) { barcodePending.current = false; setShowBarcodeDialog(true); }
                });
              }, 100);
            } else if (voucherSettings?.enableBarcodePrinting) {
              setShowBarcodeDialog(true);
            }
          }
        } else {
          // Regular party: check payment modal setting
          const shouldShowPaymentModal = voucherSettings?.showPaymentModal !== false;

          if (shouldShowPaymentModal) {
            if (voucherSettings?.autoPrint) {
              autoPrintPending.current = true;
            }
            if (voucherSettings?.enableBarcodePrinting) {
              barcodePending.current = true;
            }
            setShowQuickPayment(true);
          } else {
            // Payment modal disabled for non-cash parties: invoice remains unpaid
            if (voucherSettings?.autoPrint) {
              setTimeout(() => {
                printVoucher({ voucherId: newInvoiceId, voucherType: 'purchase_invoice', filename: newInvoice.voucher_no });
              }, 100);
            } else if (voucherSettings?.enableBarcodePrinting) {
              // No print preview, but barcode is enabled — open barcode dialog directly
              barcodePending.current = false;
              setShowBarcodeDialog(true);
            }
          }
        }
      }

      // Capture products for barcode dialog before form resets.
      // Fetch fresh items from the backend so that master-product child codes
      // (generated during save) are reflected immediately instead of reading
      // stale codes from the local products state.
      if (voucherSettings?.enableBarcodePrinting) {
        const savedVoucherId = savedVoucherIdForBarcode;
        try {
          const freshItems = savedVoucherId
            ? await invoke<any[]>('get_purchase_invoice_items', { voucherId: savedVoucherId })
            : [];
          // Filter to only product lines (not services), maintaining submission order
          const productFreshItems = freshItems.filter((fi: any) => fi.product_id && fi.item_type !== 'service');
          const productSnapshotItems = submittedItemsSnapshot.filter(it => it.product_id && it.product_id !== '0');
          const barcodeItems = productFreshItems.map((fi: any, idx: number) => {
            // Match by submission index — the backend preserves item order.
            // This is critical for master products: fi.product_id is the new child UUID
            // while the snapshot item still holds the master UUID, so id-matching fails.
            const snapshotItem = productSnapshotItems[idx];
            const salesRate = snapshotItem?.sales_rate !== undefined && snapshotItem.sales_rate !== null
              ? snapshotItem.sales_rate
              : (fi.rate || 0); // fi.rate is purchase rate — only used as last resort
            const supplier = parties.find(p => p.id === purchaseState.form.supplier_id);
            return {
              code: fi.product_code || '',
              name: fi.product_name || snapshotItem?.product_name || '',
              salesRate,
              quantity: fi.final_quantity ?? snapshotItem?.quantity ?? 0,
              supplierCode: supplier?.id ? String(supplier.id) : '',
              supplierName: supplier?.name || '',
            };
          });
          setBarcodeProducts(barcodeItems);
        } catch {
          // Fallback to snapshot if fetch fails
          const barcodeItems = submittedItemsSnapshot
            .filter(it => it.product_id && it.product_id !== '0')
            .map(it => {
              const product = products.find(p => String(p.id) === it.product_id);
              const supplier = parties.find(p => p.id === purchaseState.form.supplier_id);
              return {
                code: product?.code || '',
                name: product?.name || it.product_name || '',
                salesRate: it.sales_rate !== undefined && it.sales_rate !== null
                  ? it.sales_rate
                  : (product?.sales_rate || 0),
                quantity: it.quantity,
                supplierCode: product?.supplier_id || (supplier?.id ? String(supplier.id) : ''),
                supplierName: product?.supplier_name || supplier?.name || '',
              };
            });
          setBarcodeProducts(barcodeItems);
        }
      }

      // Bug fix: if master products were involved, new child products were created in the DB.
      // Refresh the local products list so that when the user navigates back to the saved
      // voucher, the child product names/codes are available and don't show as empty.
      if (hasMasterProductItems) {
        try {
          const [freshProducts, freshConversions] = await Promise.all([
            invoke<Product[]>('get_products'),
            invoke<ProductUnitConversion[]>('get_all_product_unit_conversions'),
          ]);
          setProducts(freshProducts);
          setProductUnitConversions(freshConversions);
        } catch {
          // Non-critical — products will load on next navigation
        }
      }

      dispatch(setPurchaseHasUnsavedChanges(false));
      handleNewInvoice(true);
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error || 'Unknown error');
      toast.error(`Failed to save purchase invoice: ${message}`);
      console.error(error);
    } finally {
      dispatch(setLoading(false));
    }
  };

  const handleNewInvoice = (skipConfirm?: boolean) => {
    setAutoRoundOff(globalAutoRoundOff);
    setRoundOffAmount(undefined);
    setLoadedInvoiceAmount(0);
    setLoadedPartyId(undefined);
    nav.handleNew(skipConfirm);
  };

  const handleDelete = async () => {
    const confirmed = await nav.handleDelete();
    if (confirmed && purchaseState.currentVoucherId) {
      try {
        dispatch(setLoading(true));
        // Delete the invoice (backend will handle cleanup of related data)
        await invoke('delete_purchase_invoice', { id: purchaseState.currentVoucherId });
        toast.success('Voucher and all associated entries deleted');
        handleNewInvoice();
      } catch (e) {
        toast.error('Failed to delete voucher');
        console.error(e);
      } finally {
        dispatch(setLoading(false));
      }
    }
  };

  const handlePrint = () => {
    if (purchaseState.mode === 'new' || !purchaseState.currentVoucherId) {
      toast.error("Please save the invoice before printing");
      return;
    }
    printVoucher({ voucherId: purchaseState.currentVoucherId, voucherType: 'purchase_invoice', filename: purchaseState.currentVoucherNo });
  };

  const handlePrintBarcodes = () => {
    const items = purchaseState.items
      .filter(item => item.product_id)
      .map(item => {
        const product = products.find(p => String(p.id) === String(item.product_id));
        const supplier = parties.find(p => p.id === purchaseState.form.supplier_id);
        return {
          code: product?.code || '',
          name: product?.name || item.product_name || '',
          salesRate: item.sales_rate !== undefined ? item.sales_rate : (product?.sales_rate || item.rate || 0),
          quantity: item.initial_quantity - item.count * item.deduction_per_unit,
          supplierCode: product?.supplier_id || (supplier?.id ? String(supplier.id) : ''),
          supplierName: product?.supplier_name || supplier?.name || '',
        };
      });
    setBarcodeProducts(items);
    setShowBarcodeDialog(true);
  };

  // Global keyboard shortcuts hook
  useVoucherShortcuts({
    onSave: () => formRef.current?.requestSubmit(),
    onNewItem: handleAddItem,
    onClear: handleNewInvoice,
    onToggleShortcuts: () => setShowShortcuts(prev => !prev),
    onCloseShortcuts: () => setShowShortcuts(false),
    showShortcuts
  });

  // Global "Alt+C" Shortcut for creating supplier
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.altKey && (e.key === 'c' || e.key === 'C')) {
        e.preventDefault();
        setNewSupplierName('');
        setShowCreateSupplier(true);
      }
    };

    window.addEventListener('keydown', handleKeyDown, true);
    return () => window.removeEventListener('keydown', handleKeyDown, true);
  }, []);

  const handleCreateSupplierSave = async (newSupplier?: any) => {
    // Refresh parties list
    try {
      const accountsData = await invoke<any[]>('get_accounts_by_groups', { groups: ['Accounts Receivable', 'Accounts Payable', 'Cash', 'Bank Account'] });
      const combinedParties = accountsData.map(acc => ({
        id: acc.id,
        name: acc.account_name,
        type: acc.account_group === 'Accounts Payable' ? 'supplier' as const : 'customer' as const,
        group: acc.account_group as string,
        address_line_1: acc.address_line_1 as string | undefined,
        phone: acc.phone as string | undefined,
      }));
      setParties(combinedParties);

      // If a new supplier was returned (created), select it
      if (newSupplier) {
        console.log("New supplier created:", newSupplier);
        // Find the party in the new list by name to ensure we get the correct Account ID
        const createdParty = combinedParties.find(p => p.name === newSupplier.name);
        console.log("Found supplier in list:", createdParty);

        if (createdParty) {
          dispatch(setSupplier({
            id: createdParty.id,
            name: createdParty.name,
            type: 'supplier'
          }));
          // Balance is 0 for new
          setPartyBalance(0);
        } else {
          console.warn("Could not find created supplier in refreshed list. Names:", combinedParties.map(p => p.name));
        }
      }
    } catch (e) {
      console.error("Failed to refresh parties after create", e);
    }
    setShowCreateSupplier(false);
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
    return calculateVoucherDiscounts(purchaseState.items, {
      discountRate: purchaseState.form.discount_rate,
      discountAmount: purchaseState.form.discount_amount,
      taxInclusive: !!voucherSettings?.taxInclusive,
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
    });
  }, [purchaseState.items, purchaseState.form.discount_rate, purchaseState.form.discount_amount, voucherSettings?.taxInclusive, gstDisabled, gstSlabMap, productGstMap]);

  const lineAmountsMap = useMemo(() => {
    const map = new Map<string, { finalQty: number; amount: number; taxAmount: number; total: number }>();
    discountCalculation.lines.forEach((line, idx) => {
      const it = purchaseState.items[idx];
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
  }, [discountCalculation, purchaseState.items]);

  const getItemAmount = useCallback((item: typeof purchaseState.items[0]) => {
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

  // Determine if form should be disabled (viewing mode)
  const isReadOnly = purchaseState.mode === 'viewing';

  // Compute isCashBankParty dynamically so 'Manage Payments' in view mode also routes correctly.
  const currentSupplierParty = parties.find(p => p.id === purchaseState.form.supplier_id);
  const currentPartyIsCashBank = currentSupplierParty?.group === 'Cash' || currentSupplierParty?.group === 'Bank Account';
  const isCashOrBankParty = currentPartyIsCashBank || ['cash', 'bank'].includes(currentSupplierParty?.name.trim().toLowerCase() || '');
  const shouldShowPartyBalance = currentSupplierParty ? !isCashOrBankParty : false;
  const isShowingSavedInvoiceContext = !!savedInvoiceId;
  const effectiveIsCashBankParty = isShowingSavedInvoiceContext ? savedIsCashBankParty : currentPartyIsCashBank;

  const isSameSavedParty = purchaseState.mode !== 'new' && Boolean(purchaseState.currentVoucherId) && String(purchaseState.form.supplier_id) === String(loadedPartyId);
  const invoiceBaseTotal = isMultiCurrencyEnabled && purchaseState.currency_id ? purchaseState.totals.grandTotal * (purchaseState.exchange_rate || 1) : purchaseState.totals.grandTotal;

  // Purchase credits supplier account (increases credit owed / decreases balance)
  const currentEffectiveBalance = partyBalance !== null ? (isSameSavedParty ? partyBalance + loadedInvoiceAmount : partyBalance) : null;
  const newEffectiveBalance = currentEffectiveBalance !== null ? currentEffectiveBalance - invoiceBaseTotal : null;


  return (
    <div className="h-full flex flex-col bg-background">
      <VoucherPageHeader
        title="Purchase Invoice"
        description="Record and manage purchase invoices"
        mode={purchaseState.mode}
        voucherNo={purchaseState.currentVoucherNo}
        nextVoucherNo={nav.nextVoucherNo}
        voucherDate={purchaseState.form.voucher_date}
        createdBy={purchaseState.created_by_name}
        isUnsaved={purchaseState.hasUnsavedChanges}
        hasPrevious={purchaseState.mode === 'new' ? nav.hasLastVoucher : purchaseState.navigationData.hasPrevious}
        hasNext={purchaseState.navigationData.hasNext}
        onToggleShortcuts={() => setShowShortcuts(!showShortcuts)}
        onNavigatePrevious={nav.handleNavigatePrevious}
        onNavigateNext={nav.handleNavigateNext}
        onNavigateToLast={nav.handleNavigateToLast}
        onNew={handleNewInvoice}
        onEdit={nav.handleEdit}
        onCancel={nav.handleCancel}
        onSave={() => formRef.current?.requestSubmit()}

        onDelete={handleDelete}
        onPrint={handlePrint}
        onListView={() => setShowListView(true)}
        onManagePayments={purchaseState.mode !== 'new' ? () => setShowQuickPayment(true) : undefined}
        loading={purchaseState.loading}
        customActionsPrefix={
          voucherSettings?.enableBarcodePrinting && purchaseState.mode !== 'new' && purchaseState.currentVoucherId ? (
            <Button
              variant="outline"
              size="sm"
              onClick={handlePrintBarcodes}
              className="h-8 text-xs gap-1.5"
              title="Print Barcode Labels"
            >
              <IconBarcode size={14} />
              Barcodes
            </Button>
          ) : undefined
        }
      />

      <VoucherShortcutPanel
        show={showShortcuts}
      />

      <PaymentManagementDialog
        mode="payment"
        open={showQuickPayment}
        onOpenChange={(open) => {
          setShowQuickPayment(open);
          if (!open) {
            const idToPrint = savedInvoiceId || purchaseState.currentVoucherId;
            const noToPrint = savedInvoiceNo || purchaseState.currentVoucherNo;
            if (autoPrintPending.current && idToPrint) {
              autoPrintPending.current = false;
              setTimeout(() => {
                printVoucher({ voucherId: idToPrint, voucherType: 'purchase_invoice', filename: noToPrint }).then(() => {
                  if (barcodePending.current) { barcodePending.current = false; setShowBarcodeDialog(true); }
                });
              }, 100);
            } else if (barcodePending.current) {
              barcodePending.current = false;
              setTimeout(() => {
                setShowBarcodeDialog(true);
              }, 100);
            }
            setSavedInvoiceId(undefined);
            setSavedInvoiceNo(undefined);
            setSavedInvoiceDate(undefined);
            setSavedInvoiceAmount(0);
            setSavedPartyName('');
            setSavedIsCashBankParty(false);
          }
        }}
        invoiceId={savedInvoiceId || purchaseState.currentVoucherId || undefined}
        invoiceNo={savedInvoiceNo || purchaseState.currentVoucherNo}
        invoiceAmount={savedInvoiceId ? savedInvoiceAmount : (loadedInvoiceAmount || purchaseState.totals.grandTotal)}
        invoiceDate={savedInvoiceDate || purchaseState.form.voucher_date}
        partyName={savedPartyName || parties.find(p => p.id === purchaseState.form.supplier_id)?.name || ''}
        readOnly={purchaseState.mode === 'viewing'}
        isCashBankParty={effectiveIsCashBankParty}
        onSuccess={() => {
          toast.success('Payment saved!');
        }}
      />

      <VoucherListViewSheet
        open={showListView}
        onOpenChange={setShowListView}
        voucherType="purchase_invoice"
        onSelectVoucher={nav.handleListSelect}
      />



      <BarcodeLabelDialog
        open={showBarcodeDialog}
        onOpenChange={setShowBarcodeDialog}
        products={barcodeProducts}
      />

      <SupplierDialog
        open={showCreateSupplier}
        onOpenChange={setShowCreateSupplier}
        supplierToEdit={null}
        onSave={handleCreateSupplierSave}
        initialName={newSupplierName}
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
      <div className="flex-1 min-h-0 overflow-hidden flex flex-col">
        <form ref={formRef} onSubmit={handleSubmit} className="flex-1 min-h-0 p-5 max-w-7xl mx-auto flex flex-col gap-4">
          {/* Master Section */}
          <div className="bg-card border rounded-lg p-3 space-y-3 shrink-0">
            <div className="grid grid-cols-6 gap-3">
              {/* Supplier */}
              <div ref={supplierRef} className="col-span-2 flex items-end gap-2">
                <div className="flex-1">
                  <Label className="text-xs font-medium mb-1 block">Party *</Label>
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
                    value={purchaseState.form.supplier_id}
                    onChange={(value) => {
                      const party = parties.find((p) => p.id === value);
                      if (party) {
                        dispatch(setSupplier({ id: party.id, name: party.name, type: party.type }));
                        markUnsaved();
                        invoke<number>('get_account_balance', { accountId: party.id })
                          .then(bal => setPartyBalance(bal))
                          .catch(console.error);

                        invoke<{ id: string; code: string; name: string; symbol: string } | null>(
                          'get_party_currency_info',
                          { partyId: party.id }
                        )
                          .then((info) => {
                            if (info) {
                              dispatch(
                                setPurchaseForexInfo({
                                  currency_id: info.id,
                                  code: info.code,
                                  symbol: info.symbol,
                                })
                              );
                            } else {
                              dispatch(clearPurchaseForex());
                            }
                          })
                          .catch(() => dispatch(clearPurchaseForex()));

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
                      setNewSupplierName('');
                      setShowCreateSupplier(true);
                    }}
                    onCreate={(name) => {
                      setNewSupplierName(name);
                      setShowCreateSupplier(true);
                    }}
                  />
                </div>
                {purchaseState.currency_id && (
                  <Popover>
                    <PopoverTrigger asChild>
                      <Button
                        type="button"
                        variant="outline"
                        className="h-8 px-2.5 flex items-center gap-1 shrink-0 font-medium text-xs rounded-md transition-colors"
                      >
                        <span className="font-semibold">{purchaseState.foreign_currency_code}</span>
                        <span className="text-[10px] text-muted-foreground">@ {purchaseState.exchange_rate}</span>
                      </Button>
                    </PopoverTrigger>
                    <PopoverContent className="w-64 p-3" align="end">
                      <div className="space-y-2">
                        <h4 className="font-semibold text-xs text-foreground">Exchange Rate Settings</h4>
                        <p className="text-[10px] text-muted-foreground leading-normal">
                          Set conversion rate from {purchaseState.foreign_currency_code} to base currency ({currencyLabel || 'INR'}).
                        </p>
                        <div className="flex items-center gap-2 pt-1">
                          <span className="text-xs font-semibold text-foreground shrink-0">1 {purchaseState.foreign_currency_code} =</span>
                          <Input
                            type="number"
                            min="0.0001"
                            step="0.0001"
                            value={purchaseState.exchange_rate}
                            onChange={(e) => {
                              dispatch(setPurchaseExchangeRate(parseFloat(e.target.value) || 1.0));
                              markUnsaved();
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
              </div>

              {/* Invoice Date */}
              <div>
                <Label className="text-xs font-medium mb-1 block">Invoice Date *</Label>
                <Input
                  type="date"
                  value={purchaseState.form.voucher_date}
                  onChange={(e) => { dispatch(setVoucherDate(e.target.value)); markUnsaved(); }}
                  className="h-8 text-sm"
                  disabled={isReadOnly}
                />
              </div>

              {/* Reference */}
              <div className="col-span-2">
                <Label className="text-xs font-medium mb-1 block">Reference No</Label>
                <Input
                  value={purchaseState.form.reference}
                  onChange={(e) => { dispatch(setReference(e.target.value)); markUnsaved(); }}
                  placeholder="Supplier invoice no"
                  className="h-8 text-sm"
                  disabled={isReadOnly}
                />
              </div>
            </div>
          </div>

          {/* Items Section */}
          <VoucherItemsSection
            ref={voucherItemsRef}
            items={purchaseState.items}
            products={purchaseProductOptions}
            units={units}
            productUnitsByProduct={productUnitsByProduct}
            isReadOnly={isReadOnly}
            onAddItem={handleAddItem}
            onRemoveItem={handleRemoveItem}
            onUpdateItem={handleUpdateItem}
            getItemAmount={getItemAmount}
            addItemLabel="Add Item (Ctrl+N)"
            disableAdd={isReadOnly}
            settings={voucherSettings ? { ...voucherSettings, masterProductsEnabled } : undefined}
            onProductCreate={handleProductCreate}
            services={services}
            onServiceCreate={(_name, _idx) => { /* TODO: service quick-create */ }}
            onSectionExit={() => {
              // Focus discount amount input
              setTimeout(() => {
                document.getElementById('voucher-discount-amount')?.focus();
              }, 50);
            }}
            defaultUnitKind="purchase"
            gstSlabs={gstDisabled ? [] : gstSlabs}
            fullProducts={products as any}
            taxInclusive={voucherSettings?.taxInclusive}
            onSalesRateSpaceKey={(productId, productName, unitId) => {
              setPriceCatTargetProductId(productId);
              setPriceCatTargetProductName(productName);
              setPriceCatTargetUnitId(unitId);
              setShowPriceCatDialog(true);
            }}
            footerRightContent={
              currentEffectiveBalance !== null && shouldShowPartyBalance ? (
                <VoucherPartyBalance
                  balance={currentEffectiveBalance}
                  newBalance={newEffectiveBalance}
                  moneyFormatter={money}
                />
              ) : null
            }
            footerLeftContent={
              !isReadOnly && gstSlabs.length > 0 ? (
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
                  <PopoverContent side="top" align="start" className="w-56 p-3">
                    <p className="text-xs font-semibold mb-2 text-foreground">GST Options</p>
                    <div className="flex items-center justify-between gap-2">
                      <label className="text-xs text-muted-foreground cursor-pointer select-none" htmlFor="purchase-gst-disable-switch">
                        Disable GST for this voucher
                      </label>
                      <Switch
                        id="purchase-gst-disable-switch"
                        checked={gstDisabled}
                        onCheckedChange={setGstDisabled}
                      />
                    </div>
                    {gstDisabled && (
                      <p className="text-xs text-amber-600 dark:text-amber-400 mt-2">
                        GST columns hidden. Invoice will be saved without tax.
                      </p>
                    )}
                  </PopoverContent>
                </Popover>
              ) : null
            }
          />

          {/* Price Category Quick-Edit Dialog — triggered by Space on Sales Rate cell */}
          <PriceCategoryQuickEditDialog
            open={showPriceCatDialog}
            onOpenChange={setShowPriceCatDialog}
            productId={priceCatTargetProductId}
            productName={priceCatTargetProductName}
            currentUnitId={priceCatTargetUnitId}
          />

          {/* Totals and Notes */}
          <div className="grid grid-cols-3 gap-4 shrink-0">
            {/* Notes */}
            <div className="col-span-1 bg-card border rounded-lg p-2.5">
              <Label className="text-xs font-medium mb-1 block">Notes / Narration</Label>
              <Textarea
                value={purchaseState.form.narration}
                onChange={(e) => { dispatch(setNarration(e.target.value)); markUnsaved(); }}
                placeholder="Additional notes or remarks..."
                className="min-h-8 text-xs"
                disabled={isReadOnly}
              />
            </div>

            {/* Totals */}
            <div className="col-span-2 bg-card border rounded-lg p-3 shrink-0">
              <div className="flex justify-between items-end">
                <div className="flex gap-3 items-end">
                  <div>
                    <Label className="text-xs font-medium mb-1 block">Discount %</Label>
                    <Input
                      type="number"
                      value={purchaseState.form.discount_rate || ''}
                      onChange={(e) => {
                        const rate = parseFloat(e.target.value) || 0;
                        updateTotalsWithItems(purchaseState.items, rate, undefined);
                        markUnsaved();
                      }}
                      placeholder="0.00"
                      className="h-7 w-24 font-mono text-xs"
                      step="0.01"
                      disabled={isReadOnly}
                    />
                  </div>
                  <div>
                    <Label className="text-xs font-medium mb-1 block">Discount{currencyLabel ? ` (${currencyLabel})` : ''}</Label>
                    <Input
                      type="number"
                      value={purchaseState.form.discount_amount || ''}
                      onChange={(e) => {
                        const amount = parseFloat(e.target.value) || 0;
                        updateTotalsWithItems(purchaseState.items, undefined, amount);
                        markUnsaved();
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
                      <Label className="text-xs font-medium mb-1 block">Freight Charge{currencyLabel ? ` (${currencyLabel})` : ''}</Label>
                      <Input
                        type="number"
                        value={purchaseState.form.freight_charge || ''}
                        onChange={(e) => {
                          const fc = parseFloat(e.target.value) || 0;
                          markUnsaved();
                          updateTotalsWithItems(purchaseState.items, undefined, undefined, undefined, fc);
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
                        id="purchase-round-off-toggle"
                        checked={autoRoundOff}
                        onCheckedChange={(checked) => {
                          const val = !!checked;
                          setAutoRoundOff(val);
                          setRoundOffAmount(undefined);
                          markUnsaved();
                          updateTotalsWithItems(
                            purchaseState.items,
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
                      <label htmlFor="purchase-round-off-toggle" className="text-xs font-medium cursor-pointer select-none">
                        Round Off (.00)
                      </label>
                    </div>
                    {autoRoundOff && (
                      <Input
                        type="number"
                        value={roundOffAmount !== undefined ? roundOffAmount : (purchaseState.totals.roundOff ?? '')}
                        onChange={(e) => {
                          markUnsaved();
                          if (e.target.value === '') {
                            setRoundOffAmount(undefined);
                            updateTotalsWithItems(
                              purchaseState.items,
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
                              purchaseState.items,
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
                      {isMultiCurrencyEnabled && purchaseState.currency_id
                        ? forexMoney(purchaseState.totals.subtotal)
                        : money(purchaseState.totals.subtotal)}
                    </span>
                  </div>
                  {purchaseState.totals.discount > 0 && (
                    <div className="text-xs font-mono text-muted-foreground">
                      Discount:{' '}
                      {isMultiCurrencyEnabled && purchaseState.currency_id
                        ? forexMoney(purchaseState.totals.discount)
                        : money(purchaseState.totals.discount)}
                    </div>
                  )}
                  {purchaseState.form.freight_charge > 0 && (
                    <div className="text-xs font-mono text-muted-foreground">
                      Freight Charge:{' '}
                      {isMultiCurrencyEnabled && purchaseState.currency_id
                        ? forexMoney(purchaseState.form.freight_charge)
                        : money(purchaseState.form.freight_charge)}
                    </div>
                  )}
                  {purchaseState.totals.tax > 0 && (
                    <div className="text-xs font-mono text-muted-foreground">
                      Tax:{' '}
                      {isMultiCurrencyEnabled && purchaseState.currency_id
                        ? forexMoney(purchaseState.totals.tax)
                        : money(purchaseState.totals.tax)}
                    </div>
                  )}
                  {purchaseState.totals.roundOff !== undefined && Math.abs(purchaseState.totals.roundOff) > 0.0001 && (
                    <div className="flex justify-between items-center gap-2 text-xs font-mono text-muted-foreground">
                      <span>Round Off:</span>
                      <span>
                        {purchaseState.totals.roundOff > 0 ? '+' : ''}
                        {isMultiCurrencyEnabled && purchaseState.currency_id
                          ? forexMoney(purchaseState.totals.roundOff)
                          : money(purchaseState.totals.roundOff)}
                      </span>
                    </div>
                  )}
                  <div className="text-lg font-mono font-bold">
                    {isMultiCurrencyEnabled && purchaseState.currency_id ? (
                      <div className="flex flex-col items-end">
                        <span>{forexMoney(purchaseState.totals.grandTotal)}</span>
                        <span className="text-xs font-normal text-muted-foreground">
                          ≈ {money(purchaseState.totals.grandTotal * purchaseState.exchange_rate)}
                        </span>
                      </div>
                    ) : (
                      money(purchaseState.totals.grandTotal)
                    )}
                  </div>
                </div>
              </div>
            </div>
          </div>

          {/* Bottom Actions - Hidden in viewing mode as they are in header */}
          {!isReadOnly && (
            <div className="flex justify-end gap-2 pt-4 border-t shrink-0">
              <Button
                type="button"
                variant="outline"
                onClick={nav.handleCancel}
                className="h-9"
                title="Cancel"
              >
                <IconX size={16} />
                Cancel
              </Button>
              <Button
                type="submit"
                disabled={purchaseState.loading}
                className="h-9"
                title="Save (Ctrl+S)"
                id="voucher-save-btn"
              >
                <IconCheck size={16} />
                {purchaseState.loading ? 'Saving...' : (purchaseState.mode === 'editing' ? 'Update Invoice' : 'Save Invoice')}
              </Button>
            </div>
          )}
        </form>
      </div>
    </div>
  );
}
