"use client";

import { useRouter } from "next/navigation";
import { useEffect, useId, useState, type ReactNode } from "react";
import { LoadError, Loading, PageHeader, Panel, State } from "@/components/data";
import { FormError, SelectField, SubmitButton, SwitchField, TextField, useSubmit } from "@/components/form";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useGet, useSend } from "@/lib/api";
import { DEFAULT_SIGNALS } from "@/lib/brand";
import { duration, full, list } from "@/lib/format";
import type { Settings, System } from "@/lib/types";

const HEX = /^#[0-9a-f]{6}$/i;
const signalText = [["Traffic", "Requests and time to first token"], ["Action", "Buttons, focus, tokens and answers"], ["Spend", "Cost and budgets"]] as const;

function preview(signals: readonly string[] | null) {
  for (const i of [0, 1, 2]) {
    const c = signals?.[i];
    const name = `--signal-${i + 1}-src`;
    if (c && HEX.test(c)) document.documentElement.style.setProperty(name, c);
    else if (!signals) document.documentElement.style.removeProperty(name);
  }
}

export function SettingsPage() {
  const settings = useGet<Settings>("/settings", { refetchOnWindowFocus: false });
  return (
    <>
      <PageHeader title="Settings" />
      {settings.error ? (
        <Panel>
          <LoadError error={settings.error} retry={settings.refetch} />
        </Panel>
      ) : settings.data ? (
        <Form key={JSON.stringify(settings.data)} saved={settings.data} />
      ) : (
        <Panel>
          <Loading />
        </Panel>
      )}
      <SystemInfo />
    </>
  );
}

function Section({ title, intro, children }: { title: string; intro: string; children: ReactNode }) {
  return (
    <section className="grid gap-5 border-b py-8 first-of-type:pt-0 lg:grid-cols-[18rem_minmax(0,40rem)] lg:gap-12">
      <div>
        <h2 className="font-medium">{title}</h2>
        <p className="mt-1 text-pretty text-muted-foreground">{intro}</p>
      </div>
      <div className="grid content-start gap-6">{children}</div>
    </section>
  );
}

