import { useEffect, useState } from 'react';
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from '@/components/ui/dialog';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import { Badge } from '@/components/ui/badge';
import { IconPrinter, IconEye, IconStar } from '@tabler/icons-react';
import { PrintPreviewDialog } from './PrintPreviewDialog';

export interface PrintTemplateOption {
  id: string;
  name: string;
  description?: string | null;
  voucher_type: string;
  template_format: string;
  is_default?: number | null;
}

export interface PrintPickerRequest {
  voucherId: string;
  voucherType: string;
  filename?: string;
  templates: PrintTemplateOption[];
}

export type PrintPickerResult =
  | { action: 'print'; templateIds: string[] }
  | { action: 'cancel' };

type Listener = (
  req: PrintPickerRequest,
  resolve: (res: PrintPickerResult) => void
) => void;

let activeListener: Listener | null = null;

export function requestPrintDesignSelection(
  req: PrintPickerRequest
): Promise<PrintPickerResult> {
  if (!activeListener) {
    return Promise.resolve({
      action: 'print',
      templateIds: req.templates.map((t) => t.id),
    });
  }
  return new Promise((resolve) => {
    activeListener!(req, resolve);
  });
}

export function PrintDesignPickerHost() {
  const [request, setRequest] = useState<PrintPickerRequest | null>(null);
  const [resolver, setResolver] = useState<((res: PrintPickerResult) => void) | null>(null);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [pickerOpen, setPickerOpen] = useState(false);
  const [previewOpen, setPreviewOpen] = useState(false);

  useEffect(() => {
    const listener: Listener = (req, resolve) => {
      setRequest(req);
      setResolver(() => resolve);
      setSelectedIds(req.templates.map((t) => t.id));
      setPreviewOpen(false);
      setPickerOpen(true);
    };
    activeListener = listener;
    return () => {
      if (activeListener === listener) activeListener = null;
    };
  }, []);

  const toggleId = (id: string) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]
    );
  };

  const handleClose = () => {
    resolver?.({ action: 'cancel' });
    setPickerOpen(false);
    setPreviewOpen(false);
    setRequest(null);
    setResolver(null);
  };

  const handlePrint = () => {
    if (selectedIds.length === 0) return;
    resolver?.({ action: 'print', templateIds: selectedIds });
    setPickerOpen(false);
    setPreviewOpen(false);
    setRequest(null);
    setResolver(null);
  };

  const handlePreview = () => {
    if (selectedIds.length === 0) return;
    // Close picker before opening preview so two Radix Dialogs are never open simultaneously
    setPickerOpen(false);
    setPreviewOpen(true);
  };

  return (
    <>
      <Dialog open={pickerOpen && Boolean(request)} onOpenChange={(open) => !open && handleClose()}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>Select Designs to Print</DialogTitle>
            <DialogDescription>
              Multiple print designs are enabled for this voucher. Choose which ones to print.
            </DialogDescription>
          </DialogHeader>

          <div className="space-y-2 py-2">
            {request?.templates.map((tpl) => {
              const checked = selectedIds.includes(tpl.id);
              return (
                <label
                  key={tpl.id}
                  className={`flex items-start gap-3 p-3 rounded-lg border cursor-pointer transition-colors ${
                    checked ? 'border-primary bg-primary/5' : 'hover:bg-muted/40'
                  }`}
                >
                  <Checkbox
                    checked={checked}
                    onCheckedChange={() => toggleId(tpl.id)}
                    className="mt-0.5"
                  />
                  <div className="flex-1 min-w-0">
                    <div className="flex items-center gap-2">
                      <span className="font-medium text-sm">{tpl.name}</span>
                      {tpl.is_default === 1 && (
                        <Badge variant="default" className="gap-1 text-[10px] h-4 px-1.5">
                          <IconStar size={9} className="fill-current" />
                          Default
                        </Badge>
                      )}
                    </div>
                  </div>
                </label>
              );
            })}
          </div>

          <DialogFooter className="gap-2 sm:gap-2">
            <Button type="button" variant="outline" onClick={handleClose}>
              Cancel
            </Button>
            <Button
              type="button"
              variant="outline"
              disabled={selectedIds.length === 0}
              onClick={handlePreview}
            >
              <IconEye size={16} className="mr-1.5" />
              Preview
            </Button>
            <Button
              type="button"
              disabled={selectedIds.length === 0}
              onClick={handlePrint}
            >
              <IconPrinter size={16} className="mr-1.5" />
              Print ({selectedIds.length})
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {request && (
        <PrintPreviewDialog
          open={previewOpen}
          onOpenChange={(open) => {
            setPreviewOpen(open);
            if (!open) {
              handleClose();
            }
          }}
          voucherId={request.voucherId}
          voucherType={request.voucherType}
          templateIds={selectedIds}
          title={request.filename || 'Print Preview'}
        />
      )}
    </>
  );
}
