"use client";

import { cn } from "cn";
import { Search } from "lucide-react";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useEffect, useState } from "react";
import { Code, type Column, CopyButton, Empty, LoadError, Loading, PageHeader, QueryTable, StatusCode, Tag, Time } from "@/components/data";
import { SelectInput } from "@/components/form";
import { Segmented } from "@/components/segmented";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { Switch } from "@/components/ui/switch";
import { useOlder } from "@/components/use-infinite";
import { qs, useGet } from "@/lib/api";
import { at, cost, full, ms, num } from "@/lib/format";
import type { LogDetail, LogRow, Provider, VirtualKey } from "@/lib/types";

const outcomes = [["", "All"], ["ok", "Succeeded"], ["error", "Failed"]] as const;

export function Requests() {
  const router = useRouter();
  const path = usePathname();
  const params = useSearchParams();
  const get = (k: string) => params.get(k) ?? "";
  const status = (outcomes.find(([v]) => v === get("status")) ?? outcomes[0])[0];
  const [text, setText] = useState(get("q"));
  const [live, setLive] = useState(false);
  const set = (patch: Record<string, string>) => {
    const next = Object.fromEntries(params);
    router.replace(path + qs({ ...next, ...patch }), { scroll: false });
  };
  useEffect(() => {
    if (text === (params.get("q") ?? "")) return;
    const t = setTimeout(() => router.replace(path + qs({ ...Object.fromEntries(params), q: text }), { scroll: false }), 300);
    return () => clearTimeout(t);
  }, [text, params, path, router]);

  const filters = { q: get("q"), status, provider: get("provider"), key_id: get("key_id") };
  const logs = useOlder<LogRow>(`/logs${qs(filters)}`, 100, live && 5000);
  const providers = useGet<{ providers: Provider[] }>("/catalog/providers");
  const keys = useGet<VirtualKey[]>("/keys");
  const connected = providers.data?.providers.filter((p) => p.connection_count > 0) ?? [];
  const slowest = Math.max(...(logs.data ?? []).map((r) => r.latency_ms), 1);
  const filtered = Object.values(filters).some(Boolean);

  const columns: Column<LogRow>[] = [
    { head: "Time", cell: (r) => <Time iso={r.created_at} /> },
    { head: "Status", cell: (r) => <StatusCode code={r.status_code} /> },
    {
      head: "Model",
      className: "min-w-56",
      cell: (r) => (
        <button type="button" className="text-start outline-none focus-visible:underline">
          <span className="font-medium break-all">{r.requested_model ?? r.endpoint}</span>
          {r.provider && `${r.provider}/${r.model}` !== r.requested_model && <span className="block text-xs break-all text-muted-foreground">{`${r.provider}/${r.model}`}</span>}
        </button>
      ),
    },
    { head: "Key", className: "whitespace-nowrap", cell: (r) => r.key_name ?? <span className="text-muted-foreground">None</span> },
    { head: "Tries", end: true, cell: (r) => (r.attempt_count > 1 ? <Tag>{r.attempt_count}</Tag> : r.attempt_count) },
    { head: "In", end: true, cell: (r) => num(r.input_tokens) },
    { head: "Out", end: true, cell: (r) => num(r.output_tokens) },
    { head: "Cost", end: true, cell: (r) => cost(r.cost_micros) },
    {
      head: "Latency",
      className: "min-w-44",
      cell: (r) => (
        <div className="flex items-center gap-2.5">
          <span className="w-14 shrink-0 text-end">{ms(r.latency_ms)}</span>
          <span aria-hidden className="relative h-1.5 min-w-px flex-1">
            <span className="absolute inset-y-0 start-0 min-w-px rounded-xs bg-muted-foreground/45" style={{ width: `${(r.latency_ms / slowest) * 100}%` }} />
            {r.stream && r.ttft_ms !== null && <span className="absolute inset-y-0 start-0 rounded-xs bg-signal-1" style={{ width: `${(Math.min(r.ttft_ms, r.latency_ms) / slowest) * 100}%` }} />}
          </span>
        </div>
      ),
    },
  ];

  return (
    <>
      <PageHeader title="Requests" intro="Every call through the gateway, with the attempts it took to get an answer.">
        <label className="flex items-center gap-2">
          <Switch checked={live} onCheckedChange={setLive} />
          Live
        </label>
      </PageHeader>
      <div className="mb-4 flex flex-wrap items-center gap-3">
        <div className="relative w-full sm:w-72">
          <Search aria-hidden className="absolute start-2.5 top-2.5 size-4 text-muted-foreground" />
          <Input aria-label="Search requests" placeholder="Model, trace ID or error" value={text} onChange={(e) => setText(e.target.value)} className="ps-8.5" />
        </div>
        <Segmented label="Outcome" value={status} options={outcomes} onChange={(v) => set({ status: v })} />
        <SelectInput aria-label="Provider" value={filters.provider} onChange={(e) => set({ provider: e.target.value })} className="w-40">
          <option value="">Any provider</option>
          {connected.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
            </option>
          ))}
        </SelectInput>
        <SelectInput aria-label="Virtual key" value={filters.key_id} onChange={(e) => set({ key_id: e.target.value })} className="w-40">
          <option value="">Any key</option>
          {keys.data?.map((k) => (
            <option key={k.id} value={k.id}>
              {k.name}
            </option>
          ))}
        </SelectInput>
      </div>
      <QueryTable
        label="Requests"
        query={logs}
        rows={logs.data}
        columns={columns}
        rowKey={(r) => r.id}
        onRow={(r) => set({ id: r.id })}
        empty={filtered ? <Empty title="No requests match these filters" /> : <Empty title="No requests yet">Requests appear here a moment after the gateway answers them.</Empty>}
      />
      {logs.hasNextPage && (
        <Button variant="outline" className="mx-auto mt-4 flex" disabled={logs.isFetchingNextPage} onClick={() => logs.fetchNextPage()}>
          Load older requests
        </Button>
      )}
      {get("id") && <Detail id={get("id")} onClose={() => set({ id: "" })} />}
    </>
  );
}

