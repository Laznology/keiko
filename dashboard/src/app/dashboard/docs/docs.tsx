"use client";

import { cn } from "cn";
import { Download } from "lucide-react";
import { useSyncExternalStore } from "react";
import { Code, CopyButton, LoadError, Loading, PageHeader, Panel, Tag } from "@/components/data";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { qs, useGet } from "@/lib/api";

type Schema = {
  $ref?: string;
  type?: string | string[];
  const?: unknown;
  enum?: unknown[];
  items?: Schema;
  oneOf?: Schema[];
  properties?: Record<string, Schema>;
  required?: string[];
  description?: string;
  example?: unknown;
  default?: unknown;
};
type Operation = {
  operationId: string;
  tags?: string[];
  summary?: string;
  description?: string;
  parameters?: { name: string; in: string; required?: boolean; description?: string; schema?: Schema }[];
  requestBody?: { content: Record<string, { schema: Schema }> };
  responses: Record<string, { description: string; content?: Record<string, { schema: Schema }> }>;
};
type Spec = {
  info: { title: string; description?: string; version: string };
  servers: { url: string; description?: string }[];
  tags: { name: string }[];
  paths: Record<string, Record<string, Operation>>;
  components: { schemas: Record<string, Schema> };
};

const flavors = [
  ["openai", "OpenAI compatible", "/openapi.json"],
  ["anthropic", "Anthropic compatible", "/openapi/anthropic.json"],
] as const;

/** Without PUBLIC_GATEWAY_URL, assumes the gateway's default port on this host, like Integrations does. */
const guess = () => `${location.protocol}//${location.hostname}:20128`;

export function Docs() {
  const { gatewayUrl } = useSession();
  const guessed = useSyncExternalStore(() => () => {}, guess, () => "http://localhost:20128");
  const base = (gatewayUrl ?? guessed).replace(/\/+$/, "");
  return (
    <>
      <PageHeader title="API docs" intro="OpenAPI reference for the endpoints that existing OpenAI and Anthropic clients call. Every address uses this gateway's base URL." />
      <Tabs defaultValue="openai" className="gap-5">
        <TabsList>
          {flavors.map(([k, label]) => (
            <TabsTrigger key={k} value={k}>
              {label}
            </TabsTrigger>
          ))}
        </TabsList>
        {flavors.map(([k, , file]) => (
          <TabsContent key={k} value={k}>
            <Reference flavor={k} base={base} file={file} />
          </TabsContent>
        ))}
      </Tabs>
    </>
  );
}

