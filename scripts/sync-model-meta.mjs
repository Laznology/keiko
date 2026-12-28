/**
 * Builds `catalog/model_meta.json`: context window, output limit, input and output
 * modalities, and reasoning levels for the catalog's models.
 *
 * The data comes from LiteLLM's maintained model list (MIT licence), which records
 * each provider's published limits. A model is matched first under the provider that
 * actually serves it, then under the company that makes it. A value that the list
 * does not have stays empty, so the dashboard shows it as unknown instead of a guess.
 *
 * Models served through the ChatGPT sign-in (provider `codex`) use OpenAI's own Codex
 * model list instead (Apache-2.0): the ChatGPT plan's context window, the `[1m]`
 * variant's larger window, input modalities and the reasoning levels the Codex backend
 * accepts. Codex's client-side modes `ultra` and `persistent` are left out, because the
 * Codex client turns them into another level or setting before it sends a request.
 *
 * Usage: node scripts/sync-model-meta.mjs [litellm-json] [codex-models-json]
 */
import fs from "node:fs";
import path from "node:path";

const SOURCE_URL = "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const CODEX_URL = "https://raw.githubusercontent.com/openai/codex/main/codex-rs/models-manager/models.json";
const root = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const arg = process.argv[2] ?? SOURCE_URL;
const codexArg = process.argv[3] ?? CODEX_URL;

/** Keiko provider id → LiteLLM provider names that serve the same models, best first. */
const SERVED_BY = {
  codex: ["chatgpt", "openai"],
  openai: ["openai"],
  "chatgpt-web": ["chatgpt", "openai"],
  anthropic: ["anthropic"],
  claude: ["anthropic"],
  gemini: ["gemini", "vertex_ai-language-models"],
  "gemini-cli": ["gemini", "vertex_ai-language-models"],
  "google-ai-plan": ["gemini", "vertex_ai-language-models"],
  vertex: ["vertex_ai-language-models", "vertex_ai", "gemini"],
  "vertex-partner": ["vertex_ai-anthropic_models", "vertex_ai-mistral_models", "vertex_ai-llama_models", "vertex_ai-deepseek_models", "vertex_ai-qwen_models"],
  groq: ["groq"],
  cerebras: ["cerebras"],
  deepseek: ["deepseek"],
  mistral: ["mistral"],
  xai: ["xai"],
  "grok-cli": ["xai"],
  openrouter: ["openrouter"],
  together: ["together_ai"],
  fireworks: ["fireworks_ai"],
  nvidia: ["nvidia_nim"],
  sambanova: ["sambanova"],
  nebius: ["nebius"],
  hyperbolic: ["hyperbolic"],
  featherless: ["featherless_ai"],
  cohere: ["cohere_chat", "cohere"],
  perplexity: ["perplexity"],
  github: ["github_copilot"],
  minimax: ["minimax"],
  kimi: ["moonshot"],
  glm: ["zai"],
  qwencloud: ["qwencloud", "dashscope"],
  "volcengine-ark": ["volcengine"],
  "voyage-ai": ["voyage"],
  "cloudflare-ai": ["cloudflare"],
  ollama: ["ollama", "ollama_chat"],
  "opencode-go": ["opencode_go"],
  opencode: ["opencode"],
  "opencode-zen": ["opencode"],
  "vercel-ai-gateway": ["vercel_ai_gateway"],
  "xiaomi-mimo": ["xiaomi_mimo"],
  tencent: ["tencent"],
  bedrock: ["bedrock_converse", "bedrock"],
  deepgram: ["deepgram"],
  elevenlabs: ["elevenlabs"],
  assemblyai: ["assemblyai"],
  recraft: ["recraft"],
  runwayml: ["runwayml"],
  "stability-ai": ["stability"],
  "black-forest-labs": ["black_forest_labs"],
  "fal-ai": ["fal_ai"],
  nace: ["nace"],
  morph: ["morph"],
};

/** Companies that make models, in the order their own listing is trusted for a model served elsewhere. */
const MAKERS = ["openai", "anthropic", "gemini", "vertex_ai-language-models", "xai", "mistral", "deepseek", "moonshot", "zai", "minimax", "dashscope", "qwencloud", "cohere_chat", "xiaomi_mimo", "meta_llama", "voyage", "jina_ai"];

/** Effort levels in order, from no reasoning to the most. */
const ORDER = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

const EFFORT_SUFFIX = new Set(["none", "minimal", "low", "medium", "high", "xhigh", "max"]);
const VARIANT_SUFFIX = new Set(["thinking", "agentic", "review", "1m", "fast", "preview", "free", "latest"]);

/**
 * The model behind a variant name. Routers publish one model several times with a
 * suffix such as `-thinking`, `-1m`, `[1m]`, a fixed effort like `-high`, or a date;
 * all of these share the base model's limits. A fixed effort is returned too.
 */
