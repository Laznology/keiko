"use client";

import { cn } from "cn";
import { ArrowUp, Download, Eraser, LoaderCircle, Square } from "lucide-react";
import Link from "next/link";
import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { Code, CopyButton, PageHeader, Panel, State } from "@/components/data";
import { FormError, SelectInput } from "@/components/form";
import { Segmented } from "@/components/segmented";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { qs, useGet } from "@/lib/api";
import { full, ms } from "@/lib/format";
import type { Combo, Model } from "@/lib/types";

const modes = [
  ["chat", "Chat"],
  ["image", "Image"],
  ["embedding", "Embedding"],
  ["speech", "Speech"],
  ["moderation", "Moderation"],
  ["systemone", "System One"],
] as const;
type Mode = (typeof modes)[number][0];

/** Catalog kind behind each mode, used to suggest models. Moderation models have no kind of their own. */
const KIND: Record<Mode, string | null> = { chat: "llm", image: "image", embedding: "embedding", speech: "tts", moderation: null, systemone: "systemone" };

/** What a finished call reports beside its result. */
type Meta = { status: number; ms: number; ttft?: number; provider?: string; model?: string; trace?: string; input?: number; output?: number; cached?: number };

type Turn = { role: "user" | "assistant"; content: string; meta?: Meta; error?: string };

/** Reads a gateway error body into one sentence. */
async function errorOf(res: Response) {
  const text = await res.text();
  try {
    const v = JSON.parse(text);
    return String(v?.error?.message ?? v?.message ?? text);
  } catch {
    return text || `Request failed (${res.status})`;
  }
}

/** Posts to the playground API through the dashboard proxy. A lost session sends the user to sign in. */
async function call(path: string, body: unknown, signal?: AbortSignal) {
  const res = await fetch(`/api/gw/playground/${path}`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body), signal });
  if (res.status === 401) location.assign(`/login?reason=expired&next=${encodeURIComponent(location.pathname)}`);
  return res;
}

const metaFrom = (res: Response, started: number): Meta => ({
  status: res.status,
  ms: performance.now() - started,
  provider: res.headers.get("x-keiko-provider") ?? undefined,
  model: res.headers.get("x-keiko-model") ?? undefined,
  trace: res.headers.get("x-keiko-trace-id") ?? undefined,
});

/** Yields each `data:` payload of a server-sent event stream. */
async function* events(res: Response) {
  const reader = res.body!.pipeThrough(new TextDecoderStream()).getReader();
  let buffer = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    buffer += value;
    let at: number;
    while ((at = buffer.indexOf("\n\n")) >= 0) {
      const block = buffer.slice(0, at);
      buffer = buffer.slice(at + 2);
      const data = block
        .split("\n")
        .filter((l) => l.startsWith("data:"))
        .map((l) => l.slice(5).trimStart())
        .join("\n");
      if (data && data !== "[DONE]") yield data;
    }
  }
}

/** Model suggestions for a mode: connected, enabled models of its kind, plus combos for chat. */
function useModels(mode: Mode) {
  const kind = KIND[mode];
  const models = useGet<{ models: Model[] }>(`/catalog/models${qs({ connected: true, kind: kind ?? undefined, limit: 2000 })}`, { enabled: kind !== null });
  const combos = useGet<Combo[]>("/combos", { enabled: mode === "chat" });
  return useMemo(() => {
    const usable = (kind === null ? [] : (models.data?.models ?? [])).filter((m) => m.provider_enabled && !m.disabled).map((m) => m.id);
    const named = mode === "chat" ? (combos.data ?? []).map((c) => c.name) : [];
    return [...named, ...usable];
  }, [models.data, combos.data, mode]);
}