function Reference({ flavor, base, file }: { flavor: string; base: string; file: string }) {
  const spec = useGet<Spec>(`/docs/openapi${qs({ flavor, base })}`);
  if (spec.error) return <Panel><LoadError error={spec.error} retry={spec.refetch} /></Panel>;
  if (!spec.data) return <Panel><Loading /></Panel>;
  const s = spec.data;
  const server = s.servers[0]?.url ?? base;
  const rank = (op: Operation) => s.tags.findIndex((t) => op.tags?.includes(t.name));
  const ops = Object.entries(s.paths)
    .flatMap(([path, methods]) => Object.entries(methods).map(([method, op]) => ({ path, method, op })))
    .sort((a, b) => rank(a.op) - rank(b.op));
  const download = () => {
    const url = URL.createObjectURL(new Blob([JSON.stringify(s, null, 2)], { type: "application/json" }));
    const a = Object.assign(document.createElement("a"), { href: url, download: `keiko-${flavor}-openapi.json` });
    a.click();
    URL.revokeObjectURL(url);
  };
  return (
    <div className="grid gap-6 lg:grid-cols-[13rem_minmax(0,1fr)]">
      <nav aria-label="Endpoints" className="top-6 hidden min-w-0 grid-cols-[minmax(0,1fr)] content-start gap-4 self-start lg:sticky lg:grid">
        {s.tags.map((t) => (
          <div key={t.name}>
            <p className="pb-1.5 text-xs text-muted-foreground">{t.name}</p>
            <ul className="grid grid-cols-[minmax(0,1fr)] gap-0.5">
              {ops
                .filter((o) => o.op.tags?.includes(t.name))
                .map((o) => (
                  <li key={o.op.operationId}>
                    <a href={`#${flavor}-${o.op.operationId}`} className="flex min-w-0 items-center gap-2 rounded-md px-2 py-1 text-muted-foreground outline-none hover:bg-accent/60 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50">
                      <Method method={o.method} />
                      <span className="min-w-0 truncate" title={o.op.summary}>{o.op.summary}</span>
                    </a>
                  </li>
                ))}
            </ul>
          </div>
        ))}
      </nav>
      <div className="grid min-w-0 gap-6">
        <Panel className="grid gap-3 p-4">
          <p className="text-pretty">{s.info.description}</p>
          <div className="flex flex-wrap items-center gap-3">
            <p className="min-w-0 rounded-md border bg-background px-3 py-1.5 font-mono text-xs leading-5 break-all">{server}</p>
            <CopyButton text={server} label="Copy base URL" />
            <Button type="button" variant="outline" size="sm" onClick={download}>
              <Download />
              Download OpenAPI
            </Button>
          </div>
          <p className="text-xs text-pretty text-muted-foreground">
            Tools that import OpenAPI can also read it straight from the gateway at <span className="font-mono break-all">{`${base}${file}`}</span>. Authenticate with a virtual key{flavor === "anthropic" ? " in x-api-key or as a bearer token." : " as a bearer token."}
          </p>
        </Panel>
        {ops.map(({ path, method, op }) => (
          <Endpoint key={op.operationId} id={`${flavor}-${op.operationId}`} url={`${server}${path}`} method={method} op={op} schemas={s.components.schemas} flavor={flavor} />
        ))}
      </div>
    </div>
  );
}

function Method({ method }: { method: string }) {
  return <span className={cn("w-11 shrink-0 font-mono text-[0.6875rem] font-medium uppercase", method === "get" ? "text-signal-1" : "text-signal-2")}>{method}</span>;
}

/** Short type label for a schema, following one level of `$ref`. */
function typeOf(s: Schema | undefined): string {
  if (!s) return "any";
  if (s.$ref) return s.$ref.split("/").pop() ?? "object";
  if (s.const !== undefined) return JSON.stringify(s.const);
  if (s.enum) return s.enum.map((e) => JSON.stringify(e)).join(" | ");
  if (s.oneOf) return s.oneOf.map(typeOf).join(" or ");
  if (s.type === "array") return `array of ${typeOf(s.items)}`;
  if (Array.isArray(s.type)) return s.type.join(" or ");
  return s.type ?? "any";
}

function resolve(s: Schema | undefined, schemas: Record<string, Schema>): Schema | undefined {
  return s?.$ref ? schemas[s.$ref.split("/").pop() ?? ""] : s;
}

function Fields({ schema, schemas }: { schema: Schema; schemas: Record<string, Schema> }) {
  const props = Object.entries(schema.properties ?? {});
  if (!props.length) return <p className="text-xs text-muted-foreground">{typeOf(schema)}</p>;
  return (
    <dl className="divide-y rounded-md border">
      {props.map(([name, p]) => (
        <div key={name} className="grid gap-1 px-3 py-2 sm:grid-cols-[minmax(0,12rem)_minmax(0,1fr)] sm:gap-4">
          <dt className="flex flex-wrap items-center gap-2">
            <span className="font-mono text-xs font-medium">{name}</span>
            {schema.required?.includes(name) && <Tag>required</Tag>}
          </dt>
          <dd className="grid gap-0.5 text-xs">
            <span className="font-mono break-words text-muted-foreground">{typeOf(p)}</span>
            {(p.description ?? resolve(p, schemas)?.description) && <span className="text-pretty">{p.description ?? resolve(p, schemas)?.description}</span>}
          </dd>
        </div>
      ))}
    </dl>
  );
}