function variant(id) {
  let base = id.toLowerCase().replace(/\[[^\]]*\]$/, "").replace(/:(free|beta|thinking|latest)$/, "");
  let effort;
  for (;;) {
    const m = base.match(/^(.*[^-])-([a-z0-9]+)$/);
    if (!m) break;
    if (EFFORT_SUFFIX.has(m[2]) && !effort) effort = m[2];
    else if (!VARIANT_SUFFIX.has(m[2]) && !/^20\d{6}$/.test(m[2])) break;
    base = m[1];
  }
  return { base, effort };
}

/** Lower-cased last path segment of the base model, with dots read as dashes. */
function family(id) {
  return variant(id.split("/").pop()).base.replaceAll(".", "-");
}

/** What the model takes in, from LiteLLM's own fields. */
function inputs(v) {
  const set = new Set(v.supported_modalities ?? []);
  if (!v.supported_modalities) {
    if (["chat", "responses", "completion", "embedding", "rerank", "moderation"].includes(v.mode)) set.add("text");
    if (["image_generation", "image_edit", "audio_speech", "video_generation"].includes(v.mode)) set.add("text");
    if (v.mode === "audio_transcription") set.add("audio");
    if (v.supports_vision) set.add("image");
    if (v.supports_audio_input) set.add("audio");
    if (v.supports_video_input) set.add("video");
  }
  if (v.supports_pdf_input) set.add("pdf");
  return [...set];
}

/** What the model gives back. */
function outputs(v) {
  if (v.supported_output_modalities) return [...v.supported_output_modalities];
  const by = { chat: ["text"], responses: ["text"], completion: ["text"], audio_transcription: ["text"], embedding: ["embedding"], image_generation: ["image"], image_edit: ["image"], audio_speech: ["audio"], video_generation: ["video"], rerank: ["ranking"], moderation: ["moderation"] }[v.mode];
  const out = new Set(by ?? []);
  if (v.supports_audio_output) out.add("audio");
  return [...out];
}

/**
 * Reasoning levels the provider accepts. An explicit list wins; otherwise the
 * standard low, medium and high, widened or narrowed by the per-level flags. A model
 * that reasons but has no level flags gets an empty list: it thinks, but the data
 * does not say which levels it takes.
 */
function reasoning(v) {
  if (!v.supports_reasoning && !v.reasoning_effort_levels?.length) return null;
  let levels = [];
  if (Array.isArray(v.reasoning_effort_levels) && v.reasoning_effort_levels.length) {
    levels = v.reasoning_effort_levels.filter((l) => ORDER.includes(l));
  } else if (Object.keys(v).some((k) => /^supports_(none|minimal|low|xhigh|max)_reasoning_effort$/.test(k))) {
    levels = ["low", "medium", "high"];
    if (v.supports_low_reasoning_effort === false) levels = levels.filter((l) => l !== "low");
    for (const l of ["none", "minimal", "xhigh", "max"]) if (v[`supports_${l}_reasoning_effort`]) levels.push(l);
  }
  levels = ORDER.filter((l) => levels.includes(l));
  const r = { levels };
  if (ORDER.includes(v.default_reasoning_effort)) r.default = v.default_reasoning_effort;
  if (v.supports_adaptive_thinking) r.adaptive = true;
  if (v.thinking_always_on) r.always_on = true;
  return r;
}

/**
 * What one LiteLLM entry says, as a partial record. `context` is the input limit
 * (`max_input_tokens`): the most tokens the prompt can hold, with the answer's limit in
 * `max_output`. `reasoning` is `null` when the entry says the model does not reason.
 */
function fromLiteLLM(v) {
  const m = {};
  if (Number.isFinite(v.max_input_tokens)) m.context = v.max_input_tokens;
  else if (Number.isFinite(v.max_tokens) && ["chat", "responses", "embedding"].includes(v.mode)) m.context = v.max_tokens;
  if (Number.isFinite(v.max_output_tokens)) m.max_output = v.max_output_tokens;
  const i = inputs(v);
  const o = outputs(v);
  if (i.length) m.input = i;
  if (o.length) m.output = o;
  m.reasoning = reasoning(v);
  return m;
}

/**
 * What a 9router capability entry says. Its `contextWindow` is the prompt limit the
 * router enforces (9router fills it from a provider's `maxInputTokens` where it has one).
 * Modalities and reasoning count only when the entry names them, because 9router's
 * defaults are guesses.
 */
