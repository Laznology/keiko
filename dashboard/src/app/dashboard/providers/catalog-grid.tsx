"use client";

import { cn } from "cn";
import { Search } from "lucide-react";
import { useDeferredValue, useState } from "react";
import { Empty, LoadError, Loading, Panel, State, Tag } from "@/components/data";
import { SelectInput } from "@/components/form";
import { ProviderIcon } from "@/components/provider-icon";
import { Segmented } from "@/components/segmented";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { useConfirm } from "@/components/use-confirm";
import type { ApiError } from "@/lib/api";
import { useSend } from "@/lib/api";
import type { Provider } from "@/lib/types";

/** Names for the catalog's service kinds, in the order they are offered as a filter. */
export const SERVICE_KINDS: Record<string, string> = {
  llm: "Chat",
  embedding: "Embedding",
  image: "Image",
  tts: "Speech",
  stt: "Transcription",
  video: "Video",
  systemone: "System One",
};

const ACCESS: Record<string, string> = { apikey: "API key", oauth: "Sign-in", freeTier: "Free tier", free: "Free", webCookie: "Browser session" };

const views = [
  ["all", "All"],
  ["connected", "Connected"],
  ["off", "Turned off"],
] as const;
type View = (typeof views)[number][0];

const connected = (p: Provider) => p.connection_count > 0 || (p.custom && p.auth_type === "none");

type Props = {
  query: { isPending: boolean; error: ApiError | null; refetch: () => unknown };
  providers: Provider[];
  onConnect: (p: Provider) => void;
};

/**
 * Every provider in the catalog as a card with its logo, what it offers and an on/off switch.
 * Connected providers come first, so the ones in use are found without searching.
 */
export function CatalogGrid({ query, providers, onConnect }: Props) {
  const { can } = useSession();
  const admin = can("admin");
  const [view, setView] = useState<View>("all");
  const [kind, setKind] = useState("");
  const [access, setAccess] = useState("");
  const [text, setText] = useState("");
  const needle = useDeferredValue(text.trim().toLowerCase());
  const [confirmation, ask] = useConfirm();
  const send = useSend();

  const shown = providers
    .filter((p) => (view === "connected" ? connected(p) : view === "off" ? !p.enabled : true))
    .filter((p) => !kind || p.service_kinds.includes(kind))
    .filter((p) => !access || p.category === access)
    .filter((p) => !needle || p.name.toLowerCase().includes(needle) || p.id.includes(needle) || (p.alias ?? "").includes(needle))
    .sort((a, b) => Number(connected(b)) - Number(connected(a)) || Number(b.supported) - Number(a.supported) || a.name.localeCompare(b.name));
  const groups = view === "all" && !needle ? [["Connected", shown.filter(connected)], ["Available", shown.filter((p) => !connected(p))]] : [["", shown]];

  const toggle = (p: Provider, enabled: boolean) => {
    const run = () => send.mutateAsync({ method: "PUT", path: `/catalog/providers/${encodeURIComponent(p.id)}/state`, body: { enabled }, done: enabled ? `${p.name} turned on` : `${p.name} turned off` });
    if (enabled || p.connection_count === 0) return void run().catch(() => {});
    ask({
      title: `Turn off ${p.name}?`,
      body: `Its models leave every model list, and requests to them are refused, also inside combos and fallbacks. The ${p.connection_count === 1 ? "account stays" : `${p.connection_count} accounts stay`} connected, so turning it back on restores everything.`,
      action: "Turn off",
      run,
    });
  };

  const kinds = Object.entries(SERVICE_KINDS).filter(([k]) => providers.some((p) => p.service_kinds.includes(k)));
  const accesses = Object.entries(ACCESS).filter(([k]) => providers.some((p) => p.category === k));

  return (
    <div className="grid gap-4">
      <div className="flex flex-wrap items-center gap-3">
        <div className="relative w-full sm:w-64">
          <Search aria-hidden className="absolute start-2.5 top-2.5 size-4 text-muted-foreground" />
          <Input aria-label="Search providers" placeholder="Search providers" value={text} onChange={(e) => setText(e.target.value)} className="ps-8.5" />
        </div>
        <Segmented label="Show" value={view} options={views} onChange={setView} />
        <SelectInput aria-label="Offers" value={kind} onChange={(e) => setKind(e.target.value)} className="w-40">
          <option value="">Everything</option>
          {kinds.map(([k, label]) => (
            <option key={k} value={k}>
              {label}
            </option>
          ))}
        </SelectInput>
        <SelectInput aria-label="Access" value={access} onChange={(e) => setAccess(e.target.value)} className="w-40">
          <option value="">Any access</option>
          {accesses.map(([k, label]) => (
            <option key={k} value={k}>
              {label}
            </option>
          ))}
        </SelectInput>
        <p role="status" className="text-muted-foreground sm:ms-auto">
          {shown.length === providers.length ? `${providers.length} providers` : `${shown.length} of ${providers.length} providers`}
        </p>
      </div>
      {query.error && !providers.length ? (
        <Panel>
          <LoadError error={query.error} retry={() => query.refetch()} />
        </Panel>
      ) : query.isPending ? (
        <Panel>
          <Loading rows={6} />
        </Panel>
      ) : !shown.length ? (
        <Panel>
          <Empty title={view === "off" && !needle ? "Every provider is on" : "No provider matches"}>{view === "off" && !needle ? "Providers you turn off are listed here." : "Try another name or clear the filters."}</Empty>
        </Panel>
      ) : (
        groups.map(
          ([title, list]) =>
            (list as Provider[]).length > 0 && (
              <section key={title as string} aria-label={(title as string) || "Providers"} className="grid gap-3">
                {title && (
                  <h2 className="text-xs text-muted-foreground">
                    {title as string} <span className="tabular-nums">{(list as Provider[]).length}</span>
                  </h2>
                )}
                <ul className="grid grid-cols-[repeat(auto-fill,minmax(17rem,1fr))] gap-3">
                  {(list as Provider[]).map((p) => (
                    <li key={p.id}>
                      <ProviderCard provider={p} admin={admin} onToggle={(on) => toggle(p, on)} onConnect={() => onConnect(p)} />
                    </li>
                  ))}
                </ul>
              </section>
            ),
        )
      )}
      {confirmation}
    </div>
  );
}

