"use client";

import { Search } from "lucide-react";
import { useDeferredValue, useState } from "react";
import { type Column, Empty, PageHeader, QueryTable, State, Time } from "@/components/data";
import { SelectInput } from "@/components/form";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useOlder } from "@/components/use-infinite";
import { qs } from "@/lib/api";
import type { AuditEvent } from "@/lib/types";

const areas = [["", "Everything"], ["auth.", "Sign-ins"], ["user.", "Users"], ["team.", "Teams"], ["key.", "Virtual keys"], ["budget.", "Budgets"], ["connection.", "Provider accounts"], ["combo.", "Routes"], ["mcp.", "MCP servers"], ["settings.", "Settings"]] as const;

const names: Record<string, string> = {
  "auth.login": "Signed in",
  "auth.login_failed": "Sign-in failed",
  "auth.locked": "Locked out",
  "user.create": "Added a user",
  "user.update": "Changed a user",
  "user.delete": "Removed a user",
  "user.reset_password": "Reset a password",
  "user.change_password": "Changed own password",
  "user.unlock": "Unlocked a user",
  "team.create": "Created a team",
  "team.update": "Changed a team",
  "team.delete": "Deleted a team",
  "team.member_add": "Added a team member",
  "team.member_remove": "Removed a team member",
  "project.create": "Created a project",
  "project.delete": "Deleted a project",
  "key.create": "Created a key",
  "key.update": "Changed a key",
  "key.revoke": "Revoked a key",
  "key.delete": "Deleted a key",
  "budget.create": "Created a budget",
  "budget.update": "Changed a budget",
  "budget.reset": "Reset a budget",
  "budget.delete": "Deleted a budget",
  "connection.create": "Connected an account",
  "connection.update": "Changed an account",
  "connection.delete": "Removed an account",
  "provider_node.create": "Added a custom provider",
  "provider_node.delete": "Removed a custom provider",
  "custom_model.upsert": "Saved a custom model",
  "custom_model.delete": "Removed a custom model",
  "pricing.upsert": "Changed a price",
  "pricing.delete": "Reset a price",
  "disabled_models.replace": "Turned models on or off",
  "combo.upsert": "Saved a route",
  "combo.delete": "Deleted a route",
  "aliases.replace": "Changed model aliases",
  "mcp.create": "Added an MCP server",
  "mcp.update": "Changed an MCP server",
  "mcp.delete": "Removed an MCP server",
  "settings.update": "Changed settings",
};

const tone = (action: string) => (action === "auth.locked" ? "bad" : action === "auth.login_failed" ? "warn" : "ok");

const columns: Column<AuditEvent>[] = [
  { head: "Time", cell: (e) => <Time iso={e.created_at} /> },
  { head: "Event", cell: (e) => <State tone={tone(e.action)}>{names[e.action] ?? e.action}</State> },
  { head: "By", className: "min-w-40", cell: (e) => e.actor_email ?? <span className="text-muted-foreground">Unknown</span> },
  {
    head: "Target and details",
    className: "min-w-64",
    cell: (e) => (
      <div className="font-mono text-xs leading-5 break-all">
        {e.target}
        {Object.keys(e.details).length > 0 && <span className="line-clamp-2 text-muted-foreground" title={JSON.stringify(e.details)}>{JSON.stringify(e.details)}</span>}
      </div>
    ),
  },
  { head: "IP address", cell: (e) => <span className="font-mono text-xs">{e.ip ?? "Not recorded"}</span> },
];

export function Audit() {
  const [area, setArea] = useState("");
  const [text, setText] = useState("");
  const q = useDeferredValue(text);
  const events = useOlder<AuditEvent>(`/audit${qs({ action: area, q })}`, 100);
  return (
    <>
      <PageHeader title="Audit log" intro="Sign-ins and every change made through the admin API." />
      <div className="mb-4 flex flex-wrap gap-3">
        <div className="relative w-full sm:w-72">
          <Search aria-hidden className="absolute start-2.5 top-2.5 size-4 text-muted-foreground" />
          <Input aria-label="Search the audit log" placeholder="Person, target or IP" value={text} onChange={(e) => setText(e.target.value)} className="ps-8.5" />
        </div>
        <SelectInput aria-label="Area" value={area} onChange={(e) => setArea(e.target.value)} className="w-44">
          {areas.map(([v, t]) => (
            <option key={v} value={v}>
              {t}
            </option>
          ))}
        </SelectInput>
      </div>
      <QueryTable label="Audit log" query={events} rows={events.data} columns={columns} rowKey={(e) => e.id} empty={<Empty title="Nothing recorded for this filter" />} />
      {events.hasNextPage && (
        <Button variant="outline" className="mx-auto mt-4 flex" disabled={events.isFetchingNextPage} onClick={() => events.fetchNextPage()}>
          Load older events
        </Button>
      )}
    </>
  );
}
