"use client";

import type { UseQueryResult } from "@tanstack/react-query";
import { cn } from "cn";
import { Check, CircleAlert, CircleX, Copy, MoreHorizontal, TriangleAlert } from "lucide-react";
import { useState, type ReactNode } from "react";
import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Skeleton } from "@/components/ui/skeleton";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import type { ApiError } from "@/lib/api";
import { ago, at } from "@/lib/format";

export function PageHeader({ title, intro, children }: { title: string; intro?: string; children?: ReactNode }) {
  return (
    <div className="mb-6 flex flex-wrap items-end justify-between gap-x-6 gap-y-4">
      <div className="min-w-0">
        <h1 className="text-xl font-medium">{title}</h1>
        {intro && <p className="mt-1 max-w-2xl text-pretty text-muted-foreground">{intro}</p>}
      </div>
      {children && <div className="flex flex-wrap items-center gap-3">{children}</div>}
    </div>
  );
}

export function Empty({ title, children, action }: { title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="grid justify-items-center gap-1.5 px-6 py-12 text-center">
      <p className="font-medium">{title}</p>
      {children && <p className="max-w-md text-pretty text-muted-foreground">{children}</p>}
      {action && <div className="mt-3">{action}</div>}
    </div>
  );
}

export function LoadError({ error, retry }: { error: ApiError; retry: () => void }) {
  return (
    <div role="alert" className="grid justify-items-center gap-3 px-6 py-12 text-center">
      <p className="flex items-center gap-2">
        <CircleAlert aria-hidden className="size-4 shrink-0 text-destructive" />
        {error.message}
      </p>
      <Button variant="outline" size="sm" onClick={retry}>
        Try again
      </Button>
    </div>
  );
}

export type Column<T> = {
  head: ReactNode;
  cell: (row: T) => ReactNode;
  end?: boolean;
  className?: string;
};

type TableProps<T> = {
  label: string;
  rows: T[];
  columns: Column<T>[];
  rowKey: (row: T) => string;
  onRow?: (row: T) => void;
  className?: string;
};

