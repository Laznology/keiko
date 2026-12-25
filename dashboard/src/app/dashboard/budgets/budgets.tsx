"use client";

import { Plus } from "lucide-react";
import { useState } from "react";
import { type Column, Empty, PageHeader, QueryTable, RowMenu, State } from "@/components/data";
import { FormDialog, SelectField, TextField } from "@/components/form";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem, DropdownMenuSeparator } from "@/components/ui/dropdown-menu";
import { useConfirm } from "@/components/use-confirm";
import { useGet, useSend } from "@/lib/api";
import { cost, pct } from "@/lib/format";
import type { Budget, Project, Team, User, VirtualKey } from "@/lib/types";

const scopes = { org: "Everything", team: "Team", project: "Project", user: "User", key: "Virtual key", model: "Model" } as const;
const periods = { daily: "Daily", weekly: "Weekly", monthly: "Monthly", total: "Total" } as const;
type Scope = Budget["scope_type"];

/** Names for the ids a budget can point at, by scope. */
function useTargets(): Partial<Record<Scope, [id: string, name: string][]>> {
  const teams = useGet<Team[]>("/teams");
  const projects = useGet<Project[]>("/projects");
  const users = useGet<User[]>("/users");
  const keys = useGet<VirtualKey[]>("/keys");
  return {
    team: teams.data?.map((t) => [t.id, t.name]),
    project: projects.data?.map((p) => [p.id, p.name]),
    user: users.data?.map((u) => [u.id, u.email]),
    key: keys.data?.map((k) => [k.id, k.name]),
  };
}

export function Budgets() {
  const { can } = useSession();
  const admin = can("admin");
  const budgets = useGet<Budget[]>("/budgets", { refetchInterval: 30_000 });
  const targets = useTargets();
  const [open, setOpen] = useState<Budget | "new">();
  const [confirmation, ask] = useConfirm();
  const run = useSend({ silent: true });

  const scopeOf = (b: Budget) => {
    if (b.scope_type === "org") return scopes.org;
    if (b.scope_type === "model") return `Model ${b.scope_id}`;
    return `${scopes[b.scope_type]} ${targets[b.scope_type]?.find(([id]) => id === b.scope_id)?.[1] ?? b.scope_id.slice(0, 8)}`;
  };

  const columns: Column<Budget>[] = [
    {
      head: "Budget",
      className: "min-w-52",
      cell: (b) => (
        <>
          <span className="font-medium">{b.name || scopeOf(b)}</span>
          <span className="block text-xs break-all text-muted-foreground">
            {b.name && scopeOf(b)}
            {b.model_pattern && `${b.name ? ", " : ""}only ${b.model_pattern}`}
          </span>
        </>
      ),
    },
    { head: "Period", cell: (b) => periods[b.period] },
    {
      head: "Spent",
      className: "min-w-64",
      cell: (b) => {
        const share = b.limit_micros ? (b.spent_micros / b.limit_micros) * 100 : 100;
        const tone = share >= 100 ? "bad" : share >= b.soft_limit_pct ? "warn" : "ok";
        return (
          <div className="grid gap-1.5 py-1">
            <div className="flex justify-between gap-4 whitespace-nowrap">
              <span>
                {cost(b.spent_micros)} <span className="text-muted-foreground">of {cost(b.limit_micros)}</span>
              </span>
              <State tone={tone}>{b.limit_micros ? pct(b.spent_micros, b.limit_micros) : "No allowance"}</State>
            </div>
            <div aria-hidden className="relative h-1.5 rounded-xs bg-secondary">
              <span className={`absolute inset-y-0 start-0 rounded-xs ${tone === "bad" ? "bg-destructive" : "bg-signal-3"}`} style={{ width: `${Math.min(share, 100)}%` }} />
              <span className="absolute -inset-y-0.5 w-px bg-foreground/60" style={{ insetInlineStart: `${b.soft_limit_pct}%` }} />
            </div>
          </div>
        );
      },
    },
    { head: "Alert at", end: true, cell: (b) => `${b.soft_limit_pct}%` },
    { head: "When it runs out", cell: (b) => (b.action === "block" ? "Requests are refused" : "Alert only") },
    ...(admin
      ? [
          {
            head: <span className="sr-only">Actions</span>,
            end: true,
            cell: (b: Budget) => {
              const name = b.name || scopeOf(b);
              return (
                <RowMenu label={`Actions for ${name}`}>
                  <DropdownMenuItem onSelect={() => setOpen(b)}>Edit</DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => ask({ title: `Reset ${name}?`, body: "Recorded spend for this budget goes back to zero. The request log is not affected.", action: "Reset spend", run: () => run.mutateAsync({ path: `/budgets/${b.id}/reset`, done: "Budget reset" }) })}>Reset spend</DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem variant="destructive" onSelect={() => ask({ title: `Delete ${name}?`, body: "Requests it covers are no longer limited by it.", action: "Delete budget", run: () => run.mutateAsync({ method: "DELETE", path: `/budgets/${b.id}`, done: "Budget deleted" }) })}>
                    Delete
                  </DropdownMenuItem>
                </RowMenu>
              );
            },
          },
        ]
      : []),
  ];

  return (
    <>
      <PageHeader title="Budgets" intro="Spending limits for the whole organization, or for one team, project, user, key or model.">
        {admin && (
          <Button onClick={() => setOpen("new")}>
            <Plus />
            New budget
          </Button>
        )}
      </PageHeader>
      <QueryTable label="Budgets" query={budgets} rows={budgets.data} columns={columns} rowKey={(b) => b.id} empty={<Empty title="No budgets">Spending is unlimited until you set one.</Empty>} />
      {open && <BudgetDialog current={open === "new" ? undefined : open} targets={targets} onClose={() => setOpen(undefined)} />}
      {confirmation}
    </>
  );
}

