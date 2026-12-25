"use client";

import { Plus } from "lucide-react";
import { useState } from "react";
import { Code, type Column, Empty, LoadError, Loading, PageHeader, Panel, QueryTable, RowMenu, State, Tag, Time } from "@/components/data";
import { AreaField, FormDialog, SelectField, TextField } from "@/components/form";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { Switch } from "@/components/ui/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useConfirm } from "@/components/use-confirm";
import { useGet, useSend } from "@/lib/api";
import { list, ms } from "@/lib/format";
import type { McpCall, McpServer, McpToolset } from "@/lib/types";
import { headerLines } from "../providers/providers";

export function Mcp() {
  const { can } = useSession();
  const admin = can("admin");
  const servers = useGet<McpServer[]>("/mcp/servers");
  const [open, setOpen] = useState<McpServer | "new">();
  const [confirmation, ask] = useConfirm();
  const send = useSend();
  const run = useSend({ silent: true });
  const columns: Column<McpServer>[] = [
    { head: "Server", cell: (s) => <span className="font-medium">{s.name}</span> },
    { head: "Address", className: "min-w-60", cell: (s) => <span className="font-mono text-xs break-all">{s.url ?? [s.command, ...s.args].join(" ")}</span> },
    { head: "Transport", cell: (s) => <Tag>{s.transport}</Tag> },
    { head: "Stored secrets", cell: (s) => [...s.header_keys, ...s.env_keys].join(", ") || <span className="text-muted-foreground">None</span> },
    { head: "Blocked tools", className: "min-w-32", cell: (s) => (s.denied_tools.length ? <span className="font-mono text-xs break-all">{s.denied_tools.join(", ")}</span> : <span className="text-muted-foreground">None</span>) },
    ...(admin
      ? [
          { head: "On", cell: (s: McpServer) => <Switch aria-label={`Use ${s.name}`} checked={s.enabled} onCheckedChange={(enabled) => send.mutate({ method: "PATCH", path: `/mcp/servers/${s.id}`, body: { enabled } })} /> },
          {
            head: <span className="sr-only">Actions</span>,
            end: true,
            cell: (s: McpServer) => (
              <RowMenu label={`Actions for ${s.name}`}>
                <DropdownMenuItem onSelect={() => setOpen(s)}>Edit</DropdownMenuItem>
                <DropdownMenuItem
                  variant="destructive"
                  onSelect={() => ask({ title: `Remove ${s.name}?`, body: "Its tools disappear for every key, and stored secrets are deleted.", action: "Remove server", run: () => run.mutateAsync({ method: "DELETE", path: `/mcp/servers/${s.id}`, done: "Server removed" }) })}
                >
                  Remove
                </DropdownMenuItem>
              </RowMenu>
            ),
          },
        ]
      : []),
  ];
  return (
    <>
      <PageHeader title="MCP gateway" intro="One MCP endpoint in front of your tool servers. Virtual keys decide which tools each client can call.">
        {admin && (
          <Button onClick={() => setOpen("new")}>
            <Plus />
            Add server
          </Button>
        )}
      </PageHeader>
      <Tabs defaultValue="servers" className="gap-4">
        <TabsList>
          <TabsTrigger value="servers">Servers</TabsTrigger>
          <TabsTrigger value="tools">Tools</TabsTrigger>
          <TabsTrigger value="calls">Calls</TabsTrigger>
        </TabsList>
        <TabsContent value="servers">
          <QueryTable label="MCP servers" query={servers} rows={servers.data} columns={columns} rowKey={(s) => s.id} empty={<Empty title="No MCP servers">Add one and its tools become available at /mcp.</Empty>} />
        </TabsContent>
        <TabsContent value="tools">
          <Tools />
        </TabsContent>
        <TabsContent value="calls">
          <Calls />
        </TabsContent>
      </Tabs>
      {open === "new" && <NewServer onClose={() => setOpen(undefined)} />}
      {open && open !== "new" && <EditServer server={open} onClose={() => setOpen(undefined)} />}
      {confirmation}
    </>
  );
}

function Tools() {
  const tools = useGet<McpToolset[]>("/mcp/tools", { staleTime: 60_000 });
  if (tools.error) return <Panel><LoadError error={tools.error} retry={tools.refetch} /></Panel>;
  if (!tools.data) return <Panel><Loading /></Panel>;
  if (!tools.data.length) return <Panel><Empty title="No tools">Turn on a server to list what it offers.</Empty></Panel>;
  return (
    <div className="grid gap-4">
      {tools.data.map((s) => (
        <Panel key={s.server} title={s.server}>
          {s.ok ? (
            <ul className="divide-y border-t">
              {s.tools?.map((t) => (
                <li key={t.name} className="flex items-start justify-between gap-6 px-4 py-2.5">
                  <div className="min-w-0">
                    <p className="font-mono text-xs leading-5 break-all">{`${s.server}__${t.name}`}</p>
                    {t.description && <p className="line-clamp-2 text-muted-foreground">{t.description}</p>}
                  </div>
                  <State tone={t.denied ? "off" : "ok"}>{t.denied ? "Blocked" : "Allowed"}</State>
                </li>
              ))}
            </ul>
          ) : (
            <p className="px-4 pt-1 pb-4 break-words">
              <State tone="bad">Not reachable</State>
              <span className="mt-1 block text-muted-foreground">{s.error}</span>
            </p>
          )}
        </Panel>
      ))}
    </div>
  );
}