function Detail({ id, onClose }: { id: string; onClose: () => void }) {
  const log = useGet<LogDetail>(`/logs/${encodeURIComponent(id)}`, { staleTime: Infinity });
  const d = log.data;
  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent className="w-full gap-0 overflow-x-hidden overflow-y-auto sm:max-w-2xl" aria-describedby={undefined}>
        <SheetHeader className="px-5 pt-5 pe-12">
          <SheetTitle className="text-lg break-all">{d ? (d.requested_model ?? d.endpoint) : "Request"}</SheetTitle>
          {d && (
            <SheetDescription asChild>
              <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
                <StatusCode code={d.status_code} />
                <span>{at(d.created_at)}</span>
                {d.combo && <span>Route {d.combo}</span>}
              </div>
            </SheetDescription>
          )}
        </SheetHeader>
        {log.error ? <LoadError error={log.error} retry={log.refetch} /> : d ? <DetailBody d={d} /> : <Loading />}
      </SheetContent>
    </Sheet>
  );
}

function DetailBody({ d }: { d: LogDetail }) {
  const facts: [string, React.ReactNode][] = [
    ["Input", full(d.input_tokens)],
    ["Output", full(d.output_tokens)],
    ["Cache read", full(d.cache_read_tokens)],
    ["Cache write", full(d.cache_write_tokens)],
    ["Reasoning", full(d.reasoning_tokens)],
    ["Cost", cost(d.cost_micros)],
  ];
  const context: [string, string | null][] = [
    ["Endpoint", d.endpoint],
    ["Client format", `${d.client_format}${d.stream ? ", streamed" : ""}`],
    ["Trace ID", d.trace_id],
    ["Request ID", d.id],
    ["Client IP", d.client_ip],
    ["User agent", d.user_agent],
  ];
  const sent = d.request_body ? JSON.stringify(d.request_body, null, 2) : d.request_body_raw;
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-7 px-5 pt-3 pb-8">
      {d.error && <p className="rounded-md border border-destructive/40 px-3 py-2.5 break-words text-destructive">{d.error}</p>}
      <Waterfall d={d} />
      <section>
        <h3 className="mb-2.5 font-medium">Tokens and cost</h3>
        <dl className="grid grid-cols-2 gap-x-6 gap-y-3 sm:grid-cols-3">
          {facts.map(([k, v]) => (
            <div key={k}>
              <dt className="text-xs text-muted-foreground">{k}</dt>
              <dd className="text-base">{v}</dd>
            </div>
          ))}
        </dl>
      </section>
      <section>
        <h3 className="mb-2.5 font-medium">Context</h3>
        <dl className="grid gap-2">
          {context.map(
            ([k, v]) =>
              v && (
                <div key={k} className="grid grid-cols-[7rem_minmax(0,1fr)] gap-3">
                  <dt className="text-muted-foreground">{k}</dt>
                  <dd className="font-mono text-xs leading-5 break-all">{v}</dd>
                </div>
              ),
          )}
        </dl>
      </section>
      <Body title={d.response_truncated ? "Response body (truncated)" : "Response body"} copy="Copy response" text={pretty(d.response_body)} />
      <Body title="Request body" copy="Copy request" text={sent} />
      <Body title="Request headers" copy="Copy headers" text={JSON.stringify(d.request_headers, null, 2)} />
    </div>
  );
}

