const LOCALE = "en-US";

const compact = new Intl.NumberFormat(LOCALE, { notation: "compact", maximumFractionDigits: 1 });
const integer = new Intl.NumberFormat(LOCALE);
const usd = new Intl.NumberFormat(LOCALE, { style: "currency", currency: "USD" });
const usdFine = new Intl.NumberFormat(LOCALE, { style: "currency", currency: "USD", minimumFractionDigits: 4 });
const dateTime = new Intl.DateTimeFormat(LOCALE, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" });
const date = new Intl.DateTimeFormat(LOCALE, { year: "numeric", month: "short", day: "numeric" });
const relative = new Intl.RelativeTimeFormat(LOCALE, { numeric: "auto" });

export const num = (n: number) => (Math.abs(n) >= 10_000 ? compact.format(n) : integer.format(n));

export const full = (n: number) => integer.format(n);

/** Costs are stored in millionths of a dollar. Amounts under a dollar keep four decimals. */
export const cost = (micros: number) => (micros !== 0 && Math.abs(micros) < 1e6 ? usdFine : usd).format(micros / 1e6);

export function pct(part: number, whole: number) {
  const share = whole === 0 ? 0 : (part / whole) * 100;
  if (share > 0 && share < 0.1) return "<0.1%";
  return `${share.toFixed(share > 0 && share < 10 ? 1 : 0)}%`;
}

export function ms(v: number) {
  if (v < 1000) return `${Math.round(v)} ms`;
  if (v < 60_000) return `${(v / 1000).toFixed(v < 10_000 ? 2 : 1)} s`;
  return `${Math.floor(v / 60_000)}m ${Math.round((v % 60_000) / 1000)}s`;
}

export const at = (iso: string) => dateTime.format(new Date(iso));

export const day = (iso: string) => date.format(new Date(iso));

export function ago(iso: string | null) {
  if (!iso) return "Never";
  const s = (new Date(iso).getTime() - Date.now()) / 1000;
  const steps: [number, Intl.RelativeTimeFormatUnit][] = [[60, "second"], [3600, "minute"], [86_400, "hour"], [2_592_000, "day"], [31_536_000, "month"]];
  let size = 1;
  for (const [limit, unit] of steps) {
    if (Math.abs(s) < limit) return relative.format(Math.round(s / size), unit);
    size = limit;
  }
  return relative.format(Math.round(s / 31_536_000), "year");
}

export function duration(seconds: number) {
  const d = Math.floor(seconds / 86_400);
  const h = Math.floor((seconds % 86_400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  return d ? `${d}d ${h}h` : h ? `${h}h ${m}m` : `${m}m`;
}

/** Splits a comma or newline separated text field into trimmed values. */
export const list = (text: string) => text.split(/[\n,]/).map((s) => s.trim()).filter(Boolean);

/** Calendar day in the viewer's time zone, as a date input expects it. */
export const inputDay = (iso: string | null | undefined) => (iso ? new Intl.DateTimeFormat("en-CA").format(new Date(iso)) : "");