function ProviderCard({ provider: p, admin, onToggle, onConnect }: { provider: Provider; admin: boolean; onToggle: (on: boolean) => void; onConnect: () => void }) {
  const isConnected = connected(p);
  const offers = p.service_kinds.map((k) => SERVICE_KINDS[k]).filter(Boolean);
  return (
    <article className={cn("grid h-full grid-cols-[minmax(0,1fr)] grid-rows-[auto_1fr_auto] gap-3 rounded-lg border bg-card p-4 transition-colors", p.enabled ? "hover:border-input" : "bg-card/50")}>
      <header className="flex items-start gap-3">
        <ProviderIcon id={p.id} name={p.name} className={cn(!p.enabled && "opacity-50 grayscale")} />
        <div className="min-w-0 flex-1">
          <h3 className={cn("truncate font-medium", !p.enabled && "text-muted-foreground")}>{p.name}</h3>
          <p className="truncate font-mono text-xs text-muted-foreground">{p.alias ?? p.id}/</p>
        </div>
        {admin && <Switch aria-label={`${p.name} on`} checked={p.enabled} onCheckedChange={onToggle} />}
      </header>
      <div className="flex flex-wrap content-start gap-1.5">
        {offers.slice(0, 4).map((o) => (
          <Tag key={o}>{o}</Tag>
        ))}
        {offers.length > 4 && <Tag>+{offers.length - 4}</Tag>}
        {p.has_free && <Tag>Free tier</Tag>}
        <Tag>{p.model_count === 1 ? "1 model" : `${p.model_count} models`}</Tag>
      </div>
      <footer className="flex min-h-8 items-center justify-between gap-3 border-t pt-3 text-xs">
        {!p.enabled ? (
          <State tone="off">Off, hidden from model lists</State>
        ) : isConnected ? (
          <State>{p.connection_count > 0 ? `${p.connection_count} ${p.connection_count === 1 ? "account" : "accounts"}` : "Ready"}</State>
        ) : !p.supported ? (
          <State tone="off">Not supported yet</State>
        ) : (
          <State tone="off">Not connected</State>
        )}
        {admin && p.supported && p.enabled && (
          <Button variant={isConnected ? "ghost" : "outline"} size="sm" aria-label={`${isConnected ? "Add an account to" : "Connect"} ${p.name}`} onClick={onConnect}>
            {isConnected ? "Add account" : "Connect"}
          </Button>
        )}
      </footer>
    </article>
  );
}