function fromRouter(c) {
  const m = {};
  if (Number.isFinite(c.contextWindow)) m.context = c.contextWindow;
  if (Number.isFinite(c.maxOutput)) m.max_output = c.maxOutput;
  if (["vision", "pdf", "audioInput", "videoInput"].some((k) => k in c)) {
    m.input = ["text", c.vision && "image", c.audioInput && "audio", c.videoInput && "video", c.pdf && "pdf"].filter(Boolean);
  }
  if (["imageOutput", "audioOutput"].some((k) => k in c)) m.output = ["text", c.imageOutput && "image", c.audioOutput && "audio"].filter(Boolean);
  if ("reasoning" in c) {
    if (!c.reasoning) m.reasoning = null;
    else {
      let levels = Array.isArray(c.thinkingLevels) ? ORDER.filter((l) => c.thinkingLevels.includes(l)) : [];
      if (c.thinkingCanDisable === false) levels = levels.filter((l) => l !== "none");
      m.reasoning = { levels };
      if (c.thinkingCanDisable === false) m.reasoning.always_on = true;
      if (c.thinkingFormat === "claude-adaptive") m.reasoning.adaptive = true;
    }
  }
  return m;
}

const FIELDS = ["context", "max_output", "input", "output", "reasoning"];

/**
 * Merges partial records field by field, most specific first. `src` names the source of
 * each field; `maker` lists the fields that came from the model maker's figure rather
 * than from the provider that serves the model. Some sources publish the whole window
 * (prompt plus answer) instead of the input limit; when a figure equals another source's
 * input limit plus its output limit, the input limit is kept, so every row means the same.
 */
function merge(cands) {
  const out = { src: {} };
  const maker = [];
  for (const f of FIELDS) {
    const c = cands.find((x) => x.rec[f] !== undefined);
    if (!c) continue;
    if (c.rec[f] !== null) out[f] = c.rec[f];
    out.src[f] = c.tag;
    if (c.maker) maker.push(f);
  }
  if (out.reasoning && !out.reasoning.levels.length) {
    const withLevels = cands.find((x) => x.rec.reasoning?.levels?.length);
    if (withLevels) {
      out.reasoning = { ...withLevels.rec.reasoning, ...out.reasoning, levels: withLevels.rec.reasoning.levels };
      if (out.reasoning.always_on) out.reasoning.levels = out.reasoning.levels.filter((l) => l !== "none");
      out.src.reasoning_levels = withLevels.tag;
      if (withLevels.maker && !maker.includes("reasoning")) maker.push("reasoning_levels");
    }
  }
  const split = cands.find((x) => x.tag.startsWith("litellm:") && Number.isFinite(x.rec.context) && Number.isFinite(x.rec.max_output) && x.rec.context + x.rec.max_output === out.context);
  if (split) {
    out.context = split.rec.context;
    out.src.context += " (window minus output)";
  }
  if (maker.length) out.maker = maker;
  return Object.keys(out.src).length ? out : null;
}

const read = async (src) => (src.startsWith("http") ? await (await fetch(src)).text() : fs.readFileSync(src, "utf8"));
const raw = await read(arg);
const codexModels = new Map(JSON.parse(await read(codexArg)).models.map((m) => [m.slug, m]));
const data = JSON.parse(raw);
delete data.sample_spec;

/** Model name the Codex backend receives, as `upstream_model` in `codex.rs` derives it. */
function codexSlug(id) {
  const m = id.replace(/\[1m\]$/, "");
  return m === "codex-auto-review" ? m : m.replace(/-review$/, "");
}

/**
 * What the Codex model list says: `context_window` for the plain model and
 * `max_context_window` for the `[1m]` variant. Both are input limits: with the 128K
 * output they add up to the windows OpenAI publishes (272K + 128K = 400K, 872K + 128K =
 * 1M). The output limit itself is not in the list.
 */
function fromCodex(id) {
  const c = codexModels.get(codexSlug(id));
  if (!c) return null;
  const m = {};
  const ctx = id.endsWith("[1m]") ? (c.max_context_window ?? c.context_window) : c.context_window;
  if (Number.isFinite(ctx)) m.context = ctx;
  if (c.input_modalities?.length) m.input = [...c.input_modalities];
  m.output = ["text"];
  const levels = ORDER.filter((l) => (c.supported_reasoning_levels ?? []).some((x) => x.effort === l));
  m.reasoning = levels.length ? { levels } : null;
  if (levels.length && ORDER.includes(c.default_reasoning_level)) m.reasoning.default = c.default_reasoning_level;
  return { rec: m, tag: `codex-models:${c.slug}`, slug: c.slug };
}

