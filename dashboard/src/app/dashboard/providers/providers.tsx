"use client";

import { useQuery } from "@tanstack/react-query";
import { ExternalLink, Plus, Search } from "lucide-react";
import { useState } from "react";
import { type Column, Empty, PageHeader, QueryTable, RowMenu, State, Tag } from "@/components/data";
import { AreaField, FormDialog, FormError, SelectField, TextField } from "@/components/form";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useConfirm } from "@/components/use-confirm";
import { type ApiError, gw, useGet, useSend } from "@/lib/api";
import { ms } from "@/lib/format";
import type { Connection, ConnectionTest, Provider, ProviderNode } from "@/lib/types";

type Open = { kind: "new"; provider?: string } | { kind: "chatgpt"; connection?: Connection } | { kind: "edit"; connection: Connection } | { kind: "node" };

/** Catalog id of the provider that is reached with a ChatGPT account. */
const CHATGPT = "codex";

/** Parses `Name: value` lines. */
export function headerLines(text: string) {
  return Object.fromEntries(
    text
      .split("\n")
      .filter((l) => l.trim())
      .map((l) => {
        const at = l.indexOf(":");
        if (at < 1) throw new Error(`"${l.trim()}" needs the form Name: value`);
        return [l.slice(0, at).trim(), l.slice(at + 1).trim()];
      }),
  );
}

