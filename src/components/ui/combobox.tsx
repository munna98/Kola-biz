import * as React from "react"
import { ChevronsUpDown, Check, Plus } from "lucide-react"
import { cn } from "@/lib/utils"
import { Button } from "@/components/ui/button"
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command"
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover"

export interface ComboboxHeaderColumn {
  key: string
  label: string
  widthPx?: number
  width?: string
  align?: 'left' | 'right' | 'center'
}

export interface ComboboxOption {
  value: string | number
  label: string
  itemLabel?: string
  searchString?: string
  subLabel?: string
  columns?: Record<string, string | number | undefined | null>
  keywords?: string[]
}

interface ComboboxProps {
  options: ComboboxOption[]
  headerColumns?: ComboboxHeaderColumn[]
  value?: string | number
  onChange: (value: string | number) => void
  onCreate?: (value: string) => void
  placeholder?: string
  searchPlaceholder?: string
  className?: string
  popoverClassName?: string
  onKeyDown?: (e: React.KeyboardEvent) => void
  openOnFocus?: boolean
  onEmptyEnter?: () => void
  onActionClick?: () => void
  /** Called synchronously inside onCloseAutoFocus right after an item is selected.
   *  Use this to redirect focus before the browser moves it anywhere else. */
  onAfterSelect?: () => void
  filter?: (value: string, search: string, keywords?: string[]) => number
  /** Called whenever the search input value changes so the parent can record the last typed keyword. */
  onSearchChange?: (value: string) => void
  /** When set and the combobox has no selected value, pre-fill the search box with this string
   *  when the popover opens via ArrowDown key ("recall last search" behaviour). */
  initialSearchValue?: string
  /** Called when user presses PageDown key on an option or while popover/button is focused. */
  onPageDown?: (value: string | number) => void
}

const scoreTokensMatch = (
  targetLower: string,
  targetTokens: string[],
  searchTrim: string,
  searchTokens: string[],
  keywords?: string[]
): number => {
  // 1. Exact match on explicit keywords (e.g. barcode "130" or item code "130")
  if (keywords && keywords.length > 0) {
    for (const kw of keywords) {
      if (!kw) continue;
      const kwLower = String(kw).trim().toLowerCase();
      if (kwLower === searchTrim) {
        return 1000; // Top priority for exact barcode/code match!
      }
    }
  }

  // 2. Exact match on individual tokens in value (e.g. code/barcode embedded in searchString)
  for (const token of targetTokens) {
    if (token === searchTrim) {
      return 900;
    }
  }

  // 3. Prefix match on explicit keywords (e.g. barcode "1300" when typing "130")
  if (keywords && keywords.length > 0) {
    let bestKwScore = 0;
    for (const kw of keywords) {
      if (!kw) continue;
      const kwLower = String(kw).trim().toLowerCase();
      if (kwLower.startsWith(searchTrim)) {
        const lenDiff = kwLower.length - searchTrim.length;
        const score = Math.max(100, 500 - lenDiff * 10);
        if (score > bestKwScore) bestKwScore = score;
      }
    }
    if (bestKwScore > 0) return bestKwScore;
  }

  // 4. Prefix match on value tokens
  let bestTokenScore = 0;
  for (const token of targetTokens) {
    if (token.startsWith(searchTrim)) {
      const lenDiff = token.length - searchTrim.length;
      const score = Math.max(50, 400 - lenDiff * 10);
      if (score > bestTokenScore) bestTokenScore = score;
    }
  }
  if (bestTokenScore > 0) return bestTokenScore;

  // 5. Multi-word token matching (all search words match tokens in target)
  if (searchTokens.length > 1) {
    let allMatched = true;
    let totalTokenScore = 0;
    for (const st of searchTokens) {
      let bestWordScore = 0;
      for (const token of targetTokens) {
        if (token === st) {
          bestWordScore = Math.max(bestWordScore, 220);
        } else if (token.startsWith(st)) {
          bestWordScore = Math.max(bestWordScore, 160);
        } else if (token.includes(st)) {
          bestWordScore = Math.max(bestWordScore, 80);
        }
      }
      if (bestWordScore === 0) {
        allMatched = false;
        break;
      }
      totalTokenScore += bestWordScore;
    }
    if (allMatched) {
      const avgScore = Math.round(totalTokenScore / searchTokens.length);
      return targetLower.includes(searchTrim) ? avgScore + 40 : avgScore;
    }
  }

  // 6. Substring match on explicit keywords (e.g. searching part of a phone number)
  if (keywords && keywords.length > 0) {
    for (const kw of keywords) {
      if (!kw) continue;
      const kwLower = String(kw).trim().toLowerCase();
      if (kwLower.includes(searchTrim)) {
        return 70;
      }
    }
  }

  // 7. Numeric digits match for phone numbers (without gluing unrelated numbers across fields)
  if (!/[a-z]/i.test(searchTrim)) {
    const searchDigits = searchTrim.replace(/\D/g, '');
    if (searchDigits.length >= 3) {
      if (keywords && keywords.length > 0) {
        let bestDigitScore = 0;
        for (const kw of keywords) {
          if (!kw) continue;
          const kwStr = String(kw);
          if (/[a-z]/i.test(kwStr)) continue;
          const kwDigits = kwStr.replace(/\D/g, '');
          if (kwDigits && kwDigits.includes(searchDigits)) {
            const score = kwDigits.startsWith(searchDigits) ? 500 : 80;
            if (score > bestDigitScore) bestDigitScore = score;
          }
        }
        if (bestDigitScore > 0) return bestDigitScore;
      }
      const valueChunks = targetLower.split(/\s+/);
      let bestChunkScore = 0;
      for (const chunk of valueChunks) {
        if (/[a-z]/i.test(chunk)) continue;
        const chunkDigits = chunk.replace(/\D/g, '');
        if (chunkDigits.length >= 7 && chunkDigits.includes(searchDigits)) {
          const score = chunkDigits.startsWith(searchDigits) ? 350 : 60;
          if (score > bestChunkScore) bestChunkScore = score;
        }
      }
      if (bestChunkScore > 0) return bestChunkScore;
    }
  }

  // 8. Substring match on full value
  if (targetLower.includes(searchTrim)) {
    return 10;
  }

  return 0;
};

