"use client";

import { ArrowRight, AudioLines, Binary, FileText, Film, Image, ListOrdered, ShieldCheck, Type } from "lucide-react";
import type { ComponentType, SVGProps } from "react";
import { Tag } from "@/components/data";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { num } from "@/lib/format";
import type { ModelMeta } from "@/lib/types";

type Icon = ComponentType<SVGProps<SVGSVGElement>>;

/** Icon and word for each modality the metadata names. */
const MODALITIES: Record<string, [Icon, string]> = {
  text: [Type, "Text"],
  image: [Image, "Image"],
  audio: [AudioLines, "Audio"],
  video: [Film, "Video"],
  pdf: [FileText, "PDF"],
  embedding: [Binary, "Embedding"],
  ranking: [ListOrdered, "Ranking"],
  moderation: [ShieldCheck, "Moderation"],
};

const LEVEL_NAMES: Record<string, string> = { none: "None", minimal: "Minimal", low: "Low", medium: "Medium", high: "High", xhigh: "Extra high", max: "Max" };

const unknown = <span className="text-muted-foreground">Unknown</span>;

/** Readable name for where a figure came from. */
function sourceName(src?: string) {
  if (!src) return "this model's settings";
  const [kind, key] = src.split(/:(.*)/s);
  const note = src.endsWith("(window minus output)") ? ", read as the window minus the answer's limit" : "";
  if (kind === "codex-models") return `OpenAI's Codex model list (${key})`;
  if (kind === "9router-registry") return `the provider's entry in 9router's registry${note}`;
  if (kind === "9router-caps") return `9router's limits for this provider${note}`;
  if (kind === "9router-model") return "9router's figure for the model";
  if (kind === "litellm") return `LiteLLM's list (${key?.replace(" (window minus output)", "")})${note}`;
  return src;
}

const maker = (meta: ModelMeta | null | undefined, ...fields: string[]) => fields.some((f) => meta?.maker?.includes(f));
const approx = <span className="text-muted-foreground">≈ </span>;

function words(list: string[]) {
  return list.map((m) => MODALITIES[m]?.[1] ?? m).join(", ");
}

function Icons({ list }: { list: string[] }) {
  return (
    <span className="inline-flex items-center gap-1">
      {list.map((m) => {
        const [I] = MODALITIES[m] ?? [Type];
        return <I key={m} aria-hidden className="size-3.5" />;
      })}
    </span>
  );
}

/**
 * What a model takes in and gives back, as icons with the words in a tooltip and for
 * screen readers. Unknown when the metadata source has neither.
 */
export function Modalities({ meta }: { meta?: ModelMeta | null }) {
  const input = meta?.input ?? [];
  const output = meta?.output ?? [];
  if (!input.length && !output.length) return unknown;
  const guessed = maker(meta, "input", "output");
  const label = `Input: ${input.length ? words(input) : "unknown"}. Output: ${output.length ? words(output) : "unknown"}.${guessed ? " From the model maker's figures; this provider may accept less." : ""}`;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span tabIndex={0} className="inline-flex items-center gap-1.5 rounded-sm whitespace-nowrap outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50">
          <span className="sr-only">{label}</span>
          <span aria-hidden className="inline-flex items-center gap-1.5">
            {guessed && approx}
            {input.length ? <Icons list={input} /> : <span className="text-muted-foreground">?</span>}
            <ArrowRight className="size-3 text-muted-foreground" />
            {output.length ? <Icons list={output} /> : <span className="text-muted-foreground">?</span>}
          </span>
        </span>
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  );
}

/**
 * Reasoning support: the range of levels the provider accepts, a fixed level for a
 * router's preset variant, or "Yes" when the model reasons but the source lists no levels.
 */
export function Reasoning({ meta }: { meta?: ModelMeta | null }) {
  if (!meta) return unknown;
  const r = meta.reasoning;
  if (!r) return <span className="text-muted-foreground">No</span>;
  let short: string;
  let detail: string;
  if (r.fixed) {
    short = `Fixed ${LEVEL_NAMES[r.fixed] ?? r.fixed}`;
    detail = `This variant always runs at ${LEVEL_NAMES[r.fixed] ?? r.fixed}; the level in a request is ignored.`;
  } else if (!r.levels.length) {
    short = "Yes";
    detail = "The model reasons, but the source lists no adjustable levels. Keiko passes the requested level on as is.";
  } else {
    const named = r.levels.map((l) => LEVEL_NAMES[l] ?? l);
    const [first = "", last = first] = [named[0], named[named.length - 1]];
    short = named.length === 1 ? first : `${first} to ${last}`;
    detail = `Accepts ${named.join(", ")}.${r.levels.includes("none") ? " Can turn reasoning off." : " Cannot turn reasoning off."}${r.default ? ` Default ${LEVEL_NAMES[r.default] ?? r.default}.` : ""} Other levels are moved to the nearest one.`;
  }
  const guessed = maker(meta, "reasoning", "reasoning_levels");
  if (guessed) detail += " These levels are the model maker's; this provider may accept fewer.";
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span tabIndex={0} className="rounded-sm whitespace-nowrap outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50">
          {guessed && approx}
          <Tag>{short}</Tag>
          <span className="sr-only"> {detail}</span>
        </span>
      </TooltipTrigger>
      <TooltipContent className="max-w-72">{detail}</TooltipContent>
    </Tooltip>
  );
}

/** Input limit, with where the figure came from and the output limit in a tooltip. */
export function Context({ value, meta }: { value: number | null; meta?: ModelMeta | null }) {
  if (!value) return unknown;
  const fromMeta = meta?.context === value;
  const guessed = fromMeta && maker(meta, "context");
  let detail = fromMeta ? `Up to ${num(value)} tokens of input, from ${sourceName(meta?.src?.context)}.` : `Up to ${num(value)} tokens of input, set on this model.`;
  if (meta?.max_output) detail += ` The answer can add up to ${num(meta.max_output)} more.`;
  if (guessed) detail += " This is the model maker's limit; this provider may allow less.";
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span tabIndex={0} className="rounded-sm whitespace-nowrap tabular-nums outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50">
          {guessed && approx}
          {num(value)}
          <span className="sr-only"> input tokens. {detail}</span>
        </span>
      </TooltipTrigger>
      <TooltipContent className="max-w-72">{detail}</TooltipContent>
    </Tooltip>
  );
}