/** Plain table that scrolls sideways inside its own box when it runs out of room. */
export function Table<T>({ label, rows, columns, rowKey, onRow, className }: TableProps<T>) {
  return (
    <div className="relative overflow-x-auto" role="region" aria-label={label} tabIndex={0}>
      <table className={cn("w-full border-collapse", className)}>
        <thead>
          <tr className="border-b text-xs text-muted-foreground">
            {columns.map((c, i) => (
              <th key={i} scope="col" className={cn("h-9 px-3 font-normal whitespace-nowrap first:ps-4 last:pe-4", c.end ? "text-end" : "text-start", c.className)}>
                {c.head}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={rowKey(row)} onClick={onRow && (() => onRow(row))} className={cn("border-b border-border/60 last:border-0", onRow && "cursor-pointer hover:bg-accent/50")}>
              {columns.map((c, i) => (
                <td key={i} className={cn("h-11 px-3 py-1.5 first:ps-4 last:pe-4", c.end && "text-end whitespace-nowrap", c.className)}>
                  {c.cell(row)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

type QueryTableProps<T> = Omit<TableProps<T>, "rows"> & {
  query: Pick<UseQueryResult<unknown, ApiError>, "isPending" | "error" | "refetch">;
  rows: T[] | undefined;
  empty: ReactNode;
};

/** {@link Table} inside a panel, with the loading, error and empty states of its query. */
export function QueryTable<T>({ query, rows, empty, ...table }: QueryTableProps<T>) {
  return (
    <Panel>
      {rows?.length ? (
        <Table rows={rows} {...table} />
      ) : query.error ? (
        <LoadError error={query.error} retry={query.refetch} />
      ) : query.isPending ? (
        <Loading />
      ) : (
        empty
      )}
    </Panel>
  );
}

export function Loading({ rows = 5 }: { rows?: number }) {
  return (
    <div role="status" aria-label="Loading" className="grid gap-3 p-4">
      {Array.from({ length: rows }, (_, i) => (
        <Skeleton key={i} className="h-5" style={{ width: `${92 - ((i * 17) % 40)}%` }} />
      ))}
    </div>
  );
}

export function Panel({ title, action, className, children }: { title?: string; action?: ReactNode; className?: string; children: ReactNode }) {
  return (
    <section className={cn("min-w-0 overflow-hidden rounded-lg border bg-card", className)}>
      {title && (
        <div className="flex min-h-12 items-center justify-between gap-3 px-4 pt-1.5">
          <h2 className="font-medium">{title}</h2>
          {action}
        </div>
      )}
      {children}
    </section>
  );
}

export function Tag({ children, className }: { children: ReactNode; className?: string }) {
  return <span className={cn("inline-flex items-center rounded-sm border px-1.5 text-xs leading-5 whitespace-nowrap text-muted-foreground", className)}>{children}</span>;
}

/** State with an icon and a word, so color is never the only cue. Normal states stay neutral. */
export function State({ tone = "ok", children }: { tone?: "ok" | "off" | "warn" | "bad"; children: ReactNode }) {
  return (
    <span className={cn("inline-flex items-center gap-1.5 whitespace-nowrap", tone === "off" && "text-muted-foreground", tone === "warn" && "text-warning", tone === "bad" && "text-destructive")}>
      {tone === "bad" ? (
        <CircleX aria-hidden className="size-3.5 shrink-0" />
      ) : tone === "warn" ? (
        <TriangleAlert aria-hidden className="size-3.5 shrink-0" />
      ) : (
        <span aria-hidden className="grid size-3.5 shrink-0 place-items-center">
          <span className={cn("size-1.5 rounded-full", tone === "ok" ? "bg-current" : "border border-current")} />
        </span>
      )}
      {children}
    </span>
  );
}

export function StatusCode({ code }: { code: number }) {
  return <State tone={code >= 500 || code === 0 ? "bad" : code >= 400 ? "warn" : "ok"}>{code || "No reply"}</State>;
}

export function Time({ iso, empty = "Never" }: { iso: string | null; empty?: string }) {
  if (!iso) return <span className="text-muted-foreground">{empty}</span>;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <time dateTime={iso} suppressHydrationWarning className="whitespace-nowrap">
          {ago(iso)}
        </time>
      </TooltipTrigger>
      <TooltipContent>{at(iso)}</TooltipContent>
    </Tooltip>
  );
}

export function CopyButton({ text, label = "Copy" }: { text: string; label?: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <Button
      type="button"
      variant="outline"
      size="sm"
      onClick={async () => {
        await copyText(text);
        setCopied(true);
        setTimeout(() => setCopied(false), 1500);
      }}
    >
      {copied ? <Check /> : <Copy />}
      <span aria-live="polite">{copied ? "Copied" : label}</span>
    </Button>
  );
}

/** Clipboard write that also works over plain HTTP, where `navigator.clipboard` is missing. */
async function copyText(text: string) {
  if (navigator.clipboard) return navigator.clipboard.writeText(text);
  const area = document.createElement("textarea");
  area.value = text;
  (document.querySelector('[role="dialog"]') ?? document.body).append(area);
  area.select();
  document.execCommand("copy");
  area.remove();
}

/**
 * Preformatted text that scrolls inside its own box. Inline-size containment keeps a long
 * line, such as a streamed body, from widening the panel or drawer around it.
 */
export function Code({ text, className }: { text: string; className?: string }) {
  return (
    <pre tabIndex={0} className={cn("max-h-96 w-full overflow-auto rounded-md border bg-background p-3 font-mono text-xs leading-5 outline-none contain-inline-size focus-visible:ring-[3px] focus-visible:ring-ring/50", className)}>
      {text}
    </pre>
  );
}

export function RowMenu({ label, children }: { label: string; children: ReactNode }) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="ghost" size="icon-sm" aria-label={label} onClick={(e) => e.stopPropagation()}>
          <MoreHorizontal />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" onClick={(e) => e.stopPropagation()}>
        {children}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
