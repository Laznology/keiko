"use client";

import { Plus, Trash2 } from "lucide-react";
import { useState } from "react";
import { Empty, LoadError, Loading, PageHeader, Panel, RowMenu, Tag } from "@/components/data";
import { AreaField, FormDialog, FormError, SelectField, SubmitButton, TextField, useSubmit } from "@/components/form";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { useConfirm } from "@/components/use-confirm";
import { useGet, useSend } from "@/lib/api";
import { list } from "@/lib/format";
import type { Combo, Strategy } from "@/lib/types";

const strategyText: Record<Strategy, [name: string, what: string]> = {
  fallback: ["Fallback", "Tries models in order until one answers."],
  "round-robin": ["Round robin", "Rotates the starting model between requests."],
  weighted: ["Weighted", "Picks the first model at random, by weight."],
  cheapest: ["Cheapest", "Starts with the lowest price."],
  "least-latency": ["Fastest", "Starts with the lowest recent latency."],
  smart: ["Smart", "A router model picks based on the prompt."],
  fusion: ["Fusion", "All models answer, then a judge model combines the results."],
};

export function Routing() {
  const { can } = useSession();
  const admin = can("admin");
  const combos = useGet<Combo[]>("/combos");
  const [open, setOpen] = useState<Combo | "new">();
  const [confirmation, ask] = useConfirm();
  const run = useSend({ silent: true });
  return (
    <>
      <PageHeader title="Routing" intro="A route is a name clients can use as a model. The gateway decides which real model answers.">
        {admin && (
          <Button onClick={() => setOpen("new")}>
            <Plus />
            New route
          </Button>
        )}
      </PageHeader>
      {combos.error ? (
        <Panel>
          <LoadError error={combos.error} retry={combos.refetch} />
        </Panel>
      ) : !combos.data ? (
        <Panel>
          <Loading />
        </Panel>
      ) : combos.data.length === 0 ? (
        <Panel>
          <Empty title="No routes yet">Create one to keep answering when a provider is down or over its limit.</Empty>
        </Panel>
      ) : (
        <ul className="grid gap-4 md:grid-cols-2 2xl:grid-cols-3">
          {combos.data.map((c) => (
            <li key={c.name} className="min-w-0 rounded-lg border bg-card p-4">
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <h2 className="font-medium break-all">{c.name}</h2>
                  <p className="mt-0.5 text-pretty text-muted-foreground">{strategyText[c.strategy][1]}</p>
                </div>
                {admin && (
                  <RowMenu label={`Actions for ${c.name}`}>
                    <DropdownMenuItem onSelect={() => setOpen(c)}>Edit</DropdownMenuItem>
                    <DropdownMenuItem
                      variant="destructive"
                      onSelect={() => ask({ title: `Delete ${c.name}?`, body: "Requests that use this name as their model start failing.", action: "Delete route", run: () => run.mutateAsync({ method: "DELETE", path: `/combos/${encodeURIComponent(c.name)}`, done: "Route deleted" }) })}
                    >
                      Delete
                    </DropdownMenuItem>
                  </RowMenu>
                )}
              </div>
              <ol className="mt-4 grid">
                {c.models.map((m, i) => (
                  <li key={m + i} className="grid grid-cols-[1.25rem_minmax(0,1fr)_auto] items-center gap-2.5">
                    <span aria-hidden className="relative grid h-8 place-items-center">
                      {i > 0 && <span className="absolute top-0 h-3 w-px bg-input" />}
                      {i < c.models.length - 1 && <span className="absolute bottom-0 h-3 w-px bg-input" />}
                      <span className={i === 0 ? "size-2 rounded-xs bg-signal-2" : "size-2 rounded-xs border border-muted-foreground"} />
                    </span>
                    <span className="font-mono text-xs break-all">{m}</span>
                    {c.strategy === "weighted" && <Tag>{c.config.weights?.[m] ?? 1}</Tag>}
                  </li>
                ))}
              </ol>
              {(c.config.router_model || c.config.judge_model) && (
                <p className="mt-3 text-xs break-all text-muted-foreground">
                  {c.strategy === "smart" ? "Router" : "Judge"}: <span className="font-mono">{c.config.router_model ?? c.config.judge_model}</span>
                </p>
              )}
            </li>
          ))}
        </ul>
      )}
      <Aliases admin={admin} />
      {open && <ComboDialog combo={open === "new" ? undefined : open} onClose={() => setOpen(undefined)} />}
      {confirmation}
    </>
  );
}

