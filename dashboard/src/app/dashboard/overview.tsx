"use client";

import { CircleCheck } from "lucide-react";
import Link from "next/link";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useMemo, useState } from "react";
import { type Column, Empty, LoadError, Loading, PageHeader, Panel, State, StatusCode, Table, Time } from "@/components/data";
import { fillBuckets, Lanes, type Lane } from "@/components/lanes";
import { Segmented } from "@/components/segmented";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { SelectInput } from "@/components/form";
import { useGet } from "@/lib/api";
import { cost, ms, num, pct } from "@/lib/format";
import type { AccountCooldown, Budget, Group, LogRow, Summary, System, Timeseries } from "@/lib/types";

const ranges = [["24", "24 hours"], ["168", "7 days"], ["720", "30 days"], ["2160", "90 days"]] as const;
const splits = [["by_model", "Model"], ["by_provider", "Provider"], ["by_key", "Key"], ["by_team", "Team"], ["by_endpoint", "Endpoint"]] as const;

const blank: Group = { name: null, requests: 0, errors: 0, input_tokens: 0, output_tokens: 0, cache_read_tokens: 0, cache_write_tokens: 0, cost_micros: 0, avg_latency_ms: 0, p95_latency_ms: 0 };

export function Overview() {
  const router = useRouter();
  const path = usePathname();
  const asked = useSearchParams().get("range");
  const range = ranges.find(([v]) => v === asked)?.[0] ?? "24";
  const live = { refetchInterval: 30_000 };
  const summary = useGet<Summary>(`/analytics/summary?hours=${range}`, live);
  const series = useGet<Timeseries>(`/analytics/timeseries?hours=${range}`, live);
  const total = summary.data?.total[0] ?? blank;

  const lanes: Lane[] = [
    {
      label: "Requests",
      total: num(total.requests),
      note: total.errors ? `${pct(total.errors, total.requests)} failed` : "No failures",
      format: num,
      series: [
        { label: "ok", color: "var(--signal-1)", value: (b) => b.requests - b.errors },
        { label: "failed", color: "var(--destructive)", value: (b) => b.errors },
      ],
    },
    {
      label: "Tokens",
      total: num(total.input_tokens + total.output_tokens),
      note: `${pct(total.cache_read_tokens, total.input_tokens)} of input read from cache`,
      format: num,
      series: [
        { label: "in", color: "var(--signal-2)", value: (b) => b.input_tokens },
        { label: "out", color: "color-mix(in oklab, var(--signal-2) 45%, var(--card))", value: (b) => b.output_tokens },
      ],
    },
    {
      label: "Spend",
      total: cost(total.cost_micros),
      note: `${cost(total.requests ? total.cost_micros / total.requests : 0)} per request`,
      format: cost,
      series: [{ label: "spend", color: "var(--signal-3)", value: (b) => b.cost_micros }],
    },
    {
      label: "Average latency",
      total: ms(total.avg_latency_ms),
      note: `95% finish within ${ms(total.p95_latency_ms)}`,
      format: ms,
      series: [{ label: "average", color: "var(--muted-foreground)", value: (b) => b.avg_latency_ms }],
    },
  ];
  const buckets = useMemo(() => (series.data ? fillBuckets(series.data, Number(range)) : []), [series.data, range]);
  const error = summary.error ?? series.error;

  return (
    <>
      <PageHeader title="Overview">
        <Segmented label="Time range" value={range} options={ranges} onChange={(v) => router.replace(`${path}?range=${v}`, { scroll: false })} />
        <AllTime total={summary.data?.all_time} />
      </PageHeader>
      {error ? (
        <Panel>
          <LoadError error={error} retry={() => Promise.all([summary.refetch(), series.refetch()])} />
        </Panel>
      ) : !summary.data || !series.data ? (
        <Skeleton className="h-[26rem] rounded-lg" />
      ) : (
        <>
          {total.requests === 0 && <FirstSteps />}
          <Lanes unit={series.data.unit} buckets={buckets} lanes={lanes} />
          <Highlight summary={summary.data} />
        </>
      )}
      <div className="mt-6 grid items-start gap-6 xl:grid-cols-[minmax(0,2fr)_minmax(0,1fr)]">
        <Breakdown summary={summary.data} />
        <Attention />
      </div>
      <div className="mt-6">
        <Latest />
      </div>
    </>
  );
}

