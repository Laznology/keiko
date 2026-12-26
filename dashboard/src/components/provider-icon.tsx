import { cn } from "cn";
import { PROVIDER_ICONS } from "@/lib/provider-icons";

/** Two letters from the provider name, for providers without a logo. */
function monogram(name: string) {
  const words = name.replace(/[^\p{L}\p{N} ]/gu, " ").split(/\s+/).filter(Boolean);
  const [first = "", second = ""] = words;
  return (second ? first.slice(0, 1) + second.slice(0, 1) : first.slice(0, 2) || "?").toUpperCase();
}

/** Provider logo on a neutral tile, or a monogram when there is none. Decorative: the name is always shown next to it. */
export function ProviderIcon({ id, name, className }: { id: string; name: string; className?: string }) {
  const file = PROVIDER_ICONS[id];
  return (
    <span aria-hidden className={cn("grid size-9 shrink-0 place-items-center overflow-hidden rounded-md border bg-background", className)}>
      {file ? (
        <img src={`/providers/${file}`} alt="" loading="lazy" decoding="async" className="size-[70%] object-contain" />
      ) : (
        <span className="font-mono text-[0.6875rem] font-medium text-muted-foreground">{monogram(name)}</span>
      )}
    </span>
  );
}