export function Playground() {
  const { can } = useSession();
  const [mode, setMode] = useState<Mode>("chat");
  const [models, setModels] = useState<Record<Mode, string>>({ chat: "", image: "", embedding: "", speech: "", moderation: "", systemone: "" });
  const suggestions = useModels(mode);
  const listId = useId();
  const model = models[mode];
  useEffect(() => {
    const first = suggestions[0];
    if (!model && first) setModels((m) => (m[mode] ? m : { ...m, [mode]: first }));
  }, [mode, model, suggestions]);

  if (!can("member")) {
    return (
      <>
        <PageHeader title="Playground" />
        <Panel>
          <p className="p-6 text-muted-foreground">Viewers can&apos;t send requests. Ask an administrator for the member role to use the playground.</p>
        </Panel>
      </>
    );
  }

  return (
    <>
      <PageHeader title="Playground" intro="Send real requests through the gateway with your session. They go through the same routing, fallback and budgets as API traffic, and show up under Requests." />
      <div className="mb-5 overflow-x-auto">
        <Segmented label="What to test" value={mode} options={modes} onChange={setMode} />
      </div>
      <div className="mb-5 grid max-w-xl gap-2">
        <Label htmlFor={`${listId}-model`}>Model</Label>
        <Input
          id={`${listId}-model`}
          list={listId}
          value={model}
          onChange={(e) => setModels((m) => ({ ...m, [mode]: e.target.value }))}
          placeholder={mode === "moderation" ? "openai/omni-moderation-latest" : "provider/model or a combo"}
          spellCheck={false}
          className="font-mono text-xs md:text-xs"
        />
        <datalist id={listId}>
          {suggestions.map((s) => (
            <option key={s} value={s} />
          ))}
        </datalist>
        <p className="text-xs text-muted-foreground">
          {suggestions.length ? `${suggestions.length} connected ${suggestions.length === 1 ? "model fits" : "models fit"} this test. Any other id is sent as typed.` : "No connected model of this kind yet. You can still type an id."}
        </p>
      </div>
      {mode === "chat" && <Chat model={model} />}
      {mode === "image" && <ImageTest model={model} />}
      {mode === "embedding" && <EmbeddingTest model={model} />}
      {mode === "speech" && <SpeechTest model={model} />}
      {mode === "moderation" && <ModerationTest model={model} />}
      {mode === "systemone" && <SystemOneTest model={model} />}
    </>
  );
}

function MetaLine({ meta }: { meta: Meta }) {
  const parts: ReactNode[] = [
    <State key="s" tone={meta.status < 300 ? "ok" : meta.status < 500 ? "warn" : "bad"}>
      {meta.status}
    </State>,
    <span key="t">{ms(meta.ms)}</span>,
  ];
  if (meta.ttft !== undefined) parts.push(<span key="f">first token {ms(meta.ttft)}</span>);
  if (meta.input !== undefined) parts.push(<span key="i">{full(meta.input)} in</span>);
  if (meta.output !== undefined) parts.push(<span key="o">{full(meta.output)} out</span>);
  if (meta.cached) parts.push(<span key="c">{full(meta.cached)} cached</span>);
  if (meta.provider) parts.push(<span key="p" className="font-mono">{`${meta.provider}/${meta.model ?? ""}`}</span>);
  return (
    <p className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
      {parts}
      {meta.trace && (
        <Link href={`/dashboard/requests?q=${encodeURIComponent(meta.trace)}`} className="underline-offset-2 hover:text-foreground hover:underline">
          Open in Requests
        </Link>
      )}
    </p>
  );
}

function Field({ label, hint, children, className }: { label: string; hint?: string; children: (id: string) => ReactNode; className?: string }) {
  const id = useId();
  return (
    <div className={cn("grid content-start gap-2", className)}>
      <Label htmlFor={id}>{label}</Label>
      {children(id)}
      {hint && <p className="text-xs text-pretty text-muted-foreground">{hint}</p>}
    </div>
  );
}

function RunButton({ pending, onStop, children }: { pending: boolean; onStop?: () => void; children: ReactNode }) {
  return pending && onStop ? (
    <Button type="button" variant="outline" onClick={onStop}>
      <Square />
      Stop
    </Button>
  ) : (
    <Button type="submit" disabled={pending}>
      {pending ? <LoaderCircle aria-hidden className="animate-spin" /> : <ArrowUp />}
      {children}
    </Button>
  );
}

/** Runs one request at a time and keeps its result, error and timing. */
function useRun<T>() {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string>();
  const [result, setResult] = useState<{ value: T; meta: Meta }>();
  const run = async (path: string, body: unknown, read: (res: Response) => Promise<T>) => {
    setPending(true);
    setError(undefined);
    const started = performance.now();
    try {
      const res = await call(path, body);
      if (!res.ok) {
        setResult(undefined);
        setError(await errorOf(res));
        return;
      }
      const value = await read(res);
      setResult({ value, meta: metaFrom(res, started) });
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setPending(false);
    }
  };
  return { pending, error, result, run };
}

