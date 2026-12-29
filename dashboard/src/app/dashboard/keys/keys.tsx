"use client";

import { Plus } from "lucide-react";
import { useState } from "react";
import { type Column, Empty, PageHeader, QueryTable, RowMenu, State, Time } from "@/components/data";
import { AreaField, FormDialog, SelectField, TextField } from "@/components/form";
import { SecretDialog } from "@/components/secret-dialog";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem, DropdownMenuSeparator } from "@/components/ui/dropdown-menu";
import { useConfirm } from "@/components/use-confirm";
import { useGet, useSend } from "@/lib/api";
import { cost, day, inputDay, list, num } from "@/lib/format";
import type { KeyScope, Project, Team, User, VirtualKey } from "@/lib/types";

const scopeLabels: Record<KeyScope, string> = { user: "User", team: "Team", project: "Project", organization: "Organization" };

export function Keys() {
  const { can } = useSession();
  const editable = can("member");
  const keys = useGet<VirtualKey[]>("/keys");
  const teams = useGet<Team[]>("/teams");
  const projects = useGet<Project[]>("/projects");
  const users = useGet<User[]>("/users", { enabled: can("admin") });
  const [open, setOpen] = useState<VirtualKey | "new">();
  const [secret, setSecret] = useState<string>();
  const [confirmation, ask] = useConfirm();
  const run = useSend({ silent: true });
  const expired = (k: VirtualKey) => k.expires_at !== null && new Date(k.expires_at).getTime() < Date.now();
  const ownerLabel = (k: VirtualKey) => {
    if (k.scope === "team") return `Team: ${teams.data?.find((t) => t.id === k.team_id)?.name ?? (k.team_id ? "Unknown team" : "No team")}`;
    if (k.scope === "project") return `Project: ${projects.data?.find((p) => p.id === k.project_id)?.name ?? (k.project_id ? "Unknown project" : "No project")}`;
    if (k.scope === "organization") return "Organization";
    return k.owner_email ?? "No owner";
  };

  const columns: Column<VirtualKey>[] = [
    {
      head: "Key",
      className: "min-w-44",
      cell: (k) => (
        <>
          <span className="font-medium">{k.name}</span>
          <span className="block font-mono text-xs text-muted-foreground">{k.key_prefix}</span>
        </>
      ),
    },
    {
      head: "State",
      cell: (k) =>
        k.status === "revoked" ? (
          <State tone="off">Revoked</State>
        ) : expired(k) ? (
          <State tone="off">Expired</State>
        ) : (
          <>
            <State>Active</State>
            {k.expires_at && <span className="block text-xs whitespace-nowrap text-muted-foreground">Until {day(k.expires_at)}</span>}
          </>
        ),
    },
    {
      head: "Scope",
      cell: (k) => (
        <>
          <span className="font-medium">{scopeLabels[k.scope]}</span>
          <span className="block text-xs break-all text-muted-foreground">{ownerLabel(k)}</span>
        </>
      ),
    },
    {
      head: "Models",
      className: "min-w-36",
      cell: (k) => (
        <>
          {k.allowed_models.length ? <span className="line-clamp-2 font-mono text-xs break-all">{k.allowed_models.join(", ")}</span> : "All"}
          {k.blocked_models.length > 0 && <span className="line-clamp-2 text-xs break-all text-muted-foreground">Except {k.blocked_models.join(", ")}</span>}
        </>
      ),
    },
    {
      head: "Limits per minute",
      cell: (k) => (k.rpm_limit === null && k.tpm_limit === null ? <span className="text-muted-foreground">None</span> : [k.rpm_limit !== null && `${num(k.rpm_limit)} requests`, k.tpm_limit !== null && `${num(k.tpm_limit)} tokens`].filter(Boolean).join(", ")),
    },
    { head: "Last used", cell: (k) => <Time iso={k.last_used_at} /> },
    { head: "Spend, 30 days", end: true, cell: (k) => cost(k.spend_30d_micros) },
    ...(editable
      ? [
          {
            head: <span className="sr-only">Actions</span>,
            end: true,
            cell: (k: VirtualKey) => (
              <RowMenu label={`Actions for ${k.name}`}>
                <DropdownMenuItem onSelect={() => setOpen(k)}>Edit</DropdownMenuItem>
                {k.status === "active" && (
                  <DropdownMenuItem onSelect={() => ask({ title: `Revoke ${k.name}?`, body: "Clients using this key are refused right away. A revoked key can't be turned back on.", action: "Revoke key", run: () => run.mutateAsync({ path: `/keys/${k.id}/revoke`, done: "Key revoked" }) })}>
                    Revoke
                  </DropdownMenuItem>
                )}
                <DropdownMenuSeparator />
                <DropdownMenuItem
                  variant="destructive"
                  onSelect={() => ask({ title: `Delete ${k.name}?`, body: "The key and its budgets are deleted. Past requests stay in the log without a key name.", action: "Delete key", run: () => run.mutateAsync({ method: "DELETE", path: `/keys/${k.id}`, done: "Key deleted" }) })}
                >
                  Delete
                </DropdownMenuItem>
              </RowMenu>
            ),
          },
        ]
      : []),
  ];

  return (
    <>
      <PageHeader title="Virtual keys" intro="Give each person, team, project or the whole organization its own key, with its own models, limits and budget.">
        {editable && (
          <Button onClick={() => setOpen("new")}>
            <Plus />
            Create key
          </Button>
        )}
      </PageHeader>
      <QueryTable label="Virtual keys" query={keys} rows={keys.data} columns={columns} rowKey={(k) => k.id} empty={<Empty title="No virtual keys">Clients need one to call the gateway.</Empty>} />
      {open && <KeyDialog current={open === "new" ? undefined : open} teams={teams.data ?? []} projects={projects.data ?? []} onClose={() => setOpen(undefined)} onCreated={setSecret} />}
      {secret && <SecretDialog title="Copy your new key" body="This is the only time the full key is shown." secret={secret} onClose={() => setSecret(undefined)} />}
      {confirmation}
    </>
  );
}

