"use client";

import { Check, ChevronsUpDown, Search } from "lucide-react";
import { useState } from "react";
import { cn } from "cn";
import { Button } from "@/components/ui/button";
import { Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList } from "@/components/ui/command";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";

/** Searchable model picker. Combos, models and any free-typed id are accepted. */
export function ModelPicker({
  value,
  onChange,
  options,
  placeholder,
  label = "Model",
}: {
  value: string;
  onChange: (value: string) => void;
  options: string[];
  placeholder: string;
  label?: string;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const trimmed = query.trim();
  const exact = options.some((o) => o.toLowerCase() === trimmed.toLowerCase());
  const pick = (next: string) => {
    onChange(next);
    setOpen(false);
    setQuery("");
  };
  return (
    <Popover open={open} onOpenChange={(o) => (setOpen(o), o || setQuery(""))}>
      <PopoverTrigger asChild>
        <Button
          type="button"
          variant="outline"
          role="combobox"
          aria-expanded={open}
          aria-label={label}
          className="h-9 w-full justify-between gap-2 px-3 font-normal md:text-sm"
        >
          <span className={cn("min-w-0 truncate font-mono text-xs", !value && "font-sans text-base text-muted-foreground md:text-sm")}>{value || placeholder}</span>
          <ChevronsUpDown aria-hidden className="size-4 shrink-0 text-muted-foreground" />
        </Button>
      </PopoverTrigger>
      <PopoverContent className="w-(--radix-popover-trigger-width) min-w-72 p-0">
        <Command shouldFilter={false} className="bg-popover">
          <CommandInput value={query} onValueChange={setQuery} placeholder="Search models" className="h-9" />
          <CommandList className="max-h-80">
            {options.length === 0 && !trimmed && <CommandEmpty>No connected model of this kind yet. Type an id.</CommandEmpty>}
            {trimmed && !exact && (
              <CommandGroup>
                <CommandItem value={trimmed} onSelect={() => pick(trimmed)}>
                  <Search aria-hidden className="size-4 text-muted-foreground" />
                  <span className="truncate">Use “{trimmed}”</span>
                </CommandItem>
              </CommandGroup>
            )}
            <CommandGroup>
              {options
                .filter((o) => !trimmed || o.toLowerCase().includes(trimmed.toLowerCase()))
                .map((o) => (
                  <CommandItem key={o} value={o} onSelect={() => pick(o)}>
                    <Check aria-hidden className={cn("size-4", o === value ? "opacity-100" : "opacity-0")} />
                    <span className="truncate font-mono text-xs">{o}</span>
                  </CommandItem>
                ))}
            </CommandGroup>
            {trimmed && options.some((o) => o.toLowerCase().includes(trimmed.toLowerCase())) === false && !exact && <CommandEmpty>No matching model</CommandEmpty>}
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  );
}