function Chat({ model }: { model: string }) {
  const [format, setFormat] = useState<"openai" | "anthropic">("openai");
  const [system, setSystem] = useState("");
  const [temperature, setTemperature] = useState("");
  const [maxTokens, setMaxTokens] = useState("1024");
  const [stream, setStream] = useState(true);
  const [draft, setDraft] = useState("");
  const [turns, setTurns] = useState<Turn[]>([]);
  const [pending, setPending] = useState(false);
  const [raw, setRaw] = useState<{ request: unknown; response: string }>();
  const abort = useRef<AbortController | null>(null);
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => {
    end.current?.scrollIntoView({ block: "nearest" });
  }, [turns]);

  const send = async () => {
    const text = draft.trim();
    if (!text || !model || pending) return;
    const history = [...turns.filter((t) => !t.error), { role: "user" as const, content: text }];
    setTurns([...history, { role: "assistant", content: "" }]);
    setDraft("");
    setPending(true);
    const messages = history.map(({ role, content }) => ({ role, content }));
    const temp = temperature === "" ? undefined : Number(temperature);
    const max = maxTokens === "" ? undefined : Number(maxTokens);
    const body =
      format === "openai"
        ? { model, stream, messages: system ? [{ role: "system", content: system }, ...messages] : messages, temperature: temp, max_tokens: max, ...(stream && { stream_options: { include_usage: true } }) }
        : { model, stream, messages, system: system || undefined, temperature: temp, max_tokens: max ?? 1024 };
    const update = (patch: Partial<Turn>) => setTurns((t) => [...t.slice(0, -1), { ...t[t.length - 1], role: "assistant", content: "", ...patch } as Turn]);
    const controller = new AbortController();
    abort.current = controller;
    const started = performance.now();
    let content = "";
    let rawOut = "";
    try {
      const res = await call(format === "openai" ? "chat/completions" : "messages", body, controller.signal);
      const meta = metaFrom(res, started);
      if (!res.ok) {
        const message = await errorOf(res);
        rawOut = message;
        update({ error: message, meta: { ...meta, ms: performance.now() - started } });
        return;
      }
      if (stream) {
        for await (const data of events(res)) {
          rawOut += `data: ${data}\n\n`;
          const v = JSON.parse(data);
          meta.ttft ??= performance.now() - started;
          if (format === "openai") {
            content += v.choices?.[0]?.delta?.content ?? "";
            if (v.usage) Object.assign(meta, { input: v.usage.prompt_tokens, output: v.usage.completion_tokens, cached: v.usage.prompt_tokens_details?.cached_tokens });
          } else {
            if (v.type === "content_block_delta") content += v.delta?.text ?? "";
            if (v.type === "message_start") Object.assign(meta, { input: v.message?.usage?.input_tokens, cached: v.message?.usage?.cache_read_input_tokens });
            if (v.type === "message_delta") meta.output = v.usage?.output_tokens;
          }
          update({ content, meta: { ...meta, ms: performance.now() - started } });
        }
      } else {
        rawOut = await res.text();
        const v = JSON.parse(rawOut);
        content = format === "openai" ? (v.choices?.[0]?.message?.content ?? "") : (v.content ?? []).map((b: { text?: string }) => b.text ?? "").join("");
        const u = v.usage ?? {};
        Object.assign(meta, format === "openai" ? { input: u.prompt_tokens, output: u.completion_tokens, cached: u.prompt_tokens_details?.cached_tokens } : { input: u.input_tokens, output: u.output_tokens, cached: u.cache_read_input_tokens });
      }
      update({ content, meta: { ...meta, ms: performance.now() - started } });
    } catch (e) {
      const stopped = e instanceof DOMException && e.name === "AbortError";
      update({ content, error: stopped ? undefined : e instanceof Error ? e.message : String(e), meta: { status: 499, ms: performance.now() - started } });
    } finally {
      setRaw({ request: body, response: rawOut });
      setPending(false);
      abort.current = null;
    }
  };

  return (
    <div className="grid gap-5 lg:grid-cols-[18rem_minmax(0,1fr)]">
      <Panel className="grid content-start gap-5 self-start p-4">
        <Field label="API format" hint="Which compatible endpoint to call. Both reach any provider.">
          {() => (
            <Segmented
              label="API format"
              value={format}
              options={[
                ["openai", "OpenAI"],
                ["anthropic", "Anthropic"],
              ]}
              onChange={setFormat}
            />
          )}
        </Field>
        <Field label="System prompt">{(id) => <Textarea id={id} rows={5} className="min-h-28" value={system} onChange={(e) => setSystem(e.target.value)} placeholder="You are a helpful assistant." />}</Field>
        <div className="grid grid-cols-2 gap-3">
          <Field label="Temperature">{(id) => <Input id={id} type="number" min={0} max={2} step={0.1} value={temperature} onChange={(e) => setTemperature(e.target.value)} placeholder="Default" />}</Field>
          <Field label="Max tokens">{(id) => <Input id={id} type="number" min={1} value={maxTokens} onChange={(e) => setMaxTokens(e.target.value)} />}</Field>
        </div>
        <div className="flex items-center justify-between gap-3">
          <Label htmlFor="pg-stream">Stream the answer</Label>
          <Switch id="pg-stream" checked={stream} onCheckedChange={setStream} />
        </div>
        <Button type="button" variant="outline" disabled={pending || !turns.length} onClick={() => (setTurns([]), setRaw(undefined))}>
          <Eraser />
          Clear conversation
        </Button>
      </Panel>
      <div className="grid min-w-0 content-start gap-4">
        <Panel className="min-h-80">
          <ol aria-label="Conversation" aria-live="polite" className="grid gap-5 p-4">
            {!turns.length && <li className="py-16 text-center text-muted-foreground">Send a message to start.</li>}
            {turns.map((t, i) => (
              <li key={i} className={cn("grid gap-1.5", t.role === "user" && "justify-items-end")}>
                <span className="text-xs text-muted-foreground">{t.role === "user" ? "You" : "Model"}</span>
                <div className={cn("max-w-[min(48rem,100%)] rounded-lg px-3 py-2 break-words whitespace-pre-wrap", t.role === "user" ? "bg-accent" : "border bg-background")}>
                  {t.content || (pending && i === turns.length - 1 && !t.error ? <LoaderCircle aria-label="Waiting for the model" className="size-4 animate-spin text-muted-foreground" /> : !t.error && <span className="text-muted-foreground">Empty answer</span>)}
                  {t.error && <FormError>{t.error}</FormError>}
                </div>
                {t.meta && <MetaLine meta={t.meta} />}
              </li>
            ))}
          </ol>
          <div ref={end} />
        </Panel>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void send();
          }}
          className="grid gap-2"
        >
          <Label htmlFor="pg-message" className="sr-only">
            Message
          </Label>
          <Textarea
            id="pg-message"
            rows={3} className="min-h-20"
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                e.preventDefault();
                void send();
              }
            }}
            placeholder="Message"
          />
          <div className="flex items-center justify-between gap-3">
            <p className="text-xs text-muted-foreground">Ctrl or ⌘ + Enter sends.</p>
            <RunButton pending={pending} onStop={() => abort.current?.abort()}>
              Send
            </RunButton>
          </div>
        </form>
        {raw && <Raw request={raw.request} response={raw.response} />}
      </div>
    </div>
  );
}

