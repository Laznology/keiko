"use client";

import { Search } from "lucide-react";
import { useDeferredValue, useId, useMemo, useState } from "react";
import { type Column, Empty, Panel, QueryTable, Tag } from "@/components/data";
import { SelectInput } from "@/components/form";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useGet } from "@/lib/api";
import { type Mix, presets, type Split, split } from "@/lib/budget";
import { full, num } from "@/lib/format";
import type { Model } from "@/lib/types";

const PAGE = 100;

type Row = { model: Model; split: Split };

/** Accounts that sign in with a subscription rather than a paid key. */
const signIn = (m: Model) => m.auth_type === "oauth" || m.auth_type === "cookie";

const perMillion = (n: number) => `$${n.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: n < 0.1 ? 4 : 2 })}`;

const percent = (share: number) => `${Math.round(share * 1000) / 10}%`;

/** Whole tokens, short on screen and exact for screen readers and on hover. */
function Tokens({ n }: { n: number }) {
  return (
    <span className="tabular-nums" title={`${full(n)} tokens`}>
      {num(n)}
      <span className="sr-only"> tokens</span>
    </span>
  );
}

/** A share as a whole-number percent field, kept between 0 and 100. */
function ShareField({ id, label, hint, value, onChange }: { id: string; label: string; hint: string; value: number; onChange: (v: number) => void }) {
  return (
    <div className="grid gap-2">
      <Label htmlFor={id}>{label}</Label>
      <div className="relative">
        <Input
          id={id}
          type="number"
          inputMode="decimal"
          min={0}
          max={100}
          step={1}
          value={Math.round(value * 1000) / 10}
          aria-describedby={`${id}-hint`}
          onChange={(e) => onChange(Math.min(Math.max(Number(e.target.value) || 0, 0), 100) / 100)}
          className="pe-8 tabular-nums"
        />
        <span aria-hidden className="pointer-events-none absolute end-3 top-2 text-muted-foreground">
          %
        </span>
      </div>
      <p id={`${id}-hint`} className="text-xs text-muted-foreground">
        {hint}
      </p>
    </div>
  );
}