export function Providers() {
  const { can } = useSession();
  const admin = can("admin");
  const connections = useGet<Connection[]>("/connections", { refetchInterval: 15_000 });
  const catalog = useGet<{ providers: Provider[]; total_models: number }>("/catalog/providers");
  const nodes = useGet<ProviderNode[]>("/provider-nodes");
  const [open, setOpen] = useState<Open>();
  const [search, setSearch] = useState("");
  const [tests, setTests] = useState<Record<string, ConnectionTest | "running">>({});
  const [confirmation, ask] = useConfirm();
  const send = useSend();
  const run = useSend({ silent: true });
  const providers = catalog.data?.providers ?? [];
  const nameOf = (id: string) => providers.find((p) => p.id === id)?.name ?? id;

  const test = async (id: string) => {
    setTests((t) => ({ ...t, [id]: "running" }));
    const result = await gw<ConnectionTest>(`/connections/${id}/test`, { method: "POST", body: {} }).catch((e: Error): ConnectionTest => ({ ok: false, status: 0, latency_ms: 0, error: e.message }));
    setTests((t) => ({ ...t, [id]: result }));
  };

  const accounts: Column<Connection>[] = [
    {
      head: "Account",
      className: "min-w-48",
      cell: (c) => (
        <>
          <span className="font-medium">{c.name}</span>
          <span className="block text-xs text-muted-foreground">{nameOf(c.provider_id)}</span>
        </>
      ),
    },
    {
      head: "State",
      cell: (c) =>
        !c.is_active ? (
          <State tone="off">Off</State>
        ) : c.cooldown ? (
          <State tone="warn">
            Paused after {c.cooldown.status}, {ms(c.cooldown.remaining_ms)} left
          </State>
        ) : c.auth_type !== "none" && !c.has_secret ? (
          <State tone="bad">No credentials</State>
        ) : (
          <State>Available</State>
        ),
    },
    {
      head: "Last test",
      className: "min-w-40",
      cell: (c) => {
        const t = tests[c.id];
        if (!t) return <span className="text-muted-foreground">Not tested</span>;
        if (t === "running") return <span role="status">Testing…</span>;
        return (
          <div role="status">
            <State tone={t.ok ? "ok" : "bad"}>{t.ok ? `Answered in ${ms(t.latency_ms)}` : `Failed${t.status ? ` with ${t.status}` : ""}`}</State>
            {!t.ok && <span className="line-clamp-2 max-w-72 text-xs break-words text-muted-foreground">{t.error ?? t.body}</span>}
          </div>
        );
      },
    },
    { head: "Sign-in", cell: (c) => <Tag>{{ apikey: "API key", oauth: "OAuth", none: "None" }[c.auth_type]}</Tag> },
    { head: "Priority", end: true, cell: (c) => c.priority },
    ...(admin
      ? [
          {
            head: "On",
            cell: (c: Connection) => <Switch aria-label={`Use ${c.name}`} checked={c.is_active} onCheckedChange={(is_active) => send.mutate({ method: "PATCH", path: `/connections/${c.id}`, body: { is_active } })} />,
          },
          {
            head: <span className="sr-only">Actions</span>,
            end: true,
            cell: (c: Connection) => (
              <RowMenu label={`Actions for ${c.name}`}>
                <DropdownMenuItem disabled={!c.is_active} onSelect={() => test(c.id)}>
                  Send a test request
                </DropdownMenuItem>
                <DropdownMenuItem onSelect={() => setOpen({ kind: "edit", connection: c })}>Edit</DropdownMenuItem>
                {c.provider_id === CHATGPT && <DropdownMenuItem onSelect={() => setOpen({ kind: "chatgpt", connection: c })}>Sign in again</DropdownMenuItem>}
                <DropdownMenuItem
                  variant="destructive"
                  onSelect={() =>
                    ask({
                      title: `Remove ${c.name}?`,
                      body: "The stored credentials are deleted and routes stop using this account.",
                      action: "Remove account",
                      run: () => run.mutateAsync({ method: "DELETE", path: `/connections/${c.id}`, done: "Account removed" }),
                    })
                  }
                >
                  Remove
                </DropdownMenuItem>
              </RowMenu>
            ),
          },
        ]
      : []),
  ];

  const needle = search.toLowerCase();
  const found = providers.filter((p) => !needle || p.name.toLowerCase().includes(needle) || p.id.includes(needle)).sort((a, b) => Number(b.supported) - Number(a.supported) || b.connection_count - a.connection_count || a.name.localeCompare(b.name));
  const catalogColumns: Column<Provider>[] = [
    {
      head: "Provider",
      className: "min-w-44",
      cell: (p) => (
        <>
          <span className="font-medium">{p.name}</span>
          <span className="block font-mono text-xs text-muted-foreground">{p.alias ?? p.id}</span>
        </>
      ),
    },
    { head: "Models", end: true, cell: (p) => p.model_count },
    { head: "Format", cell: (p) => <Tag>{p.format}</Tag> },
    { head: "Free tier", cell: (p) => (p.has_free ? "Yes" : <span className="text-muted-foreground">No</span>) },
    { head: "Accounts", end: true, cell: (p) => p.connection_count },
    {
      head: <span className="sr-only">Actions</span>,
      end: true,
      cell: (p) =>
        !p.supported ? (
          <span className="text-muted-foreground">Not supported yet</span>
        ) : (
          admin && (
            <Button variant="outline" size="sm" aria-label={`Connect ${p.name}`} onClick={() => setOpen(p.id === CHATGPT ? { kind: "chatgpt" } : { kind: "new", provider: p.id })}>
              Connect
            </Button>
          )
        ),
    },
  ];

  const nodeColumns: Column<ProviderNode>[] = [
    {
      head: "Provider",
      cell: (n) => (
        <>
          <span className="font-medium">{n.name}</span>
          <span className="block font-mono text-xs text-muted-foreground">{n.id}/</span>
        </>
      ),
    },
    { head: "Base URL", className: "min-w-56", cell: (n) => <span className="font-mono text-xs break-all">{n.base_url}</span> },
    { head: "Format", cell: (n) => <Tag>{n.format}</Tag> },
    {
      head: <span className="sr-only">Actions</span>,
      end: true,
      cell: (n) =>
        admin && (
          <RowMenu label={`Actions for ${n.name}`}>
            <DropdownMenuItem onSelect={() => setOpen({ kind: "new", provider: n.id })}>Connect an account</DropdownMenuItem>
            <DropdownMenuItem
              variant="destructive"
              onSelect={() =>
                ask({
                  title: `Remove ${n.name}?`,
                  body: `Models under ${n.id}/ stop resolving. Accounts connected to it stay in the list but can't be used.`,
                  action: "Remove provider",
                  run: () => run.mutateAsync({ method: "DELETE", path: `/provider-nodes/${encodeURIComponent(n.id)}`, done: "Provider removed" }),
                })
              }
            >
              Remove
            </DropdownMenuItem>
          </RowMenu>
        ),
    },
  ];

  return (
    <>
      <PageHeader title="Providers" intro="Accounts the gateway sends requests to. Lower priority numbers are tried first.">
        {admin && (
          <>
            <Button variant="outline" onClick={() => setOpen({ kind: "chatgpt" })}>
              Sign in with ChatGPT
            </Button>
            <Button onClick={() => setOpen({ kind: "new" })}>
              <Plus />
              Connect account
            </Button>
          </>
        )}
      </PageHeader>
      <Tabs defaultValue="accounts" className="gap-4">
        <TabsList>
          <TabsTrigger value="accounts">Accounts</TabsTrigger>
          <TabsTrigger value="catalog">Catalog</TabsTrigger>
          <TabsTrigger value="custom">Custom</TabsTrigger>
        </TabsList>
        <TabsContent value="accounts">
          <QueryTable
            label="Provider accounts"
            query={connections}
            rows={connections.data}
            columns={accounts}
            rowKey={(c) => c.id}
            empty={<Empty title="No provider accounts">{admin ? "Connect one to start routing requests." : "An administrator has to connect one before requests can be routed."}</Empty>}
          />
        </TabsContent>
        <TabsContent value="catalog" className="grid gap-4">
          <div className="relative w-full sm:w-72">
            <Search aria-hidden className="absolute start-2.5 top-2.5 size-4 text-muted-foreground" />
            <Input aria-label="Search providers" placeholder="Search" value={search} onChange={(e) => setSearch(e.target.value)} className="ps-8.5" />
          </div>
          <QueryTable label="Provider catalog" query={catalog} rows={found} columns={catalogColumns} rowKey={(p) => p.id} empty={<Empty title="No provider matches that name" />} />
        </TabsContent>
        <TabsContent value="custom" className="grid gap-4">
          {admin && (
            <Button variant="outline" className="justify-self-start" onClick={() => setOpen({ kind: "node" })}>
              <Plus />
              Add custom provider
            </Button>
          )}
          <QueryTable
            label="Custom providers"
            query={nodes}
            rows={nodes.data}
            columns={nodeColumns}
            rowKey={(n) => n.id}
            empty={<Empty title="No custom providers">Add your own deployment, such as vLLM or an internal proxy, if it speaks one of the supported formats.</Empty>}
          />
        </TabsContent>
      </Tabs>
      {open?.kind === "new" && <NewConnection providers={providers} initial={open.provider} onChatGpt={() => setOpen({ kind: "chatgpt" })} onClose={() => setOpen(undefined)} />}
      {open?.kind === "chatgpt" && <ChatGptSignIn connection={open.connection} onClose={() => setOpen(undefined)} onConnected={test} />}
      {open?.kind === "edit" && <EditConnection connection={open.connection} onClose={() => setOpen(undefined)} />}
      {open?.kind === "node" && <NewNode onClose={() => setOpen(undefined)} />}
      {confirmation}
    </>
  );
}