function Raw({ request, response }: { request: unknown; response: string }) {
  return (
    <details className="group">
      <summary className="w-fit cursor-pointer rounded-sm text-muted-foreground outline-none hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50">Raw request and response</summary>
      <div className="mt-3 grid grid-cols-[minmax(0,1fr)] items-start gap-3 xl:grid-cols-2">
        {(
          [
            ["Request", JSON.stringify(request, null, 2)],
            ["Response", pretty(response)],
          ] as const
        ).map(([label, text]) => (
          <div key={label} className="grid min-w-0 gap-2">
            <div className="flex items-center justify-between gap-3">
              <h3 className="text-xs text-muted-foreground">{label}</h3>
              <CopyButton text={text} label={`Copy ${label.toLowerCase()}`} />
            </div>
            <Code text={text} className="bg-card" />
          </div>
        ))}
      </div>
    </details>
  );
}

function pretty(text: string) {
  try {
    return JSON.stringify(JSON.parse(text), null, 2);
  } catch {
    return text;
  }
}

/** Shared layout: inputs on the left, the result on the right. */
function TestLayout({ form, children }: { form: ReactNode; children: ReactNode }) {
  return (
    <div className="grid gap-5 lg:grid-cols-[minmax(0,26rem)_minmax(0,1fr)]">
      <Panel className="self-start p-4">{form}</Panel>
      <div className="grid min-w-0 content-start gap-4">{children}</div>
    </div>
  );
}