function ComboDialog({ combo, onClose }: { combo?: Combo; onClose: () => void }) {
  const send = useSend({ silent: true });
  const [strategy, setStrategy] = useState<Strategy>(combo?.strategy ?? "fallback");
  const lines = combo?.models.map((m) => (combo.strategy === "weighted" ? `${m} ${combo.config.weights?.[m] ?? 1}` : m)).join("\n");
  return (
    <FormDialog
      title={combo ? `Edit ${combo.name}` : "New route"}
      submit={combo ? "Save" : "Create route"}
      onClose={onClose}
      onSubmit={(f) => {
        const rows = list(String(f.get("models"))).map((l) => l.split(/\s+/));
        const config: Combo["config"] = {};
        if (strategy === "weighted") {
          config.weights = Object.fromEntries(
            rows.map(([m, w = "1"]) => {
              if (!(Number(w) >= 0)) throw new Error(`"${w}" is not a weight. Use a number after the model name.`);
              return [m, Number(w)];
            }),
          );
        }
        if (strategy === "smart") config.router_model = String(f.get("helper"));
        if (strategy === "fusion" && f.get("helper")) config.judge_model = String(f.get("helper"));
        return send.mutateAsync({ path: "/combos", done: combo ? "Route saved" : "Route created", body: { name: combo?.name ?? String(f.get("name")).trim(), strategy, models: rows.map(([m]) => m), config } });
      }}
    >
      {!combo && <TextField label="Name" name="name" placeholder="default-chat" pattern="[^/]+" required hint="Clients send this as the model. No slashes." />}
      <SelectField label="Strategy" value={strategy} onChange={(e) => setStrategy(e.target.value as Strategy)} hint={strategyText[strategy][1]}>
        {Object.entries(strategyText).map(([k, [name]]) => (
          <option key={k} value={k}>
            {name}
          </option>
        ))}
      </SelectField>
      <AreaField
        label="Models"
        name="models"
        rows={5}
        defaultValue={lines}
        placeholder={strategy === "weighted" ? "anthropic/claude-sonnet-4-6 3\nopenai/gpt-4o 1" : "anthropic/claude-sonnet-4-6\nopenai/gpt-4o"}
        required
        hint={strategy === "weighted" ? "One per line, followed by its weight." : "One per line, in order. Another route's name works too."}
      />
      {strategy === "smart" && <TextField label="Router model" name="helper" defaultValue={combo?.config.router_model} placeholder="openai/gpt-4o-mini" required hint="Reads the prompt and picks from the list." />}
      {strategy === "fusion" && <TextField label="Judge model" name="helper" defaultValue={combo?.config.judge_model} hint="Leave empty to use the first model that answers." />}
    </FormDialog>
  );
}

function Aliases({ admin }: { admin: boolean }) {
  const aliases = useGet<Record<string, string>>("/aliases");
  return (
    <section className="mt-10">
      <h2 className="font-medium">Aliases</h2>
      <p className="mt-1 mb-4 max-w-2xl text-pretty text-muted-foreground">Another name for one model. Useful when a client has a fixed model name you can&apos;t change.</p>
      <Panel>
        {aliases.error ? (
          <LoadError error={aliases.error} retry={aliases.refetch} />
        ) : aliases.data ? (
          <AliasForm key={JSON.stringify(aliases.data)} initial={aliases.data} admin={admin} />
        ) : (
          <Loading rows={2} />
        )}
      </Panel>
    </section>
  );
}

function AliasForm({ initial, admin }: { initial: Record<string, string>; admin: boolean }) {
  const send = useSend({ silent: true });
  const [rows, setRows] = useState(() => Object.entries(initial).sort().map(([alias, target], id) => ({ id, alias, target })));
  const [dirty, setDirty] = useState(false);
  const edit = (next: typeof rows) => {
    setRows(next);
    setDirty(true);
  };
  const form = useSubmit(async () => {
    const names = rows.map((r) => r.alias.trim());
    const twice = names.find((n, i) => names.indexOf(n) !== i);
    if (twice) throw new Error(`"${twice}" is listed twice.`);
    await send.mutateAsync({ method: "PUT", path: "/aliases", done: "Aliases saved", body: Object.fromEntries(rows.map((r) => [r.alias.trim(), r.target.trim()])) });
    setDirty(false);
  });
  if (!admin && rows.length === 0) return <Empty title="No aliases" />;
  return (
    <form onSubmit={form.onSubmit} className="grid gap-3 p-4">
      {rows.length === 0 && <p className="text-muted-foreground">No aliases yet.</p>}
      {rows.map((r, i) => (
        <div key={r.id} className="flex items-center gap-3">
          <Input aria-label={`Alias ${i + 1}`} placeholder="gpt-4" value={r.alias} disabled={!admin} required onChange={(e) => edit(rows.map((x) => (x === r ? { ...r, alias: e.target.value } : x)))} className="font-mono text-xs md:text-xs" />
          <span className="shrink-0 text-muted-foreground">uses</span>
          <Input aria-label={`Model for alias ${i + 1}`} placeholder="openai/gpt-4o" value={r.target} disabled={!admin} required onChange={(e) => edit(rows.map((x) => (x === r ? { ...r, target: e.target.value } : x)))} className="font-mono text-xs md:text-xs" />
          {admin && (
            <Button type="button" variant="ghost" size="icon" aria-label={`Remove alias ${r.alias || i + 1}`} onClick={() => edit(rows.filter((x) => x !== r))}>
              <Trash2 />
            </Button>
          )}
        </div>
      ))}
      <FormError>{form.error}</FormError>
      {admin && (
        <div className="flex gap-3">
          <Button type="button" variant="outline" size="sm" onClick={() => edit([...rows, { id: Math.max(-1, ...rows.map((r) => r.id)) + 1, alias: "", target: "" }])}>
            <Plus />
            Add alias
          </Button>
          {dirty && (
            <SubmitButton pending={form.pending} size="sm">
              Save aliases
            </SubmitButton>
          )}
        </div>
      )}
    </form>
  );
}