const defaultComboboxFilter = (value: string, search: string, keywords?: string[], label?: string) => {
  const searchTrim = search.trim().toLowerCase();
  if (!searchTrim) return 1;

  const searchTokens = searchTrim.split(/[\s\-:\/\\]+/).filter(Boolean);
  const valueLower = value.toLowerCase();
  const valueTokens = valueLower.split(/[\s\-:\/\\]+/).filter(Boolean);

  let score = scoreTokensMatch(valueLower, valueTokens, searchTrim, searchTokens, keywords);
  if (score === 0) return 0;

  // Prioritize matches in the primary label (e.g. party/ledger name) over secondary
  // metadata in searchString (e.g. address_line_1), while keeping exact keyword
  // matches (e.g. product barcode/code at 1000) at top priority.
  if (label) {
    const labelLower = label.trim().toLowerCase();
    if (labelLower === searchTrim) {
      score = Math.max(score, 980);
    } else if (labelLower.startsWith(searchTrim)) {
      const lenDiff = labelLower.length - searchTrim.length;
      score = Math.max(score, Math.max(700, 880 - lenDiff * 2));
    } else {
      const labelTokens = labelLower.split(/[\s\-:\/\\]+/).filter(Boolean);
      const labelScore = scoreTokensMatch(labelLower, labelTokens, searchTrim, searchTokens);
      if (labelScore > 0) {
        score = Math.max(score, labelScore + 150);
      }
    }
  }

  return score;
};