function KeyDialog({ current: k, teams, projects, onClose, onCreated }: { current?: VirtualKey; teams: Team[]; projects: Project[]; onClose: () => void; onCreated: (key: string) => void }) {
  const { me, can } = useSession();
  const admin = can("admin");
  const users = useGet<User[]>("/users", { enabled: admin });
  const send = useSend<{ key?: string }>({ silent: true });
  const [scope, setScope] = useState<KeyScope>(k?.scope ?? "user");
  const text = (f: FormData, name: string) => String(f.get(name) ?? "");
  const count = (f: FormData, name: string) => (f.get(name) ? Number(f.get(name)) : null);
  return (
    <FormDialog
      title={k ? `Edit ${k.name}` : "Create key"}
      submit={k ? "Save" : "Create key"}
      onClose={onClose}
      onSubmit={async (f) => {
        const day = text(f, "expires_at");
        const body = {
          name: text(f, "name"),
          scope,
          owner_user_id: scope === "user" ? (admin ? text(f, "owner_user_id") || me.id : me.id) : null,
          team_id: scope === "team" ? text(f, "team_id") || null : null,
          project_id: scope === "project" ? text(f, "project_id") || null : null,
          allowed_models: list(text(f, "allowed_models")),
          blocked_models: list(text(f, "blocked_models")),
          allowed_mcp_tools: list(text(f, "allowed_mcp_tools")),
          rpm_limit: count(f, "rpm_limit"),
          tpm_limit: count(f, "tpm_limit"),
          expires_at: day ? new Date(`${day}T23:59:59`).toISOString() : null,
        };
        if (k) return send.mutateAsync({ method: "PATCH", path: `/keys/${k.id}`, body, done: "Key saved" });
        const limit = count(f, "budget");
        const r = await send.mutateAsync({ path: "/keys", body: { ...body, budget: limit === null ? undefined : { limit_usd: limit, period: text(f, "period") } } });
        if (r.key) onCreated(r.key);
      }}
    >
      <div className="grid gap-5 sm:grid-cols-2">
        <TextField label="Name" name="name" defaultValue={k?.name} placeholder="Support chatbot" required />
        <SelectField label="Scope" name="scope" value={scope} onChange={(e) => setScope(e.target.value as KeyScope)} disabled={!admin && scope !== "user" && scope !== "team"} hint={admin ? "Who the key belongs to and whose limits it counts against." : "Members can create keys for themselves or for a team they join."}>
          {admin ? (
            (Object.keys(scopeLabels) as KeyScope[]).map((s) => (
              <option key={s} value={s}>
                {scopeLabels[s]}
              </option>
            ))
          ) : (
            <>
              <option value="user">User</option>
              <option value="team">Team</option>
            </>
          )}
        </SelectField>
        {scope === "user" && (admin ? (
          <SelectField key={users.data ? "ready" : "loading"} label="Owner" name="owner_user_id" defaultValue={k?.owner_user_id ?? me.id}>
            {(users.data ?? [me]).map((u) => (
              <option key={u.id} value={u.id}>
                {u.email}
              </option>
            ))}
          </SelectField>
        ) : (
          <TextField label="Owner" value={me.email} disabled readOnly />
        ))}
        {scope === "team" && (
          <SelectField label="Team" name="team_id" defaultValue={k?.team_id ?? ""} required>
            <option value="" disabled>
              Choose a team
            </option>
            {teams.map((t) => (
              <option key={t.id} value={t.id}>
                {t.name}
              </option>
            ))}
          </SelectField>
        )}
        {scope === "project" && (
          <SelectField label="Project" name="project_id" defaultValue={k?.project_id ?? ""} required>
            <option value="" disabled>
              Choose a project
            </option>
            {projects.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </SelectField>
        )}
        <TextField label="Expires" name="expires_at" type="date" defaultValue={inputDay(k?.expires_at)} />
        <TextField label="Requests per minute" name="rpm_limit" type="number" min={1} defaultValue={k?.rpm_limit ?? ""} placeholder="No limit" />
        <TextField label="Tokens per minute" name="tpm_limit" type="number" min={1} defaultValue={k?.tpm_limit ?? ""} placeholder="No limit" />
        {!k && (
          <>
            <TextField label="Budget in US dollars" name="budget" type="number" min={0.01} step="any" placeholder="No budget" />
            <SelectField label="Budget period" name="period" defaultValue="monthly">
              <option value="daily">Daily</option>
              <option value="weekly">Weekly</option>
              <option value="monthly">Monthly</option>
              <option value="total">Total</option>
            </SelectField>
          </>
        )}
      </div>
      <AreaField label="Allowed models" name="allowed_models" rows={2} defaultValue={k?.allowed_models.join("\n")} placeholder="anthropic/*" hint="One per line. * matches anything. Leave empty to allow all." />
      <AreaField label="Blocked models" name="blocked_models" rows={2} defaultValue={k?.blocked_models.join("\n")} hint="Always refused, even when allowed above." />
      <AreaField label="Allowed MCP tools" name="allowed_mcp_tools" rows={2} defaultValue={k?.allowed_mcp_tools.join("\n")} placeholder="github__*" hint="One per line. Leave empty to allow all." />
    </FormDialog>
  );
}
