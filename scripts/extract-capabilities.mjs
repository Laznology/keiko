/**
 * Static extractor for 9router's model limits: per-model `contextLength` in the provider
 * registry, and the exact entries of `PROVIDER_CAPABILITIES` and `MODEL_CAPABILITIES` in
 * `open-sse/providers/capabilities.js`. Like `extract-catalog.mjs` it parses with acorn
 * and evaluates literals only, never running the source; top-level constants and object
 * spreads inside the same file are resolved. Name patterns and the 200,000 default are
 * left out on purpose, because they are guesses, not stated limits.
 *
 * Usage: node scripts/extract-capabilities.mjs <9router-repo> <output-dir>
 */
import * as acorn from "acorn";
import fs from "node:fs";
import path from "node:path";

const [, , repo, outDir] = process.argv;

/** Keys kept from a capability entry. */
const KEEP = ["contextWindow", "maxOutput", "vision", "pdf", "audioInput", "videoInput", "imageOutput", "audioOutput", "reasoning", "thinkingLevels", "thinkingCanDisable", "thinkingFormat"];

/** Evaluates a literal expression, resolving identifiers from `scope` and spreading objects and arrays. */
function lit(n, scope) {
  if (!n) return undefined;
  switch (n.type) {
    case "Literal":
      return n.value;
    case "Identifier":
      return scope.get(n.name);
    case "TemplateLiteral":
      return n.expressions.length ? undefined : n.quasis.map((q) => q.value.cooked).join("");
    case "ArrayExpression": {
      const out = [];
      for (const e of n.elements) {
        if (e?.type === "SpreadElement") {
          const v = lit(e.argument, scope);
          if (Array.isArray(v)) out.push(...v);
        } else {
          const v = lit(e, scope);
          if (v !== undefined) out.push(v);
        }
      }
      return out;
    }
    case "ObjectExpression": {
      const o = {};
      for (const p of n.properties) {
        if (p.type === "SpreadElement") {
          const v = lit(p.argument, scope);
          if (v && typeof v === "object" && !Array.isArray(v)) Object.assign(o, v);
          continue;
        }
        if (p.type !== "Property" || p.computed) continue;
        const k = p.key.type === "Identifier" ? p.key.name : p.key.value;
        const v = lit(p.value, scope);
        if (v !== undefined) o[k] = v;
      }
      return o;
    }
    case "UnaryExpression": {
      const v = lit(n.argument, scope);
      return n.operator === "-" && typeof v === "number" ? -v : undefined;
    }
    case "BinaryExpression": {
      const a = lit(n.left, scope);
      const b = lit(n.right, scope);
      if (typeof a === "number" && typeof b === "number") return { "*": a * b, "+": a + b, "-": a - b, "/": a / b }[n.operator];
      return undefined;
    }
    default:
      return undefined;
  }
}

/** Top-level `const` values of a module, in source order. */
function constants(file) {
  const ast = acorn.parse(fs.readFileSync(file, "utf8"), { ecmaVersion: "latest", sourceType: "module" });
  const scope = new Map();
  for (const s of ast.body) {
    const decl = s.type === "ExportNamedDeclaration" ? s.declaration : s;
    if (decl?.type !== "VariableDeclaration") continue;
    for (const d of decl.declarations) if (d.id.type === "Identifier") scope.set(d.id.name, lit(d.init, scope));
  }
  return scope;
}

function pick(caps) {
  const out = {};
  for (const k of KEEP) if (caps?.[k] !== undefined) out[k] = caps[k];
  return out;
}

const scope = constants(path.join(repo, "open-sse/providers/capabilities.js"));
const providerCaps = {};
for (const [provider, models] of Object.entries(scope.get("PROVIDER_CAPABILITIES") ?? {})) {
  for (const [model, caps] of Object.entries(models ?? {})) {
    const c = pick(caps);
    if (Object.keys(c).length) providerCaps[`${provider}/${model}`] = c;
  }
}
const modelCaps = {};
for (const [model, caps] of Object.entries(scope.get("MODEL_CAPABILITIES") ?? {})) {
  const c = pick(caps);
  if (Object.keys(c).length) modelCaps[model] = c;
}

const registry = {};
const regDir = path.join(repo, "open-sse/providers/registry");
for (const f of fs.readdirSync(regDir).sort()) {
  if (!f.endsWith(".js") || f === "index.js") continue;
  const ast = acorn.parse(fs.readFileSync(path.join(regDir, f), "utf8"), { ecmaVersion: "latest", sourceType: "module" });
  const d = ast.body.find((s) => s.type === "ExportDefaultDeclaration");
  const p = d && lit(d.declaration, new Map());
  if (!p?.id) continue;
  for (const m of p.models ?? []) if (m?.id && Number.isFinite(m.contextLength)) registry[`${p.id}/${m.id}`] = m.contextLength;
}

const out = { source: "9router open-sse/providers (static extraction)", registry_context: registry, provider_caps: providerCaps, model_caps: modelCaps };
fs.writeFileSync(path.join(outDir, "router_caps.json"), JSON.stringify(out));
console.log(`registry=${Object.keys(registry).length} provider_caps=${Object.keys(providerCaps).length} model_caps=${Object.keys(modelCaps).length}`);