/** One bar for the mix in use: new input, cached input and output, out of every hundred tokens. */
function MixBar({ mix }: { mix: Mix }) {
  const parts = [
    {
      label: "New input",
      share: mix.input * (1 - mix.cached),
      className: "bg-signal-1",
    },
    {
      label: "Cached input",
      share: mix.input * mix.cached,
      className: "bg-signal-2",
    },
    { label: "Output", share: 1 - mix.input, className: "bg-signal-3" },
  ];
  return (
    <div className="grid gap-2">
      <div aria-hidden className="flex h-2 overflow-hidden rounded-full bg-muted">
        {parts.map((p) => (
          <span key={p.label} className={p.className} style={{ width: `${p.share * 100}%` }} />
        ))}
      </div>
      <ul aria-label="Mix in use" className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground">
        {parts.map((p) => (
          <li key={p.label} className="flex items-center gap-1.5">
            <span aria-hidden className={`size-2 rounded-full ${p.className}`} />
            {p.label} <span className="font-medium text-foreground tabular-nums">{percent(p.share)}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** How many input, cached and output tokens a dollar budget buys on each priced model, at one mix. */
export function Budget() {
  const ids = useId();
  const [budget, setBudget] = useState("10");
  const [mix, setMix] = useState<Mix>(presets[0]!.mix);
  const [filter, setFilter] = useState({
    text: "",
    provider: "",
    connected: true,
  });
  const [shown, setShown] = useState(PAGE);
  const text = useDeferredValue(filter.text.trim().toLowerCase());
  const models = useGet<{ total: number; models: Model[] }>("/catalog/models?kind=llm&limit=2000");
  const amount = budget.trim() === "" ? Number.NaN : Number(budget);
  const preset = presets.find((p) => p.mix.input === mix.input && p.mix.cached === mix.cached);

  const { rows, free, unpriced, providers } = useMemo(() => {
    const all = (models.data?.models ?? []).filter((m) => !filter.connected || (m.connected && m.provider_enabled && !m.disabled));
    const providers = [...new Map(all.map((m) => [m.provider, m.provider_name])).entries()].sort((a, b) => a[1].localeCompare(b[1]));
    const picked = all.filter((m) => (!filter.provider || m.provider === filter.provider) && (!text || m.id.toLowerCase().includes(text) || m.name.toLowerCase().includes(text)));
    const rows: Row[] = [];
    const free: Model[] = [];
    let unpriced = 0;
    for (const m of picked) {
      if (!m.pricing) {
        unpriced += 1;
        continue;
      }
      const s = split(amount, m.pricing, mix);
      if (!s) continue;
      if (s.total === Infinity) free.push(m);
      else rows.push({ model: m, split: s });
    }
    rows.sort((a, b) => b.split.total - a.split.total || a.model.name.localeCompare(b.model.name));
    return { rows, free, unpriced, providers };
  }, [models.data, filter.connected, filter.provider, text, amount, mix]);

  const change = (patch: Partial<typeof filter>) => {
    setFilter({ ...filter, ...patch });
    setShown(PAGE);
  };

  const columns: Column<Row>[] = [
    {
      head: "Model",
      className: "min-w-56",
      cell: ({ model: m }) => (
        <>
          <span className="font-medium">{m.name}</span>
          <span className="block font-mono text-xs break-all text-muted-foreground">{m.id}</span>
        </>
      ),
    },
    {
      head: "Provider",
      className: "min-w-32",
      cell: ({ model: m }) => (
        <>
          {m.provider_name}
          {signIn(m) && (
            <Tooltip>
              <TooltipTrigger asChild>
                <span tabIndex={0} className="mt-1 block w-fit rounded-sm outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50">
                  <Tag>API price</Tag>
                </span>
              </TooltipTrigger>
              <TooltipContent className="max-w-64">This provider signs in with a subscription. The figures are what the same tokens would cost at API prices.</TooltipContent>
            </Tooltip>
          )}
        </>
      ),
    },
    {
      head: "Total",
      end: true,
      cell: ({ split: s }) => (
        <span className="font-medium">
          <Tokens n={s.total} />
        </span>
      ),
    },
    {
      head: "New input",
      end: true,
      cell: ({ split: s }) => <Tokens n={s.input} />,
    },
    {
      head: "Cached input",
      end: true,
      cell: ({ split: s }) => <Tokens n={s.cached} />,
    },
    {
      head: "Output",
      end: true,
      cell: ({ split: s }) => <Tokens n={s.output} />,
    },
    {
      head: "Per 1M at this mix",
      end: true,
      cell: ({ split: s }) => <span className="font-mono text-xs">{perMillion(s.perMillion)}</span>,
    },
  ];

  return (
    <div className="grid gap-5">
      <Panel className="grid gap-5 p-4">
        <div className="grid gap-4 sm:grid-cols-[12rem_minmax(0,1fr)]">
          <div className="grid content-start gap-2">
            <Label htmlFor={`${ids}-budget`}>Budget</Label>
            <div className="relative">
              <span aria-hidden className="pointer-events-none absolute start-3 top-2 text-muted-foreground">
                $
              </span>
              <Input id={`${ids}-budget`} type="number" inputMode="decimal" min={0} step="any" value={budget} onChange={(e) => setBudget(e.target.value)} className="ps-6 tabular-nums" />
            </div>
            <p className="text-xs text-muted-foreground">US dollars, spent across input, cache and output together.</p>
          </div>
          <fieldset className="grid content-start gap-2">
            <legend className="mb-2 text-sm font-medium">Mix</legend>
            <div className="grid grid-cols-2 gap-2 sm:flex sm:flex-wrap">
              {presets.map((p) => (
                <Button key={p.id} type="button" size="sm" variant={preset?.id === p.id ? "secondary" : "outline"} aria-pressed={preset?.id === p.id} onClick={() => setMix(p.mix)} className="h-auto flex-col items-start gap-0 py-1.5 text-start whitespace-normal">
                  {p.label}
                  <span className="text-xs font-normal text-muted-foreground">{p.hint}</span>
                </Button>
              ))}
            </div>
          </fieldset>
        </div>
        <div className="grid gap-4 border-t pt-4 sm:grid-cols-2 lg:grid-cols-[14rem_14rem_minmax(0,1fr)] lg:items-start">
          <ShareField id={`${ids}-input`} label="Input share" hint="Of all tokens, the part that is input." value={mix.input} onChange={(input) => setMix({ ...mix, input })} />
          <ShareField id={`${ids}-cached`} label="Cached share of input" hint="Of the input, the part read from the cache." value={mix.cached} onChange={(cached) => setMix({ ...mix, cached })} />
          <div className="grid gap-2 sm:col-span-2 lg:col-span-1 lg:pt-7">
            <MixBar mix={mix} />
            {!preset && <p className="text-xs text-muted-foreground">Your own mix. Pick a preset above to start from one.</p>}
          </div>
        </div>
      </Panel>
      <div className="flex flex-wrap items-center gap-3">
        <div className="relative w-full sm:w-72">
          <Search aria-hidden className="absolute start-2.5 top-2.5 size-4 text-muted-foreground" />
          <Input aria-label="Search models" placeholder="Search" value={filter.text} onChange={(e) => change({ text: e.target.value })} className="ps-8.5" />
        </div>
        <SelectInput aria-label="Provider" value={filter.provider} onChange={(e) => change({ provider: e.target.value })} className="w-44">
          <option value="">Any provider</option>
          {providers.map(([id, name]) => (
            <option key={id} value={id}>
              {name}
            </option>
          ))}
        </SelectInput>
        <label className="flex items-center gap-2">
          <Switch checked={filter.connected} onCheckedChange={(connected) => change({ connected, provider: "" })} />
          Connected providers only
        </label>
      </div>
      <div aria-live="polite" className="grid gap-3">
        <QueryTable
          label="Tokens per model"
          query={models}
          rows={rows.slice(0, shown)}
          columns={columns}
          rowKey={(r) => `${r.model.provider}/${r.model.model}`}
          empty={
            <Empty title={Number.isFinite(amount) && amount > 0 ? "No priced models found" : "Enter a budget"}>
              {Number.isFinite(amount) && amount > 0
                ? filter.connected
                  ? "Only models you can use now are shown. Turn that filter off to see the full catalog."
                  : "Try a different search."
                : "Type an amount in US dollars to see what it buys on each model."}
            </Empty>
          }
        />
        {rows.length > shown && (
          <div className="flex items-center justify-end gap-3">
            <p className="text-muted-foreground">
              Showing {full(shown)} of {full(rows.length)}
            </p>
            <Button variant="outline" size="sm" onClick={() => setShown(shown + PAGE)}>
              Show more
            </Button>
          </div>
        )}
        {(free.length > 0 || unpriced > 0) && (
          <ul className="grid gap-1 text-xs text-muted-foreground">
            {free.length > 0 && (
              <li>
                <details>
                  <summary className="cursor-pointer">
                    {full(free.length)} {free.length === 1 ? "model costs" : "models cost"} nothing at this mix in Keiko&apos;s price table, so the budget doesn&apos;t limit {free.length === 1 ? "it" : "them"}.
                  </summary>
                  <p className="mt-1 font-mono break-words">{free.map((m) => m.id).join(", ")}</p>
                </details>
              </li>
            )}
            {unpriced > 0 && (
              <li>
                {full(unpriced)} {unpriced === 1 ? "model has" : "models have"} no price in Keiko and {unpriced === 1 ? "isn't" : "aren't"} listed. You can set one under Models.
              </li>
            )}
          </ul>
        )}
      </div>
      <p className="text-xs text-pretty text-muted-foreground">
        Prices come from Keiko&apos;s price table, including any you set under Models, and each model&apos;s three amounts are bought together with the one budget. Cached input is counted as a cache read; a model with no cached price is billed at its
        input price, as the gateway does. Writing to the cache costs extra on some providers and isn&apos;t counted here. Reasoning tokens count as output. Keiko prices every token at one rate, but some providers charge more once a prompt passes 200K
        or 272K tokens, so long prompts can cost more than shown.
      </p>
    </div>
  );
}