/**
 * Signs in to a ChatGPT account. OpenAI sends the browser back to an address on the
 * user's own computer that the gateway can't see, so the user pastes that address here.
 */
function ChatGptSignIn({ connection, onClose, onConnected }: { connection?: Connection; onClose: () => void; onConnected: (id: string) => void }) {
  const send = useSend<{ id: string; name: string }>({ silent: true });
  const attempt = useQuery<{ url: string; flow: string }, ApiError>({
    queryKey: ["chatgpt-sign-in"],
    queryFn: () => gw("/connections/chatgpt/start", { method: "POST" }),
    staleTime: Infinity,
    gcTime: 0,
  });
  return (
    <FormDialog
      title={connection ? `Sign in again to ${connection.name}` : "Sign in with ChatGPT"}
      description="Uses the Codex access included in your ChatGPT plan. OpenAI intends it for its own apps, and may limit accounts used elsewhere."
      submit={connection ? "Update account" : "Connect"}
      onClose={onClose}
      onSubmit={async (f) => {
        if (!attempt.data) throw attempt.error ?? new Error("The sign-in page isn't ready yet. Try again in a moment.");
        const { id } = await send.mutateAsync({
          path: "/connections/chatgpt/finish",
          body: { flow: attempt.data.flow, callback: f.get("callback"), name: f.get("name") ?? "", connection_id: connection?.id },
          done: connection ? "Account updated" : "Account connected",
        });
        onConnected(id);
      }}
    >
      <ol className="grid gap-5">
        <li className="grid justify-items-start gap-2">
          <p>1. Sign in to ChatGPT in a new tab.</p>
          {attempt.data ? (
            <Button asChild variant="outline">
              <a href={attempt.data.url} target="_blank" rel="noopener noreferrer">
                <ExternalLink />
                Open sign-in page
              </a>
            </Button>
          ) : (
            <Button type="button" variant="outline" disabled={!attempt.error} onClick={() => attempt.refetch()}>
              {attempt.error ? "Try again" : "Preparing…"}
            </Button>
          )}
          {attempt.error && <FormError>{attempt.error.message}</FormError>}
        </li>
        <li className="grid gap-3">
          <p className="text-pretty">2. You end up on a page that doesn&apos;t load. That&apos;s expected. Copy its full address and paste it here.</p>
          <AreaField label="Address from the browser" name="callback" rows={3} required autoComplete="off" placeholder="http://localhost:1455/auth/callback?code=…" />
        </li>
      </ol>
      {!connection && <TextField label="Account name" name="name" hint="Leave empty to use the account's email." />}
    </FormDialog>
  );
}

