"use client";

import { RefreshCw } from "lucide-react";
import { type Column, Empty, LoadError, Loading, PageHeader, Panel, State, Table, Tag } from "@/components/data";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { useGet, useSend } from "@/lib/api";
import { ago, duration, ms } from "@/lib/format";
import type { AccountQuota, QuotaWindow } from "@/lib/types";

const plans: Record<string, string> = { plus: "Plus", pro: "Pro", team: "Team", business: "Business", enterprise: "Enterprise", free: "Free", edu: "Edu" };

/** Pause or availability of one account, from the gateway's cooldowns. */
function Paused({ a }: { a: AccountQuota }) {
  const all = a.paused.find((p) => !p.model);
  if (all)
    return (
      <State tone="warn">
        Paused after {all.status}, back in {ms(all.remaining_ms)}
      </State>
    );
  if (a.paused.length) return <State tone="warn">{a.paused.length === 1 ? `Paused for ${a.paused[0]?.model}` : `Paused for ${a.paused.length} models`}</State>;
  if (a.quota.reading?.limit_reached) return <State tone="bad">Plan limit reached</State>;
  return <State>Available</State>;
}

/** One window with a bar, how much is used and when it resets. */
function WindowRow({ w }: { w: QuotaWindow }) {
  const used = Math.round(w.used_percent);
  const reset = w.resets_at ? Math.max(0, (new Date(w.resets_at).getTime() - Date.now()) / 1000) : null;
  const tone = used >= 100 ? "bg-destructive" : used >= 80 ? "bg-warning" : "bg-signal-1";
  return (
    <li className="grid gap-1.5">
      <div className="flex items-baseline justify-between gap-3">
        <span className="font-medium">{w.label}</span>
        <span className="tabular-nums">{used}% used</span>
      </div>
      <div role="meter" aria-label={`${w.label} used`} aria-valuemin={0} aria-valuemax={100} aria-valuenow={used} className="h-1.5 overflow-hidden rounded-full bg-muted">
        <span className={`block h-full ${tone}`} style={{ width: `${Math.min(used, 100)}%` }} />
      </div>
      <span className="text-xs text-muted-foreground">{reset === null ? "Reset time not given" : reset < 60 ? "Resets in under a minute" : `Resets in ${duration(reset)}`}</span>
    </li>
  );
}

/** A ChatGPT or Claude sign-in with its plan windows. */
function SignIn({ a, canRefresh }: { a: AccountQuota; canRefresh: boolean }) {
  const send = useSend({ silent: true });
  const q = a.quota;
  const plan = q.reading?.plan ? (plans[q.reading.plan] ?? q.reading.plan) : null;
  return (
    <Panel className="grid content-start gap-4 p-4">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <p className="font-medium break-all">{a.name}</p>
          <p className="text-xs text-muted-foreground">
            {a.provider_name}
            {plan && ` · ${plan}`}
          </p>
        </div>
        <Paused a={a} />
      </div>
      {q.reading ? (
        <ul className="grid gap-4">
          {q.reading.windows.map((w) => (
            <WindowRow key={w.id} w={w} />
          ))}
        </ul>
      ) : (
        <p className="text-pretty text-muted-foreground">Limits unavailable. {q.error}</p>
      )}
      {q.status === "stale" && (
        <p role="note" className="text-xs text-pretty text-warning">
          The newest read failed: {q.error} This is the reading from {ago(q.read_at)}.
        </p>
      )}
      <div className="flex flex-wrap items-center justify-between gap-2 border-t pt-3 text-xs text-muted-foreground">
        <span>
          {q.read_at ? `Read ${ago(q.read_at)}` : "Not read yet"}
          {q.reading?.reset_credits ? ` · ${q.reading.reset_credits} reset ${q.reading.reset_credits === 1 ? "credit" : "credits"} available` : ""}
        </span>
        {canRefresh && (
          <Button variant="ghost" size="sm" className="ms-auto" disabled={send.isPending} onClick={() => send.mutate({ path: `/quota/${a.connection_id}/refresh` })}>
            <RefreshCw className={send.isPending ? "animate-spin" : undefined} />
            Read again
          </Button>
        )}
      </div>
    </Panel>
  );
}

/** Plan limits of sign-ins and pauses of every account, in one place. */
export function Quota() {
  const { can } = useSession();
  const list = useGet<AccountQuota[]>("/quota", { refetchInterval: 60_000 });
  const signIns = (list.data ?? []).filter((a) => a.kind);
  const others = (list.data ?? []).filter((a) => !a.kind);
  const columns: Column<AccountQuota>[] = [
    {
      head: "Account",
      className: "min-w-48",
      cell: (a) => (
        <>
          <span className="font-medium break-all">{a.name}</span>
          <span className="block text-xs text-muted-foreground">{a.provider_name}</span>
        </>
      ),
    },
    { head: "Sign-in", className: "hidden sm:table-cell", cell: (a) => <Tag>{a.auth_type === "oauth" ? "OAuth" : a.auth_type === "none" ? "None" : "API key"}</Tag> },
    { head: "State", cell: (a) => <Paused a={a} /> },
  ];
  return (
    <>
      <PageHeader
        title="Account limits"
        intro="How much of each ChatGPT and Claude plan is used, and which accounts are paused after an error. Limits are read at most every five minutes; Keiko doesn't read other providers' limits yet, so only pauses show for them."
      />
      {list.error ? (
        <LoadError error={list.error} retry={list.refetch} />
      ) : !list.data ? (
        <Loading />
      ) : list.data.length === 0 ? (
        <Empty title="No accounts yet">Connect an account on the Providers page to see its limits here.</Empty>
      ) : (
        <div className="grid gap-6">
          {signIns.length > 0 && (
            <section aria-label="Sign-ins" className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
              {signIns.map((a) => (
                <SignIn key={a.connection_id} a={a} canRefresh={can("member")} />
              ))}
            </section>
          )}
          {others.length > 0 && (
            <Panel title="Other accounts">
              <Table label="Other accounts" rows={others} columns={columns} rowKey={(a) => a.connection_id} />
            </Panel>
          )}
        </div>
      )}
    </>
  );
}