function Form({ saved }: { saved: Settings }) {
  const { can } = useSession();
  const admin = can("admin");
  const router = useRouter();
  const send = useSend<Settings>({ silent: true });
  const [draft, setDraft] = useState(saved);
  const [domains, setDomains] = useState(saved.oidc_allowed_domains.join(", "));
  const next = { ...draft, oidc_allowed_domains: list(domains) };
  const dirty = JSON.stringify(next) !== JSON.stringify(saved);
  const set = <K extends keyof Settings>(key: K, value: Settings[K]) => setDraft((d) => ({ ...d, [key]: value }));
  const form = useSubmit(async () => {
    await send.mutateAsync({ method: "PUT", path: "/settings", body: next, done: "Settings saved" });
    router.refresh();
  });
  useEffect(() => {
    preview(draft.theme_signals);
    return () => preview(null);
  }, [draft.theme_signals]);

  type Num = { [K in keyof Settings]: Settings[K] extends number ? K : never }[keyof Settings];
  const number = (key: Num, min: number, max?: number) => ({ type: "number", min, max, required: true, value: Number.isNaN(draft[key]) ? "" : draft[key], onChange: (e: React.ChangeEvent<HTMLInputElement>) => set(key, e.target.valueAsNumber) });
  type Flag = { [K in keyof Settings]: Settings[K] extends boolean ? K : never }[keyof Settings];
  const flag = (key: Flag) => ({ checked: draft[key], onCheckedChange: (v: boolean) => set(key, v) });

  return (
    <form onSubmit={form.onSubmit}>
      <fieldset disabled={!admin} className="min-w-0">
        <legend className="sr-only">Gateway settings</legend>
        {!admin && <p className="mb-8 rounded-md border bg-card px-3 py-2.5">Only administrators can change these settings.</p>}
        <Section title="Signal colors" intro="Three colors carry all the meaning in this console, for everyone who uses it. Lightness is adjusted for each theme so they stay readable.">
          <div className="grid gap-5 sm:grid-cols-3">
            {signalText.map(([name, what], i) => (
              <ColorField key={name} label={name} hint={what} value={draft.theme_signals[i]!} onChange={(c) => set("theme_signals", draft.theme_signals.map((x, n) => (n === i ? c : x)) as Settings["theme_signals"])} />
            ))}
          </div>
          <div aria-hidden className="grid gap-1.5 rounded-md border bg-card p-4">
            {[[0, 46, 1], [18, 58, 2], [61, 30, 3]].map(([start, width, n]) => (
              <div key={n} className="h-3">
                <div className="h-full rounded-xs" style={{ marginInlineStart: `${start}%`, width: `${width}%`, background: `var(--signal-${n})` }} />
              </div>
            ))}
          </div>
          {draft.theme_signals.join() !== DEFAULT_SIGNALS.join() && (
            <Button type="button" variant="outline" size="sm" className="justify-self-start" onClick={() => set("theme_signals", DEFAULT_SIGNALS)}>
              Use default colors
            </Button>
          )}
        </Section>
        <Section title="Sign-in security" intro="Applies to password sign-in. New password rules take effect the next time someone changes theirs.">
          <div className="grid gap-5 sm:grid-cols-2">
            <TextField label="Failed attempts before lockout" hint="Per account. One IP address gets ten times as many." {...number("login_max_attempts", 3, 20)} />
            <TextField label="Lockout in minutes" {...number("login_lockout_minutes", 1, 1440)} />
            <TextField label="Minimum password length" {...number("password_min_length", 8, 128)} />
            <TextField label="Remembered passwords" hint="How many earlier passwords can't be reused." {...number("password_history", 0, 24)} />
          </div>
        </Section>
        <Section title="Single sign-on" intro="Accounts created the first time someone signs in through your identity provider.">
          <SwitchField label="Create accounts automatically" hint="When off, an administrator has to add people first." {...flag("oidc_auto_provision")} />
          <SelectField label="Role for new accounts" value={draft.oidc_default_role} onChange={(e) => set("oidc_default_role", e.target.value)} className="sm:max-w-60">
            <option value="viewer">Viewer</option>
            <option value="member">Member</option>
            <option value="admin">Admin</option>
          </SelectField>
          <TextField label="Allowed email domains" value={domains} onChange={(e) => setDomains(e.target.value)} placeholder="example.com" hint="Separate with commas. Leave empty to accept any domain your identity provider signs in." />
        </Section>
        <Section title="Requests" intro="How clients reach the gateway and how accounts are picked.">
          <SwitchField label="Require a virtual key" hint="When off, anyone who can reach the gateway can use your provider accounts." {...flag("require_api_key")} />
          <div className="grid gap-5 sm:grid-cols-2">
            <SelectField label="Account order" value={draft.account_strategy} onChange={(e) => set("account_strategy", e.target.value as Settings["account_strategy"])}>
              <option value="fill-first">Fill the first account</option>
              <option value="round-robin">Rotate between accounts</option>
            </SelectField>
            <SelectField label="Models listed to clients" value={draft.model_list_mode} onChange={(e) => set("model_list_mode", e.target.value)}>
              <option value="connected">Connected providers</option>
              <option value="all">Whole catalog</option>
            </SelectField>
            <TextField label="Requests per account turn" hint="Used when rotating accounts." {...number("sticky_round_robin_limit", 1)} />
            <TextField label="Requests per route turn" hint="Used by round robin routes." {...number("combo_sticky_round_robin_limit", 1)} />
          </div>
          <SwitchField label="Shorten tool output" hint="Removes repeated and overlong tool results before they reach the model." {...flag("token_saver_rtk")} />
          <SwitchField label="Ask for terse answers" hint="Adds an instruction that makes models answer in fewer tokens." {...flag("caveman")} />
        </Section>
        <Section title="Logging and alerts" intro="What is kept for each request, and where budget alerts go.">
          <SwitchField label="Keep request bodies" hint="Includes prompts. Turn off if they may contain personal data." {...flag("log_request_bodies")} />
          <SwitchField label="Keep response bodies" {...flag("log_response_bodies")} />
          <div className="grid gap-5 sm:grid-cols-2">
            <TextField label="Largest body kept, in bytes" {...number("log_max_body_bytes", 0)} />
            <TextField label="Days to keep logs" hint="0 keeps them forever." {...number("log_retention_days", 0)} />
          </div>
          <TextField label="Alert webhook" type="url" value={draft.alert_webhook_url ?? ""} onChange={(e) => set("alert_webhook_url", e.target.value || null)} placeholder="https://hooks.example.com/budgets" hint="Receives a POST when a budget reaches its alert level." />
        </Section>
      </fieldset>
      {(dirty || form.error) && (
        <div className="sticky bottom-4 z-20 mt-4 flex flex-wrap items-center justify-end gap-3 rounded-lg border bg-popover p-3 shadow-lg">
          <div className="me-auto min-w-0">{form.error ? <FormError>{form.error}</FormError> : "You have unsaved changes"}</div>
          <Button
            type="button"
            variant="outline"
            onClick={() => {
              setDraft(saved);
              setDomains(saved.oidc_allowed_domains.join(", "));
            }}
          >
            Discard
          </Button>
          <SubmitButton pending={form.pending}>Save changes</SubmitButton>
        </div>
      )}
    </form>
  );
}

