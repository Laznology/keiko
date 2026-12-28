"use client";

import { useQueryClient } from "@tanstack/react-query";
import { ArrowLeft, FileUp, TriangleAlert } from "lucide-react";
import Link from "next/link";
import { useId, useMemo, useRef, useState } from "react";
import { type Column, PageHeader, Panel, State, Table, Tag } from "@/components/data";
import { FormError } from "@/components/form";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { ApiError, gw } from "@/lib/api";
import { full } from "@/lib/format";

const MAX_BYTES = 8 * 1024 * 1024;

type Status = "ready" | "already_imported" | "in_keiko" | "repeated" | "unsupported";

type Item = {
  key: string;
  provider: string;
  provider_name: string;
  keiko_provider: string | null;
  name: string;
  kind: "api_key" | "sign_in" | "no_key" | "cookie" | "access_token" | "other";
  status: Status;
  reason: string | null;
  notes: string[];
};

type Preview = { items: Item[]; counts: Record<Status, number>; rotating_sign_ins: boolean };
type Result = { imported: number; custom_providers: string[] };

const kinds: Record<Item["kind"], string> = { api_key: "API key", sign_in: "Sign-in", no_key: "No key", cookie: "Browser cookie", access_token: "Access token", other: "Other" };

const outcome: Record<Status, { tone: "ok" | "off" | "warn" | "bad"; label: string }> = {
  ready: { tone: "ok", label: "Ready to import" },
  already_imported: { tone: "off", label: "Imported before" },
  in_keiko: { tone: "off", label: "Already in Keiko" },
  repeated: { tone: "off", label: "Repeated in the file" },
  unsupported: { tone: "warn", label: "Can't be used" },
};

const plural = (n: number, one: string, many: string) => `${full(n)} ${n === 1 ? one : many}`;