export const Combobox = React.forwardRef<HTMLButtonElement, ComboboxProps & { disabled?: boolean }>(({
  options,
  headerColumns,
  value,
  onChange,
  onCreate,
  placeholder = "Select option...",
  searchPlaceholder = "Search...",
  className,
  popoverClassName,
  disabled = false,
  onKeyDown,
  openOnFocus = true,
  onActionClick,
  onEmptyEnter,
  onAfterSelect,
  filter,
  onSearchChange,
  initialSearchValue,
  onPageDown,
}, ref) => {
  const [open, setOpen] = React.useState(false)
  const [hasOpenedOnFocus, setHasOpenedOnFocus] = React.useState(false)
  const [inputValue, setInputValue] = React.useState("")
  const [commandValue, setCommandValue] = React.useState<string | undefined>(undefined)
  const skipOpen = React.useRef(false)
  const itemSelected = React.useRef(false)
  const isPointerDown = React.useRef(false)
  // Armed when the popover opens on an empty combobox that has a recall value.
  // The first ArrowDown on the CommandInput will pre-fill that value instead of
  // navigating the list.  Any other key (or a second ArrowDown) disarms it.
  const awaitFirstArrowDown = React.useRef(false)

  // Filter and sort options explicitly in React rather than relying on cmdk's
  // internal DOM reordering, which can leave newly mounted items out of score order.
  const filterFn = filter || defaultComboboxFilter;
  const filteredOptions = React.useMemo(() => {
    if (!open) return [];
    if (!inputValue.trim()) return options;
    const scored: { option: ComboboxOption; score: number }[] = [];
    for (const opt of options) {
      const val = opt.searchString || String(opt.label);
      const score = filter
        ? filterFn(val, inputValue, opt.keywords)
        : defaultComboboxFilter(val, inputValue, opt.keywords, String(opt.label));
      if (score > 0) {
        scored.push({ option: opt, score });
      }
    }
    scored.sort((a, b) => {
      if (b.score !== a.score) return b.score - a.score;
      return String(a.option.label).localeCompare(String(b.option.label));
    });
    return scored.map((s) => s.option);
  }, [options, inputValue, filter, filterFn, open]);

  const handleFocus = React.useCallback(() => {
    if (skipOpen.current || isPointerDown.current) {
      return
    }
    if (openOnFocus && !open && !hasOpenedOnFocus) {
      setOpen(true);
      setHasOpenedOnFocus(true);
    }
  }, [openOnFocus, open, hasOpenedOnFocus]);

  // Reset flags when closed so it can open again on next focus cycle
  React.useEffect(() => {
    if (!open) {
      setHasOpenedOnFocus(false);
      setInputValue("");
      awaitFirstArrowDown.current = false;
      setCommandValue(undefined);
    } else {
      if (!value && initialSearchValue) {
        // Popover just opened on an empty combobox with a recall value — arm the flag.
        awaitFirstArrowDown.current = true;
      }
      const selected = options.find((opt) => opt.value === value);
      if (selected) {
        setCommandValue(selected.searchString || String(selected.label));
      }
    }
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const triggerPageDown = React.useCallback((e: React.KeyboardEvent) => {
    if (!onPageDown) return false;

    if (e.key !== 'PageDown' && e.code !== 'PageDown' && e.keyCode !== 34) {
      return false;
    }

    let activeValue: string | number | undefined = undefined;

    // 1. Check commandValue matching options
    if (commandValue) {
      const opt = options.find(o => (o.searchString || String(o.label)) === commandValue);
      if (opt) activeValue = opt.value;
    }

    // 2. Check DOM aria-selected / data-selected / cmdk-item
    if (activeValue === undefined) {
      const el = document.querySelector('[cmdk-item][aria-selected="true"], [data-cmdk-item][aria-selected="true"], [aria-selected="true"], [data-selected="true"], [data-cmdk-item][data-selected="true"]') as HTMLElement | null;
      const domVal = el?.getAttribute('data-option-value');
      if (domVal) activeValue = domVal;
    }

    // 3. Fallback to current prop value
    if (activeValue === undefined && value !== undefined && value !== null && value !== '') {
      activeValue = value;
    }

    // 4. Fallback to first option if popover is open
    if (activeValue === undefined && open && filteredOptions.length > 0) {
      activeValue = filteredOptions[0].value;
    }

    if (activeValue !== undefined && activeValue !== null && activeValue !== '') {
      e.preventDefault();
      e.stopPropagation();
      setOpen(false);
      onPageDown(activeValue);
      return true;
    }
    return false;
  }, [onPageDown, commandValue, options, filteredOptions, value, open]);

  // Intercept keydowns on CommandInput
  const handleCommandInputKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (triggerPageDown(e)) {
      return;
    }

    if (e.key === 'ArrowDown' && awaitFirstArrowDown.current && !inputValue) {
      e.preventDefault();
      e.stopPropagation();
      awaitFirstArrowDown.current = false;
      setInputValue(initialSearchValue!);
      onSearchChange?.(initialSearchValue!);
      return;
    }
    // Any other key disarms the flag
    awaitFirstArrowDown.current = false;
  };

  const selectedOption = React.useMemo(() => {
    return options.find((opt) => opt.value === value);
  }, [options, value]);
  const widthMatch = popoverClassName?.match(/w-\[(\d+)px\]/);
  const popoverWidthStyle = widthMatch ? { width: `${widthMatch[1]}px`, maxWidth: '95vw' } : undefined;

  const handleButtonKeyDown = (e: React.KeyboardEvent<HTMLButtonElement>) => {
    if (triggerPageDown(e)) {
      return;
    }
    onKeyDown?.(e);
  };

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button
          ref={ref}
          variant="outline"
          role="combobox"
          aria-expanded={open}
          className={cn("justify-between h-8 text-sm w-full min-w-0 overflow-hidden font-normal group", className)}
          disabled={disabled}
          onKeyDown={handleButtonKeyDown}
          onFocus={handleFocus}
          onPointerDown={() => { isPointerDown.current = true }}
          onPointerUp={() => { setTimeout(() => { isPointerDown.current = false }, 300) }}
        >
          <span className="truncate text-left flex-1 min-w-0">
            {selectedOption?.label || placeholder}
          </span>
          <div className="flex items-center gap-1 shrink-0">
            {onActionClick && (
              <div
                role="button"
                className="h-5 w-5 flex items-center justify-center rounded-sm hover:bg-muted text-muted-foreground hover:text-primary z-10"
                onClick={(e) => {
                  e.stopPropagation();
                  onActionClick();
                }}
                onPointerDown={(e) => e.stopPropagation()}
              >
                <Plus size={14} />
              </div>
            )}
            <ChevronsUpDown className="ml-1 h-4 w-4 shrink-0 opacity-50" />
          </div>
        </Button>
      </PopoverTrigger>
      <PopoverContent
        style={popoverWidthStyle}
        className={cn(
          "p-0 min-w-[var(--radix-popover-trigger-width)] w-[var(--radix-popover-trigger-width)]",
          popoverClassName
        )}
        align="start"
        onKeyDown={(e) => triggerPageDown(e)}
        onOpenAutoFocus={() => {
          // Allow auto-focusing the input
        }}
        onCloseAutoFocus={(e) => {
          if (itemSelected.current) {
            // If onAfterSelect is provided, let Radix restore focus to the trigger
            // naturally (trigger has skipOpen=true so it won't reopen). onAfterSelect
            // will then redirect focus via RAF after all Radix cleanup is done.
            // Without onAfterSelect, prevent return-to-trigger as normal.
            if (!onAfterSelect) {
              e.preventDefault();
            }
            itemSelected.current = false;
            onAfterSelect?.();
          }
        }}
      >
        {open && (
        <Command
          value={commandValue}
          onValueChange={(val) => setCommandValue(val)}
          shouldFilter={false}
          onKeyDown={(e) => triggerPageDown(e)}
        >
          <CommandInput
            placeholder={searchPlaceholder}
            autoFocus
            value={inputValue}
            onValueChange={(v) => {
              setInputValue(v);
              onSearchChange?.(v);
            }}
            onKeyDown={handleCommandInputKeyDown}
          />

          {headerColumns && headerColumns.length > 0 && (
            <div className="flex items-center px-3 py-1.5 bg-muted/60 text-[11px] font-semibold text-muted-foreground border-b select-none">
              <div className="w-4 shrink-0 mr-2" />
              <div className="flex items-center gap-2 flex-1 min-w-0 pr-1">
                {headerColumns.map((col) => (
                  <div
                    key={col.key}
                    style={col.widthPx ? { width: `${col.widthPx}px`, minWidth: `${col.widthPx}px` } : undefined}
                    className={cn(
                      "truncate font-semibold px-1 text-xs shrink-0",
                      !col.widthPx && (col.width || "w-20"),
                      col.align === "right" && "text-right",
                      col.align === "center" && "text-center",
                      col.align === "left" && "text-left"
                    )}
                  >
                    {col.label}
                  </div>
                ))}
              </div>
            </div>
          )}

          <CommandList className="max-h-[300px]">
            <CommandEmpty>
              {onCreate && inputValue ? (
                <div className="p-1">
                  <Button
                    variant="ghost"
                    size="sm"
                    className="w-full justify-start text-left font-normal"
                    onClick={() => {
                      itemSelected.current = true;
                      onCreate(inputValue);
                      setOpen(false);
                      skipOpen.current = true;
                      setTimeout(() => {
                        skipOpen.current = false;
                      }, 300);
                    }}
                  >
                    <Plus className="mr-2 h-4 w-4" />
                    Create "{inputValue}"
                  </Button>
                </div>
              ) : (
                "No results found."
              )}
            </CommandEmpty>
            <CommandGroup>
              {/* Hidden item for 'Enter to Skip' behavior */}
              {onEmptyEnter && !inputValue && (
                <CommandItem
                  value=":::SKIP:::"
                  className="h-0 p-0 min-h-0 overflow-hidden opacity-0 data-[selected='true']:bg-transparent"
                  onSelect={() => {
                    setOpen(false);
                    onEmptyEnter();
                  }}
                >
                  <span className="hidden">Skip</span>
                </CommandItem>
              )}

              {filteredOptions.map((option) => (
                <CommandItem
                  key={option.value}
                  data-option-value={String(option.value)}
                  // cmdk uses the 'value' prop for internal filtering. 
                  // It should ideally be the label string.
                  value={option.searchString || String(option.label)}
                  keywords={option.keywords}
                  onSelect={() => {
                    itemSelected.current = true;
                    onChange(option.value)
                    setOpen(false)
                    skipOpen.current = true;
                    setTimeout(() => {
                      skipOpen.current = false
                    }, 300)
                  }}
                  className="flex items-center py-2 px-3 text-xs"
                >
                  <Check
                    className={cn(
                      "mr-2 h-4 w-4 shrink-0",
                      value === option.value ? "opacity-100" : "opacity-0"
                    )}
                  />

                  {headerColumns && headerColumns.length > 0 && option.columns ? (
                    <div className="flex items-center gap-2 flex-1 min-w-0 pr-1">
                      {headerColumns.map((col) => {
                        const val = col.key === 'product_name'
                          ? (option.itemLabel || option.label)
                          : option.columns?.[col.key];
                        return (
                          <div
                            key={col.key}
                            style={col.widthPx ? { width: `${col.widthPx}px`, minWidth: `${col.widthPx}px` } : undefined}
                            className={cn(
                              "truncate text-xs px-1 shrink-0",
                              col.key === 'product_name' ? "font-medium text-foreground" : (col.key === 'code' ? "font-normal text-foreground font-medium" : "font-mono text-muted-foreground"),
                              !col.widthPx && (col.width || "w-20"),
                              col.align === "right" && "text-right",
                              col.align === "center" && "text-center",
                              col.align === "left" && "text-left"
                            )}
                          >
                            {val !== undefined && val !== null && val !== "" ? String(val) : "—"}
                          </div>
                        );
                      })}
                    </div>
                  ) : (
                    <>
                      <span className="flex-1 font-medium truncate">{option.label}</span>
                      {option.subLabel && (
                        <span className="ml-3 text-xs text-muted-foreground font-normal truncate max-w-[55%] shrink-0 text-right">
                          {option.subLabel}
                        </span>
                      )}
                    </>
                  )}
                </CommandItem>
              ))}
            </CommandGroup>
          </CommandList>
        </Command>
        )}
      </PopoverContent>
    </Popover>
  )
})
Combobox.displayName = "Combobox"