function ResultPanel({ meta, error, pending, empty, children }: { meta?: Meta; error?: string; pending: boolean; empty: string; children?: ReactNode }) {
  return (
    <Panel>
      <div aria-live="polite" className="grid min-h-64 content-start gap-4 p-4">
        {error ? <FormError>{error}</FormError> : pending ? <LoaderCircle aria-label="Waiting for the model" className="size-5 animate-spin text-muted-foreground" /> : children ?? <p className="py-16 text-center text-muted-foreground">{empty}</p>}
        {meta && !error && <MetaLine meta={meta} />}
      </div>
    </Panel>
  );
}

type Image = { url?: string; b64_json?: string; revised_prompt?: string };

function ImageTest({ model }: { model: string }) {
  const [prompt, setPrompt] = useState("");
  const [size, setSize] = useState("1024x1024");
  const [n, setN] = useState("1");
  const { pending, error, result, run } = useRun<{ data?: Image[] }>();
  const images = result?.value.data ?? [];
  return (
    <TestLayout
      form={
        <form
          className="grid gap-5"
          onSubmit={(e) => {
            e.preventDefault();
            void run("images/generations", { model, prompt, size, n: Number(n) }, (r) => r.json());
          }}
        >
          <Field label="Prompt">{(id) => <Textarea id={id} rows={6} className="min-h-32" required value={prompt} onChange={(e) => setPrompt(e.target.value)} placeholder="A lighthouse at dawn, watercolor" />}</Field>
          <div className="grid grid-cols-2 gap-3">
            <Field label="Size">
              {(id) => (
                <SelectInput id={id} value={size} onChange={(e) => setSize(e.target.value)}>
                  {["256x256", "512x512", "1024x1024", "1024x1536", "1536x1024", "1792x1024", "1024x1792"].map((s) => (
                    <option key={s}>{s}</option>
                  ))}
                </SelectInput>
              )}
            </Field>
            <Field label="Images">{(id) => <Input id={id} type="number" min={1} max={4} value={n} onChange={(e) => setN(e.target.value)} />}</Field>
          </div>
          <div>
            <RunButton pending={pending}>Generate</RunButton>
          </div>
        </form>
      }
    >
      <ResultPanel meta={result?.meta} error={error} pending={pending} empty="Generated images appear here.">
        {result && (
          <ul className="grid gap-4 sm:grid-cols-2">
            {images.map((img, i) => {
              const src = img.b64_json ? `data:image/png;base64,${img.b64_json}` : img.url;
              return (
                <li key={i} className="grid gap-2">
                  {src ? <img src={src} alt={img.revised_prompt ?? prompt} className="w-full rounded-md border bg-background" /> : <span className="text-muted-foreground">No image in the answer</span>}
                  {src && (
                    <a href={src} download={`image-${i + 1}.png`} target="_blank" rel="noopener noreferrer" className="inline-flex w-fit items-center gap-1.5 text-xs text-muted-foreground hover:text-foreground">
                      <Download aria-hidden className="size-3.5" />
                      Download
                    </a>
                  )}
                </li>
              );
            })}
            {!images.length && <li className="text-muted-foreground">The answer held no images.</li>}
          </ul>
        )}
      </ResultPanel>
    </TestLayout>
  );
}

function cosine(a: number[], b: number[]) {
  let dot = 0;
  let na = 0;
  let nb = 0;
  for (let i = 0; i < Math.min(a.length, b.length); i++) {
    dot += a[i]! * b[i]!;
    na += a[i]! * a[i]!;
    nb += b[i]! * b[i]!;
  }
  return na && nb ? dot / Math.sqrt(na * nb) : 0;
}

