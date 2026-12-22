import { ReactNode } from 'react';
import { Button } from '@/components/ui/button';
import { IconPlus } from '@tabler/icons-react';
import { cn } from '@/lib/utils';

interface VoucherItemsTableProps {
    header: ReactNode;
    children: ReactNode;
    onAddItem: () => void;
    addItemLabel?: string;
    disableAdd?: boolean;
    className?: string;
    height?: string | number;
    footerRightContent?: ReactNode;
    footerLeftContent?: ReactNode;
}

export function VoucherItemsTable({
    header,
    children,
    onAddItem,
    addItemLabel = 'Add Item (Ctrl+N)',
    disableAdd = false,
    className,
    height,
    footerRightContent,
    footerLeftContent,
}: VoucherItemsTableProps) {
    return (
        <div
            className={cn(
                "bg-card border rounded-lg overflow-hidden flex flex-col",
                height ? "shrink-0" : "flex-1 min-h-[180px]",
                className
            )}
            style={height ? { height } : undefined}
        >
            {/* Scrollable Table Container (header + rows share the same width so scrollbar never offsets columns) */}
            <div className="overflow-y-auto flex-1 min-h-0">
                {/* Sticky Table Header */}
                <div className="bg-card border-b sticky top-0 z-10">
                    <div className="bg-muted/50">
                        {header}
                    </div>
                </div>

                {/* Items */}
                <div className="divide-y">
                    {children}
                </div>
            </div>

            {/* Add Item Button */}
            {!disableAdd && (
                <div className="bg-muted/30 border-t px-3 py-2 shrink-0 flex justify-between items-center">
                    <div className="flex items-center gap-2">
                        <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            onClick={() => onAddItem()}
                            className="text-xs h-7"
                        >
                            <IconPlus size={14} />
                            {addItemLabel}
                        </Button>
                        {footerLeftContent}
                    </div>
                    {footerRightContent}
                </div>
            )}
            {disableAdd && (footerRightContent || footerLeftContent) && (
                <div className="bg-muted/30 border-t px-3 py-2 shrink-0 flex justify-between items-center">
                    <div className="flex items-center gap-2">
                        {footerLeftContent}
                    </div>
                    {footerRightContent}
                </div>
            )}
        </div>
    );
}
