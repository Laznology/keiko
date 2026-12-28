"use client";

import { Plus, Search } from "lucide-react";
import { useDeferredValue, useState } from "react";
import { CustomProviderImport } from "@/components/custom-provider-import";
import { type Column, Empty, PageHeader, QueryTable, RowMenu, Tag } from "@/components/data";
import { FormDialog, SelectField, SelectInput, TextField } from "@/components/form";
import { Context, Modalities, Reasoning } from "@/components/model-meta";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { useConfirm } from "@/components/use-confirm";
import { gw, qs, useGet, useSend } from "@/lib/api";
import { full } from "@/lib/format";
import type { MetaSource, Model, PriceOverride, Provider } from "@/lib/types";

const PAGE = 100;
const kinds = [["llm", "Chat"], ["embedding", "Embedding"], ["image", "Image"], ["tts", "Speech"], ["stt", "Transcription"], ["video", "Video"], ["systemone", "System One"]] as const;
const price = (n: number | undefined) => (n === undefined ? <span className="text-muted-foreground">Unknown</span> : `$${n.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 3 })}`);

export function Models() {
  const { can } = useSession();
  const admin = can("admin");
  const [filter, setFilter] = useState({ text: "", provider: "", kind: "", connected: true });
  const [offset, setOffset] = useState(0);
  const [open, setOpen] = useState<{ kind: "price"; model: Model } | { kind: "custom" | "import" }>();
  const [confirmation, ask] = useConfirm();
  const q = useDeferredValue(filter.text);
  const models = useGet<{ total: number; models: Model[]; meta_source?: MetaSource }>(`/catalog/models${qs({ q, provider: filter.provider, kind: filter.kind, connected: filter.connected || undefined, limit: PAGE, offset })}`);
  const catalog = useGet<{ providers: Provider[] }>("/catalog/providers");
  const overrides = useGet<PriceOverride[]>("/pricing");
  const send = useSend();
  const run = useSend({ silent: true });
  const change = (patch: Partial<typeof filter>) => {
    setFilter({ ...filter, ...patch });
    setOffset(0);
  };
  const custom = (m: Model) => overrides.data?.find((o) => o.provider_id === m.provider && o.model_id === m.model);
  const itemPath = (m: Model) => `${encodeURIComponent(m.provider)}/${encodeURIComponent(m.model)}`;

  /** The gateway replaces the whole list, so it is read fresh right before writing. */
  const setEnabled = async (m: Model, enabled: boolean) => {
    const key = `${m.provider}/${m.model}`;
    const list = (await gw<string[]>("/disabled-models")).filter((x) => x !== key);
    send.mutate({ method: "PUT", path: "/disabled-models", body: enabled ? list : [...list, key] });
  };

  const columns: Column<Model>[] = [
    {
      head: "Model",
      className: "min-w-60",
      cell: (m) => (
        <>
          <span className="font-medium">{m.name}</span>
          {m.custom && <Tag className="ms-2">Custom</Tag>}
          <span className="block font-mono text-xs break-all text-muted-foreground">{m.id}</span>
        </>
      ),
    },
    { head: "Provider", cell: (m) => m.provider_name },
    { head: "Type", cell: (m) => kinds.find(([k]) => k === m.kind)?.[1] ?? m.kind },
    { head: "Input limit", end: true, cell: (m) => <Context value={m.context_window} meta={m.meta} /> },
    { head: "In → out", cell: (m) => <Modalities meta={m.meta} /> },
    { head: "Reasoning", cell: (m) => <Reasoning meta={m.meta} /> },
    { head: "Input / 1M", end: true, cell: (m) => price(m.pricing?.input) },
    { head: "Output / 1M", end: true, cell: (m) => price(m.pricing?.output) },
    { head: "Cached / 1M", end: true, cell: (m) => price(m.pricing?.cached) },
    ...(admin
      ? [
          { head: "On", cell: (m: Model) => <Switch aria-label={`Allow ${m.name}`} checked={!m.disabled} onCheckedChange={(v) => setEnabled(m, v)} /> },
          {
            head: <span className="sr-only">Actions</span>,
            end: true,
            cell: (m: Model) => (
              <RowMenu label={`Actions for ${m.name}`}>
                <DropdownMenuItem onSelect={() => setOpen({ kind: "price", model: m })}>Set price</DropdownMenuItem>
                {custom(m) && <DropdownMenuItem onSelect={() => send.mutate({ method: "DELETE", path: `/pricing/${itemPath(m)}`, done: "Price reset" })}>Use catalog price</DropdownMenuItem>}
                {m.custom && (
                  <DropdownMenuItem
                    variant="destructive"
                    onSelect={() => ask({ title: `Remove ${m.name}?`, body: "Requests that name this model stop resolving.", action: "Remove model", run: () => run.mutateAsync({ method: "DELETE", path: `/custom-models/${itemPath(m)}`, done: "Model removed" }) })}
                  >
                    Remove
                  </DropdownMenuItem>
                )}
              </RowMenu>
            ),
          },
        ]
      : []),
  ];

  const total = models.data?.total ?? 0;
  return (
    <>
      <PageHeader title="Models" intro="What clients can ask for. Prices are in US dollars and set the cost of each request.">
        {admin && (
          <>
            <Button variant="outline" onClick={() => setOpen({ kind: "custom" })}>
              <Plus />
              Add model
            </Button>
            <Button onClick={() => setOpen({ kind: "import" })}>Import models</Button>
          </>
        )}
      </PageHeader>
      <div className="mb-4 flex flex-wrap items-center gap-3">
        <div className="relative w-full sm:w-72">
          <Search aria-hidden className="absolute start-2.5 top-2.5 size-4 text-muted-foreground" />
          <Input aria-label="Search models" placeholder="Search" value={filter.text} onChange={(e) => change({ text: e.target.value })} className="ps-8.5" />
        </div>
        <SelectInput aria-label="Provider" value={filter.provider} onChange={(e) => change({ provider: e.target.value })} className="w-44">
          <option value="">Any provider</option>
          {catalog.data?.providers
            .filter((p) => !filter.connected || p.connection_count > 0)
            .map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
        </SelectInput>
        <SelectInput aria-label="Type" value={filter.kind} onChange={(e) => change({ kind: e.target.value })} className="w-36">
          <option value="">Any type</option>
          {kinds.map(([k, t]) => (
            <option key={k} value={k}>
              {t}
            </option>
          ))}
        </SelectInput>
        <label className="flex items-center gap-2">
          <Switch checked={filter.connected} onCheckedChange={(connected) => change({ connected, provider: "" })} />
          Connected providers only
        </label>
      </div>
      <QueryTable
        label="Models"
        query={models}
        rows={models.data?.models}
        columns={columns}
        rowKey={(m) => `${m.provider}/${m.model}`}
        empty={<Empty title="No models found">{filter.connected ? "Only models from connected providers are shown. Turn that filter off to browse the full catalog." : "Try a different search."}</Empty>}
      />
      {models.data?.meta_source && (
        <p className="mt-3 text-xs text-muted-foreground">
          Input limit is the most tokens a prompt can hold; the answer&apos;s limit is in its tooltip. Limits, input and output, and reasoning come from the most specific source first:{" "}
          <a href="https://github.com/openai/codex/blob/main/codex-rs/models-manager/models.json" target="_blank" rel="noreferrer" className="underline underline-offset-2 hover:text-foreground">
            OpenAI&apos;s Codex model list
          </a>{" "}
          for the ChatGPT sign-in, the provider&apos;s own entry in 9router, then{" "}
          <a href={models.data.meta_source.url} target="_blank" rel="noreferrer" className="underline underline-offset-2 hover:text-foreground">
            LiteLLM&apos;s model list
          </a>{" "}
          (synced {models.data.meta_source.synced_at}). ≈ marks the model maker&apos;s figure where the serving provider states none. Unknown means no source has a value.
        </p>
      )}
      {total > PAGE && (
        <div className="mt-4 flex items-center justify-end gap-3">
          <p className="text-muted-foreground">
            {full(offset + 1)}–{full(Math.min(offset + PAGE, total))} of {full(total)}
          </p>
          <Button variant="outline" size="sm" disabled={offset === 0} onClick={() => setOffset(offset - PAGE)}>
            Previous
          </Button>
          <Button variant="outline" size="sm" disabled={offset + PAGE >= total} onClick={() => setOffset(offset + PAGE)}>
            Next
          </Button>
        </div>
      )}
      {open?.kind === "price" && <PriceDialog model={open.model} onClose={() => setOpen(undefined)} />}
      {open?.kind === "custom" && <CustomModel providers={catalog.data?.providers ?? []} onClose={() => setOpen(undefined)} />}
      {open?.kind === "import" && <CustomProviderImport onClose={() => setOpen(undefined)} onImported={(provider) => change({ provider, text: "", kind: "" })} />}
      {confirmation}
    </>
  );
}

function PriceDialog({ model: m, onClose }: { model: Model; onClose: () => void }) {
  const send = useSend({ silent: true });
  const fields = [["input", "Input"], ["output", "Output"], ["cached", "Cached input"], ["cache_creation", "Cache write"], ["reasoning", "Reasoning"]] as const;
  return (
    <FormDialog
      title={`Price for ${m.name}`}
      description="US dollars per million tokens. Applies to new requests only."
      submit="Save price"
      onClose={onClose}
      onSubmit={(f) => send.mutateAsync({ path: "/pricing", done: "Price saved", body: { provider_id: m.provider, model_id: m.model, ...Object.fromEntries(fields.map(([k]) => [k, Number(f.get(k))])) } })}
    >
      <div className="grid gap-5 sm:grid-cols-2">
        {fields.map(([k, t]) => (
          <TextField key={k} label={t} name={k} type="number" min={0} step="any" defaultValue={m.pricing?.[k] ?? 0} required />
        ))}
      </div>
    </FormDialog>
  );
}

function CustomModel({ providers, onClose }: { providers: Provider[]; onClose: () => void }) {
  const send = useSend({ silent: true });
  const number = (v: FormDataEntryValue | null) => (v ? Number(v) : null);
  return (
    <FormDialog
      title="Add model"
      description="For a model the catalog doesn't list, or one on your own deployment."
      submit="Add model"
      onClose={onClose}
      onSubmit={(f) =>
        send.mutateAsync({
          path: "/custom-models",
          done: "Model added",
          body: {
            provider_id: f.get("provider_id"),
            model_id: String(f.get("model_id")).trim(),
            display_name: f.get("display_name"),
            kind: f.get("kind"),
            context_window: number(f.get("context_window")),
            input_price: number(f.get("input_price")),
            output_price: number(f.get("output_price")),
            cached_price: number(f.get("cached_price")),
          },
        })
      }
    >
      <div className="grid gap-5 sm:grid-cols-2">
        <SelectField label="Provider" name="provider_id" defaultValue="" required>
          <option value="" disabled>
            Choose a provider
          </option>
          {[...providers]
            .filter((p) => p.supported)
            .sort((a, b) => Number(b.custom) - Number(a.custom) || a.name.localeCompare(b.name))
            .map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
        </SelectField>
        <TextField label="Model ID" name="model_id" placeholder="llama-3.3-70b" required hint="Exactly as the provider expects it." />
        <TextField label="Display name" name="display_name" />
        <SelectField label="Type" name="kind" defaultValue="llm">
          {kinds.map(([k, t]) => (
            <option key={k} value={k}>
              {t}
            </option>
          ))}
        </SelectField>
        <TextField label="Context window" name="context_window" type="number" min={1} hint="In tokens." />
        <TextField label="Input price" name="input_price" type="number" min={0} step="any" hint="US dollars per million tokens." />
        <TextField label="Output price" name="output_price" type="number" min={0} step="any" />
        <TextField label="Cached input price" name="cached_price" type="number" min={0} step="any" />
      </div>
    </FormDialog>
  );
}
