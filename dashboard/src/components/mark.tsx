import { cn } from "cn";

/** Three offset spans, one per signal: the shape a request leaves in a trace. */
export function Mark({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 22 18" aria-hidden className={cn("h-4.5 w-5.5 shrink-0", className)}>
      <rect x="0" y="1" width="13" height="4" rx="1" fill="var(--signal-1)" />
      <rect x="5" y="7" width="15" height="4" rx="1" fill="var(--signal-2)" />
      <rect x="13" y="13" width="7" height="4" rx="1" fill="var(--signal-3)" />
    </svg>
  );
}