/** `provider\u0000tail` → key, where tail is the key without its provider prefix. */
const served = new Map();
/** family → { key, rank } for the maker's own listing. */
const makers = new Map();
for (const [key, v] of Object.entries(data)) {
  if (!v || typeof v !== "object" || !v.litellm_provider) continue;
  const p = v.litellm_provider;
  const parts = key.split("/");
  const tails = new Set([key, parts.slice(1).join("/"), parts.at(-1)].filter(Boolean).map((t) => t.toLowerCase()));
  for (const t of tails) {
    const k = `${p}\u0000${t}`;
    if (!served.has(k)) served.set(k, key);
  }
  const rank = MAKERS.indexOf(p);
  if (rank >= 0) {
    const f = family(key);
    const cur = makers.get(f);
    if (!cur || rank < cur.rank || (rank === cur.rank && key.length < cur.key.length)) makers.set(f, { key, rank });
  }
}

/** The LiteLLM entry for a model under the provider that serves it. */
function served_entry(provider, model) {
  const id = model.toLowerCase();
  const base = variant(id).base;
  for (const p of SERVED_BY[provider] ?? []) {
    for (const t of [id, id.replace(/\[[^\]]*\]$/, ""), base, base.split("/").pop()]) {
      const key = served.get(`${p}\u0000${t}`);
      if (key) return key;
    }
  }
  return null;
}

const router = JSON.parse(fs.readFileSync(path.join(root, "catalog/router_caps.json"), "utf8"));
/** 9router's exact canonical entries, by model id and by family. */
const routerModel = new Map();
for (const [id, c] of Object.entries(router.model_caps)) {
  routerModel.set(id.toLowerCase(), c);
  if (!routerModel.has(`f:${family(id)}`)) routerModel.set(`f:${family(id)}`, c);
}

/** Every source for one catalog model, most specific first. */
function candidates(provider, model) {
  const out = [];
  if (provider === "codex") {
    const c = fromCodex(model);
    if (c) out.push(c);
  }
  const key = `${provider}/${model}`;
  if (Number.isFinite(router.registry_context[key])) out.push({ rec: { context: router.registry_context[key] }, tag: `9router-registry:${key}` });
  if (router.provider_caps[key]) out.push({ rec: fromRouter(router.provider_caps[key]), tag: `9router-caps:${key}` });
  const lk = served_entry(provider, model);
  if (lk) out.push({ rec: fromLiteLLM(data[lk]), tag: `litellm:${lk}` });
  const rm = routerModel.get(model.toLowerCase()) ?? routerModel.get(`f:${family(model)}`);
  if (rm) out.push({ rec: fromRouter(rm), tag: "9router-model", maker: true });
  const mk = makers.get(family(model));
  if (mk) out.push({ rec: fromLiteLLM(data[mk.key]), tag: `litellm:${mk.key}`, maker: true });
  return out;
}

const providers = JSON.parse(fs.readFileSync(path.join(root, "catalog/providers.json"), "utf8"));
const models = {};
const bySource = {};
let total = 0;
let unknown = 0;
for (const p of providers) {
  for (const m of p.models) {
    total += 1;
    const rec = merge(candidates(p.id, m.id));
    if (!rec) {
      unknown += 1;
      continue;
    }
    const fixed = variant(m.id).effort;
    if (fixed && rec.reasoning) rec.reasoning = { ...rec.reasoning, fixed };
    const kind = !rec.src.context ? "no_context" : (rec.maker ?? []).includes("context") ? "maker" : rec.src.context.split(":")[0];
    bySource[kind] = (bySource[kind] ?? 0) + 1;
    models[`${p.id}/${m.id}`] = rec;
  }
}

/** Maker figures by family, for custom and imported models: 9router's canonical entry first, then LiteLLM. */
const families = {};
const names = new Set([...makers.keys(), ...[...routerModel.keys()].filter((k) => k.startsWith("f:")).map((k) => k.slice(2))]);
for (const f of [...names].sort()) {
  const cands = [];
  const rm = routerModel.get(`f:${f}`);
  if (rm) cands.push({ rec: fromRouter(rm), tag: "9router-model", maker: true });
  const mk = makers.get(f);
  if (mk) cands.push({ rec: fromLiteLLM(data[mk.key]), tag: `litellm:${mk.key}`, maker: true });
  const rec = merge(cands);
  if (rec) families[f] = rec;
}

const out = {
  source: { name: "LiteLLM model_prices_and_context_window.json", url: SOURCE_URL, license: "MIT", synced_at: new Date().toISOString().slice(0, 10) },
  codex_source: { name: "OpenAI Codex models.json", url: CODEX_URL, license: "Apache-2.0" },
  router_source: { name: "9router open-sse/providers", license: "MIT" },
  stats: { catalog_models: total, context_by_source: bySource, unknown },
  models,
  families,
};
fs.writeFileSync(path.join(root, "catalog/model_meta.json"), JSON.stringify(out));
console.log(JSON.stringify(out.stats), `families=${Object.keys(families).length}`, `bytes=${JSON.stringify(out).length}`);