function pretty(text: string | null) {
  if (!text) return text;
  try {
    return JSON.stringify(JSON.parse(text), null, 2);
  } catch {
    return text;
  }
}

/** A recorded body or header set. The copy button copies all of it, not only what is in view. */
function Body({ title, copy, text }: { title: string; copy: string; text: string | null }) {
  return (
    <section className="min-w-0">
      <div className="mb-2.5 flex min-h-8 items-center justify-between gap-3">
        <h3 className="font-medium">{title}</h3>
        {text && <CopyButton text={text} label={copy} />}
      </div>
      {text ? <Code text={text} /> : <p className="text-muted-foreground">Not recorded. Body logging can be turned on in settings.</p>}
    </section>
  );
}

/**
 * Attempts run one after another, so each span starts where the previous one ended.
 * The rest of the total is time spent in the gateway or streaming the answer.
 */
function Waterfall({ d }: { d: LogDetail }) {
  let end = 0;
  const spans = d.attempts.map((a) => {
    const start = end;
    end += a.latency_ms;
    return { ...a, start };
  });
  const total = Math.max(d.latency_ms, end, 1);
  const place = (start: number, length: number) => ({ insetInlineStart: `${(start / total) * 100}%`, width: `${(length / total) * 100}%` });
  return (
    <section>
      <div className="mb-2.5 flex items-baseline justify-between gap-3">
        <h3 className="font-medium">Timeline</h3>
        <p className="text-xs text-muted-foreground">
          {ms(d.latency_ms)} total{d.stream && d.ttft_ms !== null && `, first token after ${ms(d.ttft_ms)}`}
        </p>
      </div>
      {spans.length === 0 ? (
        <Empty title="No provider was called">The gateway answered this request itself.</Empty>
      ) : (
        <ol className="overflow-hidden rounded-md border">
          {spans.map((a, i) => {
            const ok = a.status >= 200 && a.status < 400;
            return (
              <li key={i} className="border-b px-3 py-2.5 last:border-0">
                <div className="flex items-center gap-3">
                  <span className="min-w-0 flex-1 break-all">
                    {a.provider}/{a.model}
                  </span>
                  <StatusCode code={a.status} />
                  <span className="w-16 text-end">{ms(a.latency_ms)}</span>
                </div>
                <div aria-hidden className="relative mt-2 h-2 bg-grid">
                  <span className={cn("absolute inset-y-0 min-w-0.5 rounded-xs", ok ? "bg-signal-2" : "bg-destructive")} style={place(a.start, a.latency_ms)} />
                  {ok && d.latency_ms > a.start + a.latency_ms && <span className="absolute inset-y-0 bg-signal-2/35" style={place(a.start + a.latency_ms, d.latency_ms - a.start - a.latency_ms)} />}
                  {ok && d.stream && d.ttft_ms !== null && <span className="absolute -inset-y-1 w-0.5 bg-signal-1" style={{ insetInlineStart: `${(d.ttft_ms / total) * 100}%` }} />}
                </div>
                {a.error && <p className="mt-2 text-xs break-words text-muted-foreground">{a.error}</p>}
                {a.cooldown_ms !== null && <p className="mt-1 text-xs text-warning">Account paused for {ms(a.cooldown_ms)}</p>}
              </li>
            );
          })}
        </ol>
      )}
    </section>
  );
}