function NewConnection({ providers, initial = "", onChatGpt, onClose }: { providers: Provider[]; initial?: string; onChatGpt: () => void; onClose: () => void }) {
  const send = useSend({ silent: true });
  const [auth, setAuth] = useState("apikey");
  const usable = providers.filter((p) => p.supported).sort((a, b) => a.name.localeCompare(b.name));
  return (
    <FormDialog
      title="Connect account"
      description="Credentials are encrypted before they are stored and can't be read back."
      submit="Connect"
      onClose={onClose}
      onSubmit={(f) => {
        const expires = String(f.get("token_expires_at") ?? "");
        return send.mutateAsync({
          path: "/connections",
          done: "Account connected",
          body: {
            ...Object.fromEntries([...f].filter(([k, v]) => v !== "" && !["extra_headers", "priority", "token_expires_at"].includes(k))),
            priority: Number(f.get("priority")),
            token_expires_at: expires ? new Date(expires).toISOString() : null,
            extra_headers: headerLines(String(f.get("extra_headers"))),
          },
        });
      }}
    >
      <div className="grid gap-5 sm:grid-cols-2">
        <SelectField label="Provider" name="provider_id" defaultValue={initial} required onChange={(e) => e.target.value === CHATGPT && onChatGpt()}>
          <option value="" disabled>
            Choose a provider
          </option>
          {usable.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
            </option>
          ))}
        </SelectField>
        <TextField label="Account name" name="name" placeholder="Production" required />
        <SelectField label="Sign-in method" name="auth_type" value={auth} onChange={(e) => setAuth(e.target.value)}>
          <option value="apikey">API key</option>
          <option value="oauth">OAuth token</option>
          <option value="none">None</option>
        </SelectField>
        <TextField label="Priority" name="priority" type="number" defaultValue={100} required />
      </div>
      {auth !== "none" && <TextField label={auth === "oauth" ? "Access token" : "API key"} name="api_key" type="password" autoComplete="off" required />}
      {auth === "oauth" && (
        <div className="grid gap-5 sm:grid-cols-2">
          <TextField label="Refresh token" name="refresh_token" type="password" autoComplete="off" />
          <TextField label="Access token expires" name="token_expires_at" type="datetime-local" />
          <TextField label="Token URL" name="oauth_token_url" type="url" />
          <TextField label="Client ID" name="oauth_client_id" autoComplete="off" />
        </div>
      )}
      <Advanced />
    </FormDialog>
  );
}

