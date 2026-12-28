import { useState, useEffect } from 'react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from '@/components/ui/dialog';
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip';
import { Package } from 'lucide-react';

export interface PackingItemDetail {
  item_index: number;
  product_id?: string | null;
  package_no?: string;
  package_size?: string;
  units_per_carton?: string;
  total_weight?: string;
  net_weight?: string;
}

export interface PackingSourceItem {
  product_id?: string | number | null;
  description: string;
  initial_quantity: number;
  unit_name?: string;
  factor_to_base?: number | null;
}

interface PackingDetailsDialogProps {
  items: PackingSourceItem[];
  packingDetails: PackingItemDetail[] | undefined;
  onChange: (details: PackingItemDetail[] | undefined) => void;
  disabled?: boolean;
}

const EDITABLE_FIELDS = ['package_no', 'package_size', 'total_weight', 'net_weight'] as const;

export function PackingDetailsDialog({
  items,
  packingDetails,
  onChange,
  disabled,
}: PackingDetailsDialogProps) {
  const [open, setOpen] = useState(false);
  const [rows, setRows] = useState<PackingItemDetail[]>([]);

  const validItems = items.filter((it) => it.description?.trim() || it.product_id);

  useEffect(() => {
    if (!open) return;
    const initial: PackingItemDetail[] = validItems.map((item, idx) => {
      const existing =
        packingDetails?.find((d) => d.item_index === idx) ||
        (item.product_id
          ? packingDetails?.find((d) => d.product_id === String(item.product_id))
          : undefined);
      const factorVal =
        item.factor_to_base !== undefined && item.factor_to_base !== null
          ? String(item.factor_to_base)
          : existing?.units_per_carton || '';
      return {
        item_index: idx,
        product_id: item.product_id ? String(item.product_id) : null,
        package_no: existing?.package_no || '',
        package_size: existing?.package_size || '',
        units_per_carton: factorVal,
        total_weight: existing?.total_weight || '',
        net_weight: existing?.net_weight || '',
      };
    });
    setRows(initial);
  }, [open, items, packingDetails]);

  const updateRow = (idx: number, field: keyof PackingItemDetail, value: string) => {
    setRows((prev) =>
      prev.map((row, i) => (i === idx ? { ...row, [field]: value } : row))
    );
  };

  const handleSave = () => {
    const hasAny = rows.some(
      (r) =>
        r.package_no?.trim() ||
        r.package_size?.trim() ||
        r.units_per_carton?.trim() ||
        r.total_weight?.trim() ||
        r.net_weight?.trim()
    );
    onChange(hasAny ? rows : undefined);
    setOpen(false);
  };

  const handleKeyDown = (
    e: React.KeyboardEvent<HTMLInputElement>,
    rowIdx: number,
    fieldIdx: number
  ) => {
    if (e.key !== 'Enter') return;
    e.preventDefault();

    if (fieldIdx < EDITABLE_FIELDS.length - 1) {
      const nextId = `pkg-${rowIdx}-${EDITABLE_FIELDS[fieldIdx + 1]}`;
      document.getElementById(nextId)?.focus();
    } else if (rowIdx < rows.length - 1) {
      const nextId = `pkg-${rowIdx + 1}-${EDITABLE_FIELDS[0]}`;
      document.getElementById(nextId)?.focus();
    } else {
      handleSave();
    }
  };

  const hasFilledDetails = Boolean(
    packingDetails?.some(
      (r) =>
        r.package_no?.trim() ||
        r.package_size?.trim() ||
        r.total_weight?.trim() ||
        r.net_weight?.trim()
    )
  );

  return (
    <>
      <TooltipProvider>
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              type="button"
              variant={hasFilledDetails ? 'secondary' : 'outline'}
              size="sm"
              className="h-8 gap-1.5 text-xs shrink-0"
              disabled={disabled || validItems.length === 0}
              onClick={() => setOpen(true)}
            >
              <Package className="h-3.5 w-3.5" />
              Packing
              {hasFilledDetails && (
                <span className="h-1.5 w-1.5 rounded-full bg-primary" />
              )}
            </Button>
          </TooltipTrigger>
          <TooltipContent>
            <p>Packing Slip Details (Package No, Size, Units/Carton, Weights)</p>
          </TooltipContent>
        </Tooltip>
      </TooltipProvider>

      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="sm:max-w-6xl w-[95vw] max-h-[85vh] flex flex-col">
          <DialogHeader>
            <DialogTitle>Packing Slip Details</DialogTitle>
            <DialogDescription>
              Enter package numbers, dimensions, and weights for each line item. Units / Carton is taken from the product&apos;s unit conversion factor.
            </DialogDescription>
          </DialogHeader>

          <div className="overflow-auto flex-1 border rounded-md">
            <table className="w-full text-sm border-collapse">
              <thead className="bg-muted/60 sticky top-0 z-10">
                <tr className="border-b text-xs font-semibold text-muted-foreground">
                  <th className="p-2.5 text-left w-[26%]">Description</th>
                  <th className="p-2.5 text-right w-[10%]">Qty</th>
                  <th className="p-2.5 text-left w-[12%]">Package No.</th>
                  <th className="p-2.5 text-left w-[16%]">Size (Package)</th>
                  <th className="p-2.5 text-right w-[10%]">Units / Carton</th>
                  <th className="p-2.5 text-left w-[13%]">Total Weight</th>
                  <th className="p-2.5 text-left w-[13%]">Net Weight</th>
                </tr>
              </thead>
              <tbody>
                {rows.map((row, idx) => {
                  const src = validItems[idx];
                  return (
                    <tr key={idx} className="border-b last:border-b-0">
                      <td className="p-2.5 font-medium align-middle">
                        {src?.description || `Item ${idx + 1}`}
                      </td>
                      <td className="p-2.5 text-right text-muted-foreground align-middle whitespace-nowrap">
                        {src?.initial_quantity ?? 0}
                        {src?.unit_name ? ` ${src.unit_name}` : ''}
                      </td>
                      <td className="p-2">
                        <Input
                          id={`pkg-${idx}-package_no`}
                          className="h-8 text-xs"
                          placeholder="e.g. 1-10"
                          value={row.package_no || ''}
                          onChange={(e) => updateRow(idx, 'package_no', e.target.value)}
                          onKeyDown={(e) => handleKeyDown(e, idx, 0)}
                          autoFocus={idx === 0}
                        />
                      </td>
                      <td className="p-2">
                        <Input
                          id={`pkg-${idx}-package_size`}
                          className="h-8 text-xs"
                          placeholder="e.g. 40x30x25 cm"
                          value={row.package_size || ''}
                          onChange={(e) => updateRow(idx, 'package_size', e.target.value)}
                          onKeyDown={(e) => handleKeyDown(e, idx, 1)}
                        />
                      </td>
                      <td className="p-2.5 text-right text-muted-foreground align-middle font-medium">
                        {row.units_per_carton || '—'}
                      </td>
                      <td className="p-2">
                        <Input
                          id={`pkg-${idx}-total_weight`}
                          className="h-8 text-xs"
                          placeholder="e.g. 120.00 kg"
                          value={row.total_weight || ''}
                          onChange={(e) => updateRow(idx, 'total_weight', e.target.value)}
                          onKeyDown={(e) => handleKeyDown(e, idx, 2)}
                        />
                      </td>
                      <td className="p-2">
                        <Input
                          id={`pkg-${idx}-net_weight`}
                          className="h-8 text-xs"
                          placeholder="e.g. 110.00 kg"
                          value={row.net_weight || ''}
                          onChange={(e) => updateRow(idx, 'net_weight', e.target.value)}
                          onKeyDown={(e) => handleKeyDown(e, idx, 3)}
                        />
                      </td>
                    </tr>
                  );
                })}
                {rows.length === 0 && (
                  <tr>
                    <td colSpan={7} className="p-6 text-center text-muted-foreground">
                      Add items to the invoice first.
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>

          <DialogFooter className="mt-2">
            <Button type="button" variant="outline" onClick={() => setOpen(false)}>
              Cancel
            </Button>
            <Button type="button" onClick={handleSave}>
              Save Packing Details
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