function BudgetDialog({ current: b, targets, onClose }: { current?: Budget; targets: ReturnType<typeof useTargets>; onClose: () => void }) {
  const send = useSend({ silent: true });
  const [scope, setScope] = useState<Scope>("org");
  return (
    <FormDialog
      title={b ? "Edit budget" : "New budget"}
      submit={b ? "Save" : "Create budget"}
      onClose={onClose}
      onSubmit={(f) => {
        const body = { name: f.get("name"), limit_usd: Number(f.get("limit_usd")), soft_limit_pct: Number(f.get("soft_limit_pct")), action: f.get("action"), period: f.get("period") };
        return b
          ? send.mutateAsync({ method: "PATCH", path: `/budgets/${b.id}`, body, done: "Budget saved" })
          : send.mutateAsync({ path: "/budgets", done: "Budget created", body: { ...body, scope_type: scope, scope_id: f.get("scope_id") ?? "", model_pattern: f.get("model_pattern") || null } });
      }}
    >
      <TextField label="Name" name="name" defaultValue={b?.name} placeholder="Research team, monthly" />
      {!b && (
        <div className="grid gap-5 sm:grid-cols-2">
          <SelectField label="Applies to" value={scope} onChange={(e) => setScope(e.target.value as Scope)}>
            {Object.entries(scopes).map(([k, t]) => (
              <option key={k} value={k}>
                {t}
              </option>
            ))}
          </SelectField>
          {scope === "model" ? (
            <TextField label="Model" name="scope_id" placeholder="anthropic/claude-*" required hint="* matches anything." />
          ) : (
            scope !== "org" && (
              <SelectField key={scope} label={scopes[scope]} name="scope_id" defaultValue="" required>
                <option value="" disabled>
                  Choose one
                </option>
                {targets[scope]?.map(([id, name]) => (
                  <option key={id} value={id}>
                    {name}
                  </option>
                ))}
              </SelectField>
            )
          )}
          {scope !== "model" && <TextField label="Only these models" name="model_pattern" placeholder="openai/*" hint="Leave empty to count every model." />}
        </div>
      )}
      <div className="grid gap-5 sm:grid-cols-2">
        <TextField label="Limit in US dollars" name="limit_usd" type="number" min={0} step="any" defaultValue={b && b.limit_micros / 1e6} required />
        <SelectField label="Period" name="period" defaultValue={b?.period ?? "monthly"} hint="Periods start at midnight UTC.">
          {Object.entries(periods).map(([k, t]) => (
            <option key={k} value={k}>
              {t}
            </option>
          ))}
        </SelectField>
        <TextField label="Alert at percent" name="soft_limit_pct" type="number" min={1} max={100} defaultValue={b?.soft_limit_pct ?? 80} required />
        <SelectField label="When it runs out" name="action" defaultValue={b?.action ?? "block"}>
          <option value="block">Refuse requests</option>
          <option value="alert">Alert only</option>
        </SelectField>
      </div>
    </FormDialog>
  );
}