function AllTime({ total }: { total: Group | undefined }) {
  const items = [
    { label: "Input tokens", value: total ? num(total.input_tokens) : undefined },
    { label: "Output tokens", value: total ? num(total.output_tokens) : undefined },
    { label: "Spend", value: total ? cost(total.cost_micros) : undefined },
  ];
  return (
    <div className="flex min-h-9 flex-wrap items-center gap-x-5 gap-y-1 rounded-lg border bg-card px-3.5 py-1.5">
      <span className="text-xs text-muted-foreground">All time</span>
      <dl className="flex flex-wrap items-center gap-x-5 gap-y-1">
        {items.map((i) => (
          <div key={i.label} className="flex items-baseline gap-1.5 whitespace-nowrap">
            <dt className="text-xs text-muted-foreground">{i.label}</dt>
            <dd className="text-sm font-medium">{i.value ?? <Skeleton className="inline-block h-4 w-12 align-middle" />}</dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

const glob = (p: string, s: string) => new RegExp(`^${p.replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*/g, ".*").replace(/\?/g, ".")}$`).test(s);

function budgetsFor(budgets: Budget[], model: string) {
  const modelName = model.split("/").slice(1).join("/") || model;
  return budgets
    .filter((b) => b.limit_micros > 0)
    .map((b) => ({ b, pattern: b.scope_type === "model" ? b.scope_id : b.model_pattern }))
    .filter(({ pattern }) => !pattern || pattern === "*" || glob(pattern, model) || glob(pattern, modelName))
    .map((x) => x.b)
    .sort((a, b) => Number(b.scope_type === "model" || !!b.model_pattern) - Number(a.scope_type === "model" || !!a.model_pattern));
}

function Highlight({ summary }: { summary: Summary | undefined }) {
  const budgets = useGet<Budget[]>("/budgets");
  const top = summary?.top_models?.[0];
  const all = summary?.all_time;
  const totalTokens = all ? all.input_tokens + all.output_tokens : 0;
  const matching = top?.name ? budgetsFor(budgets.data ?? [], top.name) : [];
  const budget = matching[0];
  const budgetTone: "warn" | "bad" | undefined = budget && (budget.spent_micros >= budget.limit_micros ? "bad" : budget.spent_micros * 100 >= budget.limit_micros * budget.soft_limit_pct ? "warn" : undefined);
  const cells: { label: string; value: string; note?: string; tone?: "warn" | "bad" }[] = top
    ? [
        { label: "Tokens", value: num(top.input_tokens + top.output_tokens), note: totalTokens ? `${pct(top.input_tokens + top.output_tokens, totalTokens)} of all tokens` : undefined },
        { label: "Input tokens", value: num(top.input_tokens) },
        { label: "Output tokens", value: num(top.output_tokens) },
        { label: "Spend", value: cost(top.cost_micros), note: `${num(top.requests)} requests` },
        ...(budget
          ? [
              {
                label: "Budget",
                value: `${cost(budget.spent_micros)} of ${cost(budget.limit_micros)}`,
                note: `${budget.period} · ${pct(budget.spent_micros, budget.limit_micros)} used${matching.length > 1 ? ` · +${matching.length - 1} more` : ""}`,
                tone: budgetTone,
              },
            ]
          : []),
      ]
    : [];
  return (
    <Panel
      title="Most used model"
      className="mt-6"
      action={<span className="text-xs whitespace-nowrap text-muted-foreground">All time, by tokens</span>}
    >
      {!summary ? (
        <Loading rows={2} />
      ) : top ? (
        <div className="grid gap-4 px-4 pt-1 pb-4">
          <p className="font-mono text-sm break-all">{top.name ?? "Not set"}</p>
          <dl className="grid grid-cols-2 gap-x-6 gap-y-3 sm:grid-cols-4">
            {cells.map((c) => (
              <div key={c.label} className="min-w-0">
                <dt className="text-xs text-muted-foreground">{c.label}</dt>
                <dd className="text-xl font-medium">
                  {c.tone ? <State tone={c.tone}>{c.value}</State> : c.value}
                </dd>
                {c.note && <p className="text-xs break-words text-muted-foreground">{c.note}</p>}
              </div>
            ))}
          </dl>
        </div>
      ) : (
        <Empty title="No model used yet">Usage appears here after the first request.</Empty>
      )}
    </Panel>
  );
}

function FirstSteps() {
  const { can } = useSession();
  const system = useGet<System>("/system");
  const keys = useGet<unknown[]>("/keys");
  if (!system.data || !keys.data || (system.data.connections > 0 && keys.data.length > 0)) return null;
  const steps = [
    { done: system.data.connections > 0, text: "Connect a provider account", href: "/dashboard/providers", admin: true },
    { done: keys.data.length > 0, text: "Create a virtual key", href: "/dashboard/keys", admin: false },
    { done: false, text: "Point your client at the gateway", href: "/dashboard/integrations", admin: false },
  ];
  const next = steps.find((s) => !s.done && (!s.admin || can("admin")));
  return (
    <Panel title="Send your first request" className="mb-6">
      <ol className="grid gap-2 px-4 pt-1 pb-4">
        {steps.map((s, i) => (
          <li key={s.href} className="flex min-h-8 items-center gap-3">
            {s.done ? <CircleCheck aria-label="Done" className="size-5 text-muted-foreground" strokeWidth={1.5} /> : <span className="grid size-5 place-items-center rounded-full border text-xs">{i + 1}</span>}
            <span className={s.done ? "text-muted-foreground" : ""}>{s.text}</span>
            {s === next && (
              <Button asChild size="sm" className="ms-auto">
                <Link href={s.href}>Start</Link>
              </Button>
            )}
          </li>
        ))}
      </ol>
    </Panel>
  );
}

function Breakdown({ summary }: { summary: Summary | undefined }) {
  const [split, setSplit] = useState<(typeof splits)[number][0]>("by_model");
  const rows = summary?.[split] ?? [];
  const most = Math.max(...rows.map((r) => r.requests), 1);
  const columns: Column<Group>[] = [
    {
      head: splits.find(([v]) => v === split)![1],
      className: "min-w-52",
      cell: (r) => (
        <div>
          <span className="break-all">{r.name ?? "Not set"}</span>
          <span aria-hidden className="mt-1 block h-0.5 rounded-xs bg-signal-1" style={{ width: `${(r.requests / most) * 100}%` }} />
        </div>
      ),
    },
    { head: "Requests", end: true, cell: (r) => num(r.requests) },
    { head: "Failed", end: true, cell: (r) => (r.errors ? pct(r.errors, r.requests) : <span className="text-muted-foreground">0%</span>) },
    { head: "Tokens", end: true, cell: (r) => num(r.input_tokens + r.output_tokens) },
    { head: "p95", end: true, cell: (r) => ms(r.p95_latency_ms) },
    { head: "Spend", end: true, cell: (r) => cost(r.cost_micros) },
  ];
  return (
    <Panel
      title="Usage by"
      action={
        <SelectInput aria-label="Group usage by" value={split} onChange={(e) => setSplit(e.target.value as typeof split)} className="me-auto w-32">
          {splits.map(([v, t]) => (
            <option key={v} value={v}>
              {t}
            </option>
          ))}
        </SelectInput>
      }
    >
      {!summary ? <Loading /> : rows.length ? <Table label="Usage" rows={rows.slice(0, 10)} columns={columns} rowKey={(r) => r.name ?? ""} /> : <Empty title="No traffic in this period" />}
    </Panel>
  );
}

function Attention() {
  const cooldowns = useGet<AccountCooldown[]>("/analytics/cooldowns", { refetchInterval: 10_000 });
  const budgets = useGet<Budget[]>("/budgets");
  const error = cooldowns.error ?? budgets.error;
  const near = (budgets.data ?? []).filter((b) => b.limit_micros > 0 && b.spent_micros * 100 >= b.limit_micros * b.soft_limit_pct);
  const cooling = cooldowns.data ?? [];
  return (
    <Panel title="Needs attention">
      {error ? (
        <LoadError error={error} retry={() => Promise.all([cooldowns.refetch(), budgets.refetch()])} />
      ) : !cooldowns.data || !budgets.data ? (
        <Loading rows={3} />
      ) : near.length + cooling.length === 0 ? (
        <p className="px-4 pt-1 pb-4 text-muted-foreground">Every provider account is available and every budget is under its alert level.</p>
      ) : (
        <ul className="divide-y">
          {near.map((b) => (
            <li key={b.id} className="px-4 py-3">
              <Link href="/dashboard/budgets" className="font-medium hover:underline">
                {b.name || (b.scope_type === "model" ? `Model ${b.scope_id}` : `Unnamed ${b.scope_type} budget`)}
              </Link>
              <p className="mt-0.5">
                <State tone={b.spent_micros >= b.limit_micros ? "bad" : "warn"}>
                  {cost(b.spent_micros)} of {cost(b.limit_micros)} spent
                </State>
              </p>
            </li>
          ))}
          {cooling.map((c) => (
            <li key={c.connection_id + c.model} className="px-4 py-3">
              <Link href="/dashboard/quota" className="font-medium hover:underline">
                {c.name || c.provider}
              </Link>
              <p className="mt-0.5">
                <State tone="warn">
                  Paused after {c.status}, back in {ms(c.remaining_ms)}
                </State>
              </p>
              {c.model && <p className="text-xs break-all text-muted-foreground">{c.model} only</p>}
            </li>
          ))}
        </ul>
      )}
    </Panel>
  );
}

function Latest() {
  const router = useRouter();
  const logs = useGet<LogRow[]>("/logs?limit=8", { refetchInterval: 10_000 });
  const columns: Column<LogRow>[] = [
    { head: "Time", cell: (r) => <Time iso={r.created_at} /> },
    { head: "Status", cell: (r) => <StatusCode code={r.status_code} /> },
    {
      head: "Model",
      className: "min-w-48",
      cell: (r) => (
        <Link href={`/dashboard/requests?id=${r.id}`} onClick={(e) => e.stopPropagation()} className="break-all hover:underline">
          {r.requested_model ?? r.endpoint}
        </Link>
      ),
    },
    { head: "Key", className: "whitespace-nowrap", cell: (r) => r.key_name ?? <span className="text-muted-foreground">None</span> },
    { head: "Latency", end: true, cell: (r) => ms(r.latency_ms) },
    { head: "Cost", end: true, cell: (r) => cost(r.cost_micros) },
  ];
  return (
    <Panel
      title="Latest requests"
      action={
        <Button asChild variant="ghost" size="sm">
          <Link href="/dashboard/requests">See all</Link>
        </Button>
      }
    >
      {logs.error ? (
        <LoadError error={logs.error} retry={logs.refetch} />
      ) : !logs.data ? (
        <Loading />
      ) : logs.data.length ? (
        <Table label="Latest requests" rows={logs.data} columns={columns} rowKey={(r) => r.id} onRow={(r) => router.push(`/dashboard/requests?id=${r.id}`)} />
      ) : (
        <Empty title="No requests yet">Requests appear here a moment after the gateway answers them.</Empty>
      )}
    </Panel>
  );
}