function EmbeddingTest({ model }: { model: string }) {
  const [input, setInput] = useState("The cat sat on the mat.\nA kitten rested on the rug.\nInterest rates rose again.");
  const { pending, error, result, run } = useRun<{ texts: string[]; body: { data?: { embedding: number[] | string }[]; usage?: { prompt_tokens?: number } } }>();
  const texts = result?.value.texts ?? [];
  const vectors = (result?.value.body.data ?? []).map((d) => (Array.isArray(d.embedding) ? d.embedding : []));
  const meta = result && { ...result.meta, input: result.value.body.usage?.prompt_tokens };
  return (
    <TestLayout
      form={
        <form
          className="grid gap-5"
          onSubmit={(e) => {
            e.preventDefault();
            const lines = input.split("\n").map((l) => l.trim()).filter(Boolean);
            void run("embeddings", { model, input: lines }, async (r) => ({ texts: lines, body: await r.json() }));
          }}
        >
          <Field label="Texts" hint="One per line. With two or more, their similarity is compared.">
            {(id) => <Textarea id={id} rows={8} className="min-h-40" required value={input} onChange={(e) => setInput(e.target.value)} />}
          </Field>
          <div>
            <RunButton pending={pending}>Embed</RunButton>
          </div>
        </form>
      }
    >
      <ResultPanel meta={meta} error={error} pending={pending} empty="Vectors and their similarity appear here.">
        {result && (
          <>
            <p>
              {vectors.length} {vectors.length === 1 ? "vector" : "vectors"} with <span className="font-medium">{vectors[0]?.length ?? 0}</span> dimensions.
            </p>
            {vectors.length > 1 && (
              <div className="overflow-x-auto" role="region" aria-label="Cosine similarity" tabIndex={0}>
                <table className="border-collapse text-xs">
                  <caption className="pb-2 text-start text-muted-foreground">Cosine similarity</caption>
                  <thead>
                    <tr>
                      <th />
                      {texts.map((_, i) => (
                        <th key={i} scope="col" className="px-2 py-1 font-normal text-muted-foreground">
                          {i + 1}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {vectors.map((a, i) => (
                      <tr key={i}>
                        <th scope="row" className="max-w-56 truncate px-2 py-1 text-start font-normal text-muted-foreground" title={texts[i]}>
                          {i + 1}. {texts[i]}
                        </th>
                        {vectors.map((b, j) => (
                          <td key={j} className={cn("px-2 py-1 text-end font-mono", i !== j && cosine(a, b) > 0.8 && "font-medium text-foreground")}>
                            {cosine(a, b).toFixed(3)}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
            <Code text={vectors.map((v, i) => `${i + 1}: [${v.slice(0, 8).map((x) => x.toFixed(4)).join(", ")}${v.length > 8 ? ", …" : ""}]`).join("\n")} />
          </>
        )}
      </ResultPanel>
    </TestLayout>
  );
}

function SpeechTest({ model }: { model: string }) {
  const [input, setInput] = useState("Hello from the gateway playground.");
  const [voice, setVoice] = useState("alloy");
  const [format, setFormat] = useState("mp3");
  const { pending, error, result, run } = useRun<{ url: string; size: number; type: string }>();
  useEffect(() => () => void (result && URL.revokeObjectURL(result.value.url)), [result]);
  return (
    <TestLayout
      form={
        <form
          className="grid gap-5"
          onSubmit={(e) => {
            e.preventDefault();
            void run("audio/speech", { model, input, voice, response_format: format }, async (r) => {
              const blob = await r.blob();
              return { url: URL.createObjectURL(blob), size: blob.size, type: blob.type };
            });
          }}
        >
          <Field label="Text">{(id) => <Textarea id={id} rows={6} className="min-h-32" required value={input} onChange={(e) => setInput(e.target.value)} />}</Field>
          <div className="grid grid-cols-2 gap-3">
            <Field label="Voice" hint="Names depend on the provider.">
              {(id) => <Input id={id} value={voice} onChange={(e) => setVoice(e.target.value)} />}
            </Field>
            <Field label="Format">
              {(id) => (
                <SelectInput id={id} value={format} onChange={(e) => setFormat(e.target.value)}>
                  {["mp3", "opus", "aac", "flac", "wav"].map((f) => (
                    <option key={f}>{f}</option>
                  ))}
                </SelectInput>
              )}
            </Field>
          </div>
          <div>
            <RunButton pending={pending}>Speak</RunButton>
          </div>
        </form>
      }
    >
      <ResultPanel meta={result?.meta} error={error} pending={pending} empty="The audio appears here.">
        {result && (
          <>
            <audio controls src={result.value.url} className="w-full">
              <track kind="captions" />
            </audio>
            <p className="flex items-center gap-3 text-xs text-muted-foreground">
              {(result.value.size / 1024).toFixed(1)} KB, {result.value.type || "audio"}
              <a href={result.value.url} download={`speech.${format}`} className="inline-flex items-center gap-1.5 hover:text-foreground">
                <Download aria-hidden className="size-3.5" />
                Download
              </a>
            </p>
          </>
        )}
      </ResultPanel>
    </TestLayout>
  );
}

type Moderation = { results?: { flagged: boolean; categories?: Record<string, boolean>; category_scores?: Record<string, number> }[] };

function ModerationTest({ model }: { model: string }) {
  const [input, setInput] = useState("");
  const { pending, error, result, run } = useRun<Moderation>();
  const first = result?.value.results?.[0];
  const scores = Object.entries(first?.category_scores ?? {}).sort((a, b) => b[1] - a[1]);
  return (
    <TestLayout
      form={
        <form
          className="grid gap-5"
          onSubmit={(e) => {
            e.preventDefault();
            void run("moderations", { model, input }, (r) => r.json());
          }}
        >
          <Field label="Text to check">{(id) => <Textarea id={id} rows={8} className="min-h-40" required value={input} onChange={(e) => setInput(e.target.value)} />}</Field>
          <div>
            <RunButton pending={pending}>Check</RunButton>
          </div>
        </form>
      }
    >
      <ResultPanel meta={result?.meta} error={error} pending={pending} empty="The verdict and category scores appear here.">
        {result && (
          <>
            <p className="font-medium">{first?.flagged ? <State tone="warn">Flagged</State> : <State>Not flagged</State>}</p>
            <ul className="grid gap-1.5">
              {scores.slice(0, 12).map(([name, score]) => (
                <li key={name} className="grid grid-cols-[minmax(0,12rem)_minmax(0,1fr)_3.5rem] items-center gap-3 text-xs">
                  <span className={cn("truncate", first?.categories?.[name] && "font-medium")}>{name}</span>
                  <span className="h-1.5 overflow-hidden rounded-full bg-muted">
                    <span className="block h-full rounded-full bg-signal-2" style={{ width: `${Math.max(score * 100, 1)}%` }} />
                  </span>
                  <span className="text-end font-mono">{score.toFixed(3)}</span>
                </li>
              ))}
            </ul>
          </>
        )}
      </ResultPanel>
    </TestLayout>
  );
}

const SYSTEMONE_EXAMPLE = `{
  "needs_code": "boolean",
  "difficulty": "one of: easy, medium, hard",
  "best_model_family": "string"
}`;

function SystemOneTest({ model }: { model: string }) {
  const [state, setState] = useState("The user asks to refactor the login module and add tests.");
  const [shape, setShape] = useState<"questions" | "fields">("questions");
  const [map, setMap] = useState(SYSTEMONE_EXAMPLE);
  const [parseError, setParseError] = useState<string>();
  const { pending, error, result, run } = useRun<string>();
  return (
    <TestLayout
      form={
        <form
          className="grid gap-5"
          onSubmit={(e) => {
            e.preventDefault();
            let parsed: unknown;
            try {
              parsed = JSON.parse(map);
            } catch {
              setParseError("That isn't valid JSON.");
              return;
            }
            setParseError(undefined);
            void run("systemone", { model, state, [shape]: parsed }, (r) => r.text());
          }}
        >
          <p className="text-pretty text-muted-foreground">System One models read a situation and answer structured questions, for example to pick a model before generation starts.</p>
          <Field label="State" hint="The situation the model judges.">
            {(id) => <Textarea id={id} rows={5} className="min-h-28" required value={state} onChange={(e) => setState(e.target.value)} />}
          </Field>
          <Field label="Payload">
            {() => (
              <Segmented
                label="Payload"
                value={shape}
                options={[
                  ["questions", "Questions"],
                  ["fields", "Fields"],
                ]}
                onChange={setShape}
              />
            )}
          </Field>
          <Field label={shape === "questions" ? "Questions" : "Fields"} hint={shape === "questions" ? "Each key is a question, each value the answer you expect." : "For extraction models: each key is a field to fill."}>
            {(id) => <Textarea id={id} rows={7} value={map} onChange={(e) => setMap(e.target.value)} spellCheck={false} className="min-h-36 font-mono text-xs md:text-xs" />}
          </Field>
          <FormError>{parseError}</FormError>
          <div>
            <RunButton pending={pending}>Ask</RunButton>
          </div>
        </form>
      }
    >
      <ResultPanel meta={result?.meta} error={error} pending={pending} empty="The model's answers appear here.">
        {result && (
          <Code text={pretty(result.value)} />
        )}
      </ResultPanel>
    </TestLayout>
  );
}
