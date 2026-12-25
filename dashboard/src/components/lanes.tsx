"use client";

import { cn } from "cn";
import { useMemo, useState, type ReactNode } from "react";
import type { Bucket, Timeseries } from "@/lib/types";

const HOUR = 3_600_000;

/** The gateway only returns buckets with traffic; quiet ones are filled in with zeros. */
export function fillBuckets({ unit, points }: Timeseries, hours: number, now = Date.now()): Bucket[] {
  const step = unit === "hour" ? HOUR : 24 * HOUR;
  const known = new Map(points.map((p) => [new Date(p.bucket).getTime(), p]));
  const last = Math.floor(now / step) * step;
  const first = Math.floor((now - hours * HOUR) / step) * step;
  const out: Bucket[] = [];
  for (let t = first; t <= last; t += step) {
    out.push(
      known.get(t) ?? {
        bucket: new Date(t).toISOString(),
        requests: 0,
        errors: 0,
        input_tokens: 0,
        output_tokens: 0,
        cache_read_tokens: 0,
        cost_micros: 0,
        avg_latency_ms: 0,
      },
    );
  }
  return out;
}

export type Lane = {
  label: string;
  /** Headline over the whole range. */
  total: string;
  note: ReactNode;
  /** Stacked from the bottom up. */
  series: { label: string; color: string; value: (b: Bucket) => number }[];
  format: (n: number) => string;
};

/**
 * Stacked lanes sharing one time axis. Each lane has its own scale and its own signal
 * color; pointing at a moment reads every lane at once. Arrow keys move the cursor.
 */
export function Lanes({ unit, buckets, lanes, className }: { unit: "hour" | "day"; buckets: Bucket[]; lanes: Lane[]; className?: string }) {
  const [cursor, setCursor] = useState<number | null>(null);
  const label = useMemo(() => {
    const f = new Intl.DateTimeFormat("en-US", unit === "hour" ? { weekday: "short", hour: "2-digit", minute: "2-digit", hourCycle: "h23" } : { month: "short", day: "numeric", timeZone: "UTC" });
    return (b: Bucket) => f.format(new Date(b.bucket));
  }, [unit]);
  const current = cursor === null ? undefined : buckets[cursor];
  const ticks = [0, 0.25, 0.5, 0.75].map((f) => Math.round(f * (buckets.length - 1)));

  const move = (e: React.KeyboardEvent) => {
    const from = cursor ?? buckets.length - 1;
    const to = { ArrowLeft: from - 1, ArrowRight: from + 1, Home: 0, End: buckets.length - 1 }[e.key];
    if (e.key === "Escape") setCursor(null);
    if (to === undefined) return;
    e.preventDefault();
    setCursor(Math.min(Math.max(cursor === null ? from : to, 0), buckets.length - 1));
  };
  const point = (e: React.PointerEvent) => {
    const r = e.currentTarget.getBoundingClientRect();
    setCursor(Math.min(Math.max(Math.floor(((e.clientX - r.left) / r.width) * buckets.length), 0), buckets.length - 1));
  };

  return (
    <div
      role="group"
      tabIndex={0}
      aria-label={`Traffic by ${unit}. Use the left and right arrow keys to read each ${unit}.`}
      onKeyDown={move}
      onBlur={() => setCursor(null)}
      className={cn("rounded-lg border bg-card outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50", className)}
    >
      <p aria-live="polite" className="sr-only">
        {current && `${label(current)}. ${lanes.map((l) => `${l.label}: ${l.format(l.series.reduce((s, x) => s + x.value(current), 0))}`).join(". ")}`}
      </p>
      {lanes.map((lane, n) => {
        const sums = buckets.map((b) => lane.series.reduce((s, x) => s + x.value(b), 0));
        const max = Math.max(...sums, 0);
        return (
          <div key={lane.label} className={cn("grid md:grid-cols-[13rem_minmax(0,1fr)]", n > 0 && "border-t")}>
            <div className="flex flex-col gap-0.5 px-4 pt-3 md:py-4">
              <p className="flex items-center gap-2 text-muted-foreground">
                <span aria-hidden className="h-1 w-3 shrink-0 rounded-xs" style={{ background: lane.series[0]?.color }} />
                {lane.label}
              </p>
              <p className="text-2xl font-medium">{current ? lane.format(sums[cursor!] ?? 0) : lane.total}</p>
              <p className="min-h-4 text-xs text-muted-foreground">
                {current ? (lane.series.length > 1 ? lane.series.map((s) => `${lane.format(s.value(current))} ${s.label}`).join(" · ") : label(current)) : lane.note}
              </p>
            </div>
            <div
              aria-hidden
              onPointerMove={point}
              onPointerDown={point}
              onPointerLeave={() => setCursor(null)}
              className={cn("relative mx-4 h-22 md:ms-0 md:h-26", n === lanes.length - 1 ? "mb-7" : "max-md:mb-3")}
            >
              <div className="pointer-events-none absolute inset-x-0 top-6 border-t border-dashed border-grid" />
              {max > 0 && <span className="pointer-events-none absolute end-0 top-2 text-[11px] leading-4 text-muted-foreground">{lane.format(max)}</span>}
              <div className={cn("absolute inset-x-0 top-6 bottom-0 flex items-end border-b border-grid", buckets.length <= 100 && "gap-px")}>
                {buckets.map((b, i) => (
                  <div key={b.bucket} className={cn("flex h-full min-w-0 flex-1 flex-col-reverse", cursor !== null && (cursor === i ? "bg-foreground/8" : "opacity-45"))}>
                    {max > 0 &&
                      lane.series.map((s) => {
                        const v = s.value(b);
                        return v > 0 && <div key={s.label} className="min-h-px w-full" style={{ height: `${(v / max) * 100}%`, background: s.color }} />;
                      })}
                  </div>
                ))}
              </div>
              {n === lanes.length - 1 &&
                (current ? (
                  <span
                    className="absolute top-full mt-1.5 -translate-x-1/2 text-[11px] whitespace-nowrap"
                    style={{ left: `clamp(2.5rem, ${((cursor! + 0.5) / buckets.length) * 100}%, calc(100% - 2.5rem))` }}
                  >
                    {label(current)}
                  </span>
                ) : (
                  <>
                    {ticks.map((i) => (
                      <span key={i} className="absolute top-full mt-1.5 text-[11px] whitespace-nowrap text-muted-foreground max-sm:[&:nth-child(odd)]:hidden" style={{ left: `${(i / buckets.length) * 100}%` }}>
                        {label(buckets[i]!)}
                      </span>
                    ))}
                    <span className="absolute end-0 top-full mt-1.5 text-[11px] text-muted-foreground">{unit === "hour" ? "Now" : "Today"}</span>
                  </>
                ))}
            </div>
          </div>
        );
      })}
    </div>
  );
}