function Calls() {
  const calls = useGet<McpCall[]>("/mcp/logs", { refetchInterval: 15_000 });
  const columns: Column<McpCall>[] = [
    { head: "Time", cell: (c) => <Time iso={c.created_at} /> },
    { head: "Result", cell: (c) => <State tone={c.status === "ok" ? "ok" : c.status === "denied" ? "warn" : "bad"}>{{ ok: "Succeeded", denied: "Blocked" }[c.status] ?? "Failed"}</State> },
    { head: "Tool", cell: (c) => <span className="font-mono text-xs">{`${c.server}__${c.tool}`}</span> },
    {
      head: "Arguments",
      className: "min-w-64",
      cell: (c) => (
        <>
          {c.arguments != null && (
            <details>
              <summary className="line-clamp-1 max-w-96 cursor-pointer font-mono text-xs break-all">{JSON.stringify(c.arguments)}</summary>
              <Code text={JSON.stringify(c.arguments, null, 2)} className="mt-2" />
            </details>
          )}
          {c.error && <span className="text-xs break-words text-muted-foreground">{c.error}</span>}
        </>
      ),
    },
    { head: "Latency", end: true, cell: (c) => ms(c.latency_ms) },
  ];
  return <QueryTable label="Tool calls" query={calls} rows={calls.data} columns={columns} rowKey={(c) => c.id} empty={<Empty title="No tool calls yet" />} />;
}

function NewServer({ onClose }: { onClose: () => void }) {
  const send = useSend({ silent: true });
  const [transport, setTransport] = useState("http");
  return (
    <FormDialog
      title="Add MCP server"
      submit="Add server"
      onClose={onClose}
      onSubmit={(f) =>
        send.mutateAsync({
          path: "/mcp/servers",
          done: "Server added",
          body: {
            name: f.get("name"),
            transport,
            denied_tools: list(String(f.get("denied_tools"))),
            ...(transport === "http" ? { url: f.get("url"), headers: headerLines(String(f.get("secrets"))) } : { command: f.get("command"), args: String(f.get("args")).split("\n").filter(Boolean), env: headerLines(String(f.get("secrets"))) }),
          },
        })
      }
    >
      <div className="grid gap-5 sm:grid-cols-2">
        <TextField label="Name" name="name" placeholder="github" pattern="[a-z0-9][a-z0-9_\-]{0,31}" required hint="Lowercase. Becomes the prefix of every tool." />
        <SelectField label="Transport" value={transport} onChange={(e) => setTransport(e.target.value)}>
          <option value="http">HTTP</option>
          <option value="stdio">Command on the gateway host</option>
        </SelectField>
      </div>
      {transport === "http" ? (
        <TextField key="url" label="URL" name="url" type="url" placeholder="https://mcp.internal/mcp" required />
      ) : (
        <>
          <TextField key="command" label="Command" name="command" placeholder="npx" required />
          <AreaField label="Arguments" name="args" rows={3} placeholder={"-y\n@modelcontextprotocol/server-filesystem\n/data"} hint="One per line." />
        </>
      )}
      <AreaField label={transport === "http" ? "Headers" : "Environment variables"} name="secrets" rows={3} placeholder={transport === "http" ? "Authorization: Bearer …" : "GITHUB_TOKEN: …"} hint="One per line, as Name: value. Encrypted before they are stored." />
      <TextField label="Blocked tools" name="denied_tools" placeholder="delete_*, write_file" hint="Separate with commas. * matches anything." />
    </FormDialog>
  );
}

function EditServer({ server: s, onClose }: { server: McpServer; onClose: () => void }) {
  const send = useSend({ silent: true });
  return (
    <FormDialog
      title={`Edit ${s.name}`}
      submit="Save"
      onClose={onClose}
      onSubmit={(f) => {
        const headers = String(f.get("headers") ?? "").trim();
        return send.mutateAsync({ method: "PATCH", path: `/mcp/servers/${s.id}`, done: "Server saved", body: { denied_tools: list(String(f.get("denied_tools"))), url: f.get("url") ?? undefined, headers: headers ? headerLines(headers) : undefined } });
      }}
    >
      {s.transport === "http" && (
        <>
          <TextField label="URL" name="url" type="url" defaultValue={s.url ?? ""} required />
          <AreaField label="Replace headers" name="headers" rows={3} hint={s.header_keys.length ? `Stored now: ${s.header_keys.join(", ")}. Leave empty to keep them.` : "One per line, as Name: value."} />
        </>
      )}
      <TextField label="Blocked tools" name="denied_tools" defaultValue={s.denied_tools.join(", ")} hint="Separate with commas. * matches anything." />
    </FormDialog>
  );
}
