"use client";

import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { Plus, X } from "lucide-react";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useDeferredValue, useEffect, useId, useState } from "react";
import { PageHeader, Panel, State, Tag } from "@/components/data";
import { FormError, SelectInput } from "@/components/form";
import { Segmented } from "@/components/segmented";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Textarea } from "@/components/ui/textarea";
import { type ApiError, gw, qs, useGet } from "@/lib/api";
import { full, num, pct } from "@/lib/format";
import type { Model, TokenCount } from "@/lib/types";
import { Budget } from "./budget";

type Message = { role: "system" | "user" | "assistant"; content: string };

const usd = (n: number) => (n === 0 ? "$0" : n < 0.01 ? `$${n.toPrecision(2)}` : `$${n.toFixed(n < 1 ? 4 : 2)}`);

/** Waits until the value has been still for `ms`, so typing doesn't send a request per key. */
function useSettled<T>(value: T, ms = 300) {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const t = setTimeout(() => setSettled(value), ms);
    return () => clearTimeout(t);
  }, [value, ms]);
  return settled;
}

/** The calculator page: counting the tokens in a prompt, or what a dollar budget buys. The tab is kept in the address. */
export function Tokens() {
  const params = useSearchParams();
  const router = useRouter();
  const path = usePathname();
  const tab = params.get("tab") === "budget" ? "budget" : "count";
  return (
    <>
      <PageHeader title="Token calculator" intro="Counts the tokens in a prompt, or shows how many tokens a budget buys on each model. Prices come from the gateway's price table. Nothing is sent to a provider." />
      <Tabs value={tab} onValueChange={(v) => router.replace(v === "budget" ? `${path}?tab=budget` : path, { scroll: false })} className="gap-4">
        <TabsList>
          <TabsTrigger value="count">Count tokens</TabsTrigger>
          <TabsTrigger value="budget">Budget</TabsTrigger>
        </TabsList>
        <TabsContent value="count">
          <Counter />
        </TabsContent>
        <TabsContent value="budget">
          <Budget />
        </TabsContent>
      </Tabs>
    </>
  );
}