function ColorField({ label, hint, value, onChange }: { label: string; hint: string; value: string; onChange: (c: string) => void }) {
  const id = useId();
  const [text, setText] = useState(value);
  const [last, setLast] = useState(value);
  if (last !== value) {
    setLast(value);
    setText(value);
  }
  return (
    <div className="grid content-start gap-2">
      <Label htmlFor={id}>{label}</Label>
      <div className="flex gap-2">
        <input type="color" aria-label={`Pick the ${label.toLowerCase()} color`} value={value} onChange={(e) => onChange(e.target.value)} className="h-9 w-11 shrink-0 cursor-pointer rounded-md border border-input bg-transparent p-1 outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50 disabled:cursor-default" />
        <Input
          id={id}
          value={text}
          maxLength={7}
          pattern="#[0-9a-fA-F]{6}"
          title="A color such as #22d3ee"
          required
          spellCheck={false}
          aria-describedby={`${id}-hint`}
          onChange={(e) => {
            setText(e.target.value);
            if (HEX.test(e.target.value)) onChange(e.target.value.toLowerCase());
          }}
          className="font-mono text-xs md:text-xs"
        />
      </div>
      <p id={`${id}-hint`} className="text-xs text-pretty text-muted-foreground">
        {hint}
      </p>
    </div>
  );
}

function SystemInfo() {
  const { can } = useSession();
  const system = useGet<System>("/system");
  const send = useSend();
  const s = system.data;
  return (
    <section className="grid gap-5 py-8 lg:grid-cols-[18rem_minmax(0,40rem)] lg:gap-12">
      <div>
        <h2 className="font-medium">System</h2>
        <p className="mt-1 text-pretty text-muted-foreground">The running gateway. Tracing and single sign-on are set through environment variables.</p>
      </div>
      {system.error ? (
        <LoadError error={system.error} retry={system.refetch} />
      ) : s ? (
        <div className="grid gap-6">
          <dl className="grid grid-cols-2 gap-x-6 gap-y-4 sm:grid-cols-3">
            {(
              [
                ["Version", s.version],
                ["Uptime", duration(s.uptime_secs)],
                ["Models known", full(s.models)],
                ["Active accounts", full(s.connections)],
                ["Tracing", <State key="otel" tone={s.otel_enabled ? "ok" : "off"}>{s.otel_enabled ? "On" : "Off"}</State>],
                ["Single sign-on", <State key="oidc" tone={s.oidc_enabled ? "ok" : "off"}>{s.oidc_enabled ? "On" : "Off"}</State>],
              ] satisfies [string, ReactNode][]
            ).map(([k, v]) => (
              <div key={k}>
                <dt className="text-xs text-muted-foreground">{k}</dt>
                <dd className="mt-0.5">{v}</dd>
              </div>
            ))}
          </dl>
          {can("admin") && (
            <div>
              <Button variant="outline" size="sm" disabled={send.isPending} onClick={() => send.mutate({ method: "PUT", path: "/settings/reload", done: "Configuration reloaded" })}>
                Reload configuration
              </Button>
              <p className="mt-2 text-xs text-pretty text-muted-foreground">Needed only after editing the database directly.</p>
            </div>
          )}
        </div>
      ) : (
        <Loading rows={3} />
      )}
    </section>
  );
}
