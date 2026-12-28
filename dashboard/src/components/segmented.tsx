"use client";

import { cn } from "cn";
import type { ReactNode } from "react";

/** One-of-few choice shown inline. Radio semantics, so arrow keys work. An option's content may be an icon with a hidden label. */
export function Segmented<T extends string>({ label, value, options, onChange }: { label: string; value: T; options: readonly (readonly [T, ReactNode])[]; onChange: (v: T) => void }) {
  return (
    <fieldset className="inline-flex h-9 rounded-md border border-input p-0.75">
      <legend className="sr-only">{label}</legend>
      {options.map(([v, text]) => (
        <label
          key={v}
          className={cn(
            "flex cursor-pointer items-center rounded-sm px-2.5 whitespace-nowrap has-focus-visible:ring-[3px] has-focus-visible:ring-ring/50",
            v === value ? "bg-accent font-medium" : "text-muted-foreground hover:text-foreground",
          )}
        >
          <input type="radio" name={label} className="sr-only" checked={v === value} onChange={() => onChange(v)} />
          {text}
        </label>
      ))}
    </fieldset>
  );
}