function example(schema: Schema | undefined, schemas: Record<string, Schema>, flavor: string): Record<string, unknown> {
  const s = resolve(schema, schemas);
  const out: Record<string, unknown> = {};
  for (const name of s?.required ?? []) {
    const p = resolve(s?.properties?.[name], schemas);
    if (name === "model") out.model = flavor === "anthropic" ? "anthropic/claude-sonnet-4-6" : "openai/gpt-4o";
    else if (name === "messages") out.messages = [{ role: "user", content: "Hello" }];
    else if (name === "max_tokens") out.max_tokens = 512;
    else if (name === "voice") out.voice = "alloy";
    else if (name === "state") out.state = "The user asks for a code review.";
    else out[name] = p?.example ?? (p?.type === "array" ? [] : "Hello");
  }
  return out;
}

function Endpoint({ id, url, method, op, schemas, flavor }: { id: string; url: string; method: string; op: Operation; schemas: Record<string, Schema>; flavor: string }) {
  const body = op.requestBody?.content["application/json"]?.schema;
  const resolved = resolve(body, schemas);
  const auth = flavor === "anthropic" ? `-H "x-api-key: sk-9r-YOUR_KEY"` : `-H "Authorization: Bearer sk-9r-YOUR_KEY"`;
  const curl = [`curl ${method === "get" ? "" : "-X POST "}${url.replace("{model}", "openai/gpt-4o")}`, auth, ...(body ? [`-H "Content-Type: application/json"`, `-d '${JSON.stringify(example(body, schemas, flavor))}'`] : [])].join(" \\\n  ");
  return (
    <Panel>
      <section id={id} aria-labelledby={`${id}-title`} className="grid scroll-mt-20 gap-4 p-4">
        <header className="grid gap-1.5">
          <h2 id={`${id}-title`} className="flex flex-wrap items-center gap-2 font-medium">
            <Method method={method} />
            {op.summary}
          </h2>
          <p className="font-mono text-xs break-all text-muted-foreground">{url}</p>
          {op.description && <p className="max-w-3xl text-pretty">{op.description}</p>}
        </header>
        {!!op.parameters?.length && (
          <div className="grid gap-2">
            <h3 className="text-xs text-muted-foreground">Parameters</h3>
            <dl className="divide-y rounded-md border">
              {op.parameters.map((p) => (
                <div key={p.name} className="grid gap-1 px-3 py-2 sm:grid-cols-[minmax(0,12rem)_minmax(0,1fr)] sm:gap-4">
                  <dt className="flex flex-wrap items-center gap-2">
                    <span className="font-mono text-xs font-medium">{p.name}</span>
                    <Tag>{p.in}</Tag>
                    {p.required && <Tag>required</Tag>}
                  </dt>
                  <dd className="text-xs text-pretty">{p.description ?? typeOf(p.schema)}</dd>
                </div>
              ))}
            </dl>
          </div>
        )}
        {resolved && (
          <div className="grid gap-2">
            <h3 className="text-xs text-muted-foreground">Request body</h3>
            <Fields schema={resolved} schemas={schemas} />
          </div>
        )}
        <div className="grid gap-2">
          <h3 className="text-xs text-muted-foreground">Responses</h3>
          <ul className="grid gap-1 text-xs">
            {Object.entries(op.responses).map(([code, r]) => (
              <li key={code} className="flex gap-3">
                <span className={cn("w-8 shrink-0 font-mono", code.startsWith("2") ? "text-foreground" : "text-muted-foreground")}>{code}</span>
                <span className="text-pretty">
                  {r.description}
                  {r.content && <span className="text-muted-foreground"> {Object.keys(r.content).join(", ")}</span>}
                </span>
              </li>
            ))}
          </ul>
        </div>
        <div className="grid gap-2">
          <div className="flex items-center justify-between gap-3">
            <h3 className="text-xs text-muted-foreground">Example</h3>
            <CopyButton text={curl} />
          </div>
          <Code text={curl} />
        </div>
      </section>
    </Panel>
  );
}