/** Counts input tokens for one model and prices them with the expected output. */
function Counter() {
  const ids = useId();
  const [model, setModel] = useState("openai/gpt-4o");
  const [shape, setShape] = useState<"text" | "chat">("text");
  const [text, setText] = useState("");
  const [messages, setMessages] = useState<Message[]>([
    { role: "system", content: "You are a helpful assistant." },
    { role: "user", content: "" },
  ]);
  const [output, setOutput] = useState("500");
  const catalog = useGet<{ models: Model[] }>(`/catalog/models${qs({ kind: "llm", limit: 2000 })}`);
  const body = useSettled({ model: model.trim(), output_tokens: Number(output) || 0, ...(shape === "text" ? { text } : { messages }) });
  const deferred = useDeferredValue(body);
  const count = useQuery<TokenCount, ApiError>({
    queryKey: ["tokens", deferred],
    queryFn: () => gw<TokenCount>("/tokens/count", { method: "POST", body: deferred }),
    enabled: deferred.model.length > 0,
    placeholderData: keepPreviousData,
    retry: false,
  });
  const source = shape === "text" ? text : messages.map((m) => m.content).join("\n");
  const words = source.trim() ? source.trim().split(/\s+/).length : 0;
  const c = count.data;
  const used = c?.context_window ? c.tokens + c.output_tokens : 0;

  return (
    <div className="grid gap-5 lg:grid-cols-[minmax(0,1fr)_22rem]">
      <Panel className="grid content-start gap-5 self-start p-4">
        <div className="grid gap-4 sm:grid-cols-[minmax(0,1fr)_auto] sm:items-end">
          <div className="grid gap-2">
            <Label htmlFor={`${ids}-model`}>Model</Label>
            <Input id={`${ids}-model`} list={`${ids}-list`} value={model} onChange={(e) => setModel(e.target.value)} spellCheck={false} className="font-mono text-xs md:text-xs" />
            <datalist id={`${ids}-list`}>
              {(catalog.data?.models ?? []).map((m) => (
                <option key={m.id} value={m.id} />
              ))}
            </datalist>
          </div>
          <Segmented
            label="Input"
            value={shape}
            options={[
              ["text", "Text"],
              ["chat", "Chat messages"],
            ]}
            onChange={setShape}
          />
        </div>
        {shape === "text" ? (
          <div className="grid gap-2">
            <Label htmlFor={`${ids}-text`}>Text</Label>
            <Textarea id={`${ids}-text`} rows={14} value={text} className="min-h-72" onChange={(e) => setText(e.target.value)} placeholder="Paste a prompt, a document or a conversation." />
          </div>
        ) : (
          <ol aria-label="Messages" className="grid gap-3">
            {messages.map((m, i) => (
              <li key={i} className="grid gap-2 rounded-md border p-3">
                <div className="flex items-center justify-between gap-3">
                  <SelectInput
                    aria-label={`Role of message ${i + 1}`}
                    value={m.role}
                    onChange={(e) => setMessages(messages.map((x, j) => (j === i ? { ...x, role: e.target.value as Message["role"] } : x)))}
                    className="w-36"
                  >
                    <option value="system">System</option>
                    <option value="user">User</option>
                    <option value="assistant">Assistant</option>
                  </SelectInput>
                  <Button type="button" variant="ghost" size="icon-sm" aria-label={`Remove message ${i + 1}`} disabled={messages.length === 1} onClick={() => setMessages(messages.filter((_, j) => j !== i))}>
                    <X />
                  </Button>
                </div>
                <Textarea aria-label={`Message ${i + 1}`} rows={4} className="min-h-24" value={m.content} onChange={(e) => setMessages(messages.map((x, j) => (j === i ? { ...x, content: e.target.value } : x)))} />
              </li>
            ))}
            <li>
              <Button type="button" variant="outline" onClick={() => setMessages([...messages, { role: messages.at(-1)?.role === "user" ? "assistant" : "user", content: "" }])}>
                <Plus />
                Add message
              </Button>
            </li>
          </ol>
        )}
        <div className="grid max-w-56 gap-2">
          <Label htmlFor={`${ids}-out`}>Expected output tokens</Label>
          <Input id={`${ids}-out`} type="number" min={0} value={output} onChange={(e) => setOutput(e.target.value)} />
        </div>
      </Panel>
      <div className="grid content-start gap-4 lg:sticky lg:top-6">
        <Panel className="grid gap-4 p-4">
          <div aria-live="polite" className="grid gap-1">
            <p className="text-xs text-muted-foreground">Input tokens</p>
            <p className="text-3xl font-medium tabular-nums">{c ? full(c.tokens) : "–"}</p>
            {c && (
              <p className="flex flex-wrap items-center gap-2 text-xs">
                {c.exact ? <State>Exact</State> : <State tone="warn">Estimate</State>}
                <Tag className="font-mono">{c.encoding}</Tag>
              </p>
            )}
            {c && !c.exact && <p className="text-xs text-pretty text-muted-foreground">This model&apos;s own tokenizer isn&apos;t available to the gateway, so OpenAI&apos;s o200k_base stands in. The provider&apos;s count can be higher or lower.</p>}
            {c && shape === "chat" && <p className="text-xs text-pretty text-muted-foreground">Includes the few tokens each message adds for its role. Images and files are not counted.</p>}
            {count.error && <FormError>{count.error.message}</FormError>}
          </div>
          <dl className="grid grid-cols-2 gap-3 border-t pt-4 text-xs">
            <div>
              <dt className="text-muted-foreground">Characters</dt>
              <dd className="font-medium">{full(source.length)}</dd>
            </div>
            <div>
              <dt className="text-muted-foreground">Words</dt>
              <dd className="font-medium">{full(words)}</dd>
            </div>
            {c?.context_window && (
              <div className="col-span-2 grid gap-1.5">
                <dt className="text-muted-foreground">
                  Context window, with the expected output: {pct(used, c.context_window)} of {num(c.context_window)}
                </dt>
                <dd className="h-1.5 overflow-hidden rounded-full bg-muted">
                  <span className={used > c.context_window ? "block h-full bg-destructive" : "block h-full bg-signal-1"} style={{ width: `${Math.min((used / c.context_window) * 100, 100)}%` }} />
                </dd>
                {used > c.context_window && <dd className="text-destructive">This doesn&apos;t fit. The provider will refuse it.</dd>}
              </div>
            )}
          </dl>
        </Panel>
        <Panel title="Estimated cost">
          {c?.cost && c.pricing ? (
            <dl className="grid gap-2 px-4 pb-4 text-xs">
              {[
                ["Input", c.cost.input_usd, `${full(c.tokens)} × $${c.pricing.input} per million`],
                ["Output", c.cost.output_usd, `${full(c.output_tokens)} × $${c.pricing.output} per million`],
              ].map(([label, value, how]) => (
                <div key={label as string} className="flex items-baseline justify-between gap-3">
                  <dt>
                    {label as string}
                    <span className="block text-muted-foreground">{how as string}</span>
                  </dt>
                  <dd className="font-mono">{usd(value as number)}</dd>
                </div>
              ))}
              <div className="flex items-baseline justify-between gap-3 border-t pt-2 font-medium">
                <dt>Total per request</dt>
                <dd className="font-mono">{usd(c.cost.total_usd)}</dd>
              </div>
              <p className="text-muted-foreground">Cached input and reasoning tokens can change the real bill.</p>
            </dl>
          ) : (
            <p className="px-4 pb-4 text-xs text-muted-foreground">{c ? "The gateway has no price for this model. Add one under Models." : "Pick a model to see its price."}</p>
          )}
        </Panel>
      </div>
    </div>
  );
}