function Advanced({ connection }: { connection?: Connection }) {
  return (
    <details className="group">
      <summary className="w-fit cursor-pointer rounded-sm text-muted-foreground outline-none hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50">Network options</summary>
      <div className="mt-4 grid gap-5">
        <TextField label="Base URL" name="base_url_override" type="url" defaultValue={connection?.base_url_override ?? ""} hint="Leave empty to use the provider's own address." />
        <TextField label="Outbound proxy" name="proxy_url" defaultValue={connection?.proxy_url ?? ""} placeholder="socks5://10.0.0.4:1080" />
        {!connection && <AreaField label="Extra headers" name="extra_headers" rows={3} placeholder="X-Team: platform" hint="One per line, as Name: value." />}
      </div>
    </details>
  );
}

function EditConnection({ connection: c, onClose }: { connection: Connection; onClose: () => void }) {
  const send = useSend({ silent: true });
  return (
    <FormDialog
      title={`Edit ${c.name}`}
      submit="Save"
      onClose={onClose}
      onSubmit={(f) =>
        send.mutateAsync({
          method: "PATCH",
          path: `/connections/${c.id}`,
          done: "Account saved",
          body: { name: f.get("name"), priority: Number(f.get("priority")), api_key: f.get("api_key") || undefined, base_url_override: f.get("base_url_override"), proxy_url: f.get("proxy_url") },
        })
      }
    >
      <div className="grid gap-5 sm:grid-cols-2">
        <TextField label="Account name" name="name" defaultValue={c.name} required />
        <TextField label="Priority" name="priority" type="number" defaultValue={c.priority} required />
      </div>
      {c.auth_type !== "none" && <TextField label={c.auth_type === "oauth" ? "New access token" : "New API key"} name="api_key" type="password" autoComplete="off" hint="Leave empty to keep the current one." />}
      <Advanced connection={c} />
    </FormDialog>
  );
}

function NewNode({ onClose }: { onClose: () => void }) {
  const send = useSend({ silent: true });
  return (
    <FormDialog
      title="Add custom provider"
      description="After adding it, connect an account and add its models."
      submit="Add provider"
      onClose={onClose}
      onSubmit={(f) =>
        send.mutateAsync({
          path: "/provider-nodes",
          done: "Provider added",
          body: { id: f.get("id"), name: f.get("name"), format: f.get("format"), base_url: f.get("base_url"), headers: headerLines(String(f.get("headers"))) },
        })
      }
    >
      <div className="grid gap-5 sm:grid-cols-2">
        <TextField label="Name" name="name" placeholder="Internal vLLM" required />
        <TextField label="Prefix" name="id" placeholder="vllm" pattern="[^/\s]+" required hint="Models are called as prefix/model." />
      </div>
      <TextField label="Base URL" name="base_url" type="url" placeholder="https://llm.internal/v1" required />
      <SelectField label="Format" name="format" defaultValue="openai">
        <option value="openai">OpenAI chat completions</option>
        <option value="openai-responses">OpenAI responses</option>
        <option value="claude">Anthropic messages</option>
        <option value="gemini">Gemini</option>
        <option value="ollama">Ollama</option>
      </SelectField>
      <AreaField label="Headers" name="headers" rows={3} placeholder="X-Team: platform" hint="Sent with every request. One per line, as Name: value." />
    </FormDialog>
  );
}