/** Brings provider accounts over from a 9router backup. The file is read in the browser, checked by the gateway and never stored. */
export function Import9router() {
  const ids = useId();
  const { can } = useSession();
  const queries = useQueryClient();
  const input = useRef<HTMLInputElement>(null);
  const [file, setFile] = useState<{ name: string; data: unknown }>();
  const [preview, setPreview] = useState<Preview>();
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState<"read" | "import">();
  const [result, setResult] = useState<Result>();

  const ready = useMemo(() => preview?.items.filter((i) => i.status === "ready") ?? [], [preview]);

  if (!can("admin")) {
    return (
      <>
        <PageHeader title="Import from 9router" />
        <p className="text-muted-foreground">Only admins can import provider accounts.</p>
      </>
    );
  }

  const read = async (f: File | undefined) => {
    setError(undefined);
    setResult(undefined);
    setPreview(undefined);
    setFile(undefined);
    if (!f) return;
    if (f.size > MAX_BYTES) return setError("The file is larger than 8 MB. Pick the backup that 9router downloaded.");
    let data: unknown;
    try {
      data = JSON.parse(await f.text());
    } catch {
      return setError("The file isn't valid JSON. Pick the backup that 9router downloaded.");
    }
    setBusy("read");
    try {
      const p = await gw<Preview>("/import/9router/preview", { method: "POST", body: data });
      setFile({ name: f.name, data });
      setPreview(p);
      setChosen(new Set(p.items.filter((i) => i.status === "ready").map((i) => i.key)));
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "The gateway couldn't read the file.");
    } finally {
      setBusy(undefined);
      if (input.current) input.current.value = "";
    }
  };

  const run = async () => {
    if (!file || chosen.size === 0) return;
    setBusy("import");
    setError(undefined);
    try {
      const r = await gw<Result>("/import/9router", { method: "POST", body: { file: file.data, keys: [...chosen] } });
      setResult(r);
      setPreview(undefined);
      setFile(undefined);
      setChosen(new Set());
      await queries.invalidateQueries();
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "The import didn't finish. Nothing was saved.");
    } finally {
      setBusy(undefined);
    }
  };

  const toggle = (key: string, on: boolean) => {
    const next = new Set(chosen);
    if (on) next.add(key);
    else next.delete(key);
    setChosen(next);
  };

  const happens = (i: Item) => (
    <div className="grid gap-1 py-1">
      <State tone={outcome[i.status].tone}>{outcome[i.status].label}</State>
      {i.reason && <span className="text-xs text-pretty text-muted-foreground">{i.reason}</span>}
      {i.status === "ready" &&
        i.notes.map((n) => (
          <span key={n} className="text-xs text-pretty text-muted-foreground">
            {n}
          </span>
        ))}
    </div>
  );

  const columns: Column<Item>[] = [
    {
      head: (
        <input
          type="checkbox"
          aria-label="Choose every account that can be imported"
          className="size-4 accent-primary"
          checked={ready.length > 0 && chosen.size === ready.length}
          disabled={ready.length === 0}
          onChange={(e) => setChosen(new Set(e.target.checked ? ready.map((i) => i.key) : []))}
        />
      ),
      className: "w-10",
      cell: (i) => <input type="checkbox" aria-label={`Import ${i.name}`} className="size-4 accent-primary disabled:opacity-40" checked={chosen.has(i.key)} disabled={i.status !== "ready"} onChange={(e) => toggle(i.key, e.target.checked)} />,
    },
    {
      head: "Account",
      className: "sm:min-w-48",
      cell: (i) => (
        <>
          <span className="font-medium break-all">{i.name || "Unnamed"}</span>
          <span className="block text-xs text-muted-foreground">
            {i.provider_name || i.provider}
            <span className="sm:hidden"> · {kinds[i.kind]}</span>
          </span>
          <div className="mt-1 sm:hidden">{happens(i)}</div>
        </>
      ),
    },
    { head: "Type", className: "hidden sm:table-cell", cell: (i) => <Tag>{kinds[i.kind]}</Tag> },
    { head: "What happens", className: "hidden min-w-72 sm:table-cell", cell: happens },
  ];

  const left = preview ? preview.counts.already_imported + preview.counts.in_keiko + preview.counts.repeated : 0;

  return (
    <>
      <PageHeader title="Import from 9router" intro="Brings your provider accounts over from 9router, so you don't have to sign in or paste API keys again. 9router's own client keys, combos and settings stay behind.">
        <Button variant="outline" asChild>
          <Link href="/dashboard/providers">
            <ArrowLeft />
            Providers
          </Link>
        </Button>
      </PageHeader>
      <div className="grid gap-5">
        <Panel className="grid gap-4 p-4">
          <ol className="grid list-decimal gap-1 ps-5 text-pretty">
            <li>In 9router, open Profile and choose Download Backup. 9router asks for its dashboard password first.</li>
            <li>Pick that file here. Keiko shows what&apos;s inside before anything is saved, and doesn&apos;t keep the file.</li>
          </ol>
          <div className="flex flex-wrap items-center gap-3">
            <input ref={input} id={`${ids}-file`} type="file" accept=".json,application/json" className="sr-only" onChange={(e) => read(e.target.files?.[0])} />
            <Button type="button" onClick={() => input.current?.click()} disabled={busy !== undefined}>
              <FileUp />
              {busy === "read" ? "Reading the backup…" : file ? "Pick another file" : "Pick the backup file"}
            </Button>
            {file && <span className="font-mono text-xs break-all text-muted-foreground">{file.name}</span>}
          </div>
          <p className="text-xs text-pretty text-muted-foreground">The file holds your provider keys and sign-ins. Keep it somewhere safe, and delete it once the import is done.</p>
          {error && <FormError>{error}</FormError>}
        </Panel>

        {result && (
          <Panel title="Import finished">
            <div className="grid gap-2 px-4 pb-4">
              <p>
                {result.imported === 0 ? "No accounts were added. They may have been imported already." : `${plural(result.imported, "account was", "accounts were")} added to Keiko.`}
                {result.custom_providers.length > 0 && ` ${plural(result.custom_providers.length, "custom provider was", "custom providers were")} added with ${result.custom_providers.length === 1 ? "it" : "them"}.`}
              </p>
              <p>
                <Link href="/dashboard/providers" className="underline underline-offset-2 hover:text-foreground">
                  See them on the Providers page
                </Link>
              </p>
            </div>
          </Panel>
        )}

        {preview && (
          <>
            <p aria-live="polite" className="text-pretty">
              {plural(ready.length, "account can be imported", "accounts can be imported")}
              {left > 0 && `, ${plural(left, "is", "are")} already in Keiko or repeated`}
              {preview.counts.unsupported > 0 && `, and ${plural(preview.counts.unsupported, "can't be used", "can't be used")}`}.
            </p>
            {preview.rotating_sign_ins && (
              <div role="note" className="flex gap-3 rounded-md border border-warning/40 bg-warning/5 p-3 text-pretty">
                <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0 text-warning" />
                <p>
                  ChatGPT and Claude hand out a new sign-in token each time one is renewed, so 9router and Keiko can&apos;t both keep the same account. After the import, remove those accounts from 9router or stop 9router. Otherwise one of them gets
                  signed out.
                </p>
              </div>
            )}
            <Panel>
              <Table label="Accounts in the backup" rows={preview.items} columns={columns} rowKey={(i) => i.key} />
            </Panel>
            <div className="flex flex-wrap items-center justify-end gap-3">
              <p className="text-muted-foreground">Accounts are added beside the ones Keiko has. Nothing is replaced.</p>
              <Button onClick={run} disabled={chosen.size === 0 || busy !== undefined}>
                {busy === "import" ? "Importing…" : chosen.size === 0 ? "Choose accounts to import" : `Import ${plural(chosen.size, "account", "accounts")}`}
              </Button>
            </div>
          </>
        )}
      </div>
    </>
  );
}
