/** Prices in US dollars per million tokens, as the gateway's price table gives them. */
export type BudgetPrice = { input: number; output: number; cached: number };

/** How a budget is spent: `input` is the share of all tokens that are input, `cached` the share of input that is read from the cache. Both run from 0 to 1. */
export type Mix = { input: number; cached: number };

/** Tokens one budget buys at one mix. The three amounts are bought together, not each with the whole budget. */
export type Split = {
  input: number;
  cached: number;
  output: number;
  total: number;
  cost: number;
  perMillion: number;
};

/** A named mix that fills the form, which can then be changed by hand. */
export type Preset = { id: string; label: string; hint: string; mix: Mix };

export const presets: readonly Preset[] = [
  {
    id: "agent",
    label: "Coding agent",
    hint: "99% input, 80% of it cached",
    mix: { input: 0.99, cached: 0.8 },
  },
  {
    id: "rag",
    label: "Long documents",
    hint: "95% input, 30% of it cached",
    mix: { input: 0.95, cached: 0.3 },
  },
  {
    id: "chat",
    label: "Chat",
    hint: "75% input, nothing cached",
    mix: { input: 0.75, cached: 0 },
  },
  {
    id: "even",
    label: "Even",
    hint: "50% input, nothing cached",
    mix: { input: 0.5, cached: 0 },
  },
  {
    id: "writing",
    label: "Writing",
    hint: "20% input, nothing cached",
    mix: { input: 0.2, cached: 0 },
  },
];

const clamp = (n: number) => (Number.isFinite(n) ? Math.min(Math.max(n, 0), 1) : 0);

/** Price of a cached input token. A model with no cached price is billed at its input price, as the gateway does. */
export const cachedPrice = (p: BudgetPrice) => (p.cached > 0 ? p.cached : p.input);

/** Dollars for a million tokens at this mix. */
export function blended(p: BudgetPrice, mix: Mix) {
  const input = clamp(mix.input);
  const cached = clamp(mix.cached);
  return input * (1 - cached) * p.input + input * cached * cachedPrice(p) + (1 - input) * p.output;
}

/**
 * Splits a budget into input, cached input and output tokens at one mix. Each amount is
 * rounded down to a whole token, so the cost stays within the budget. Returns null when the budget isn't a
 * positive number, and `total: Infinity` when the mix costs nothing at these prices.
 */
export function split(budget: number, p: BudgetPrice, mix: Mix): Split | null {
  if (!Number.isFinite(budget) || budget <= 0) return null;
  const input = clamp(mix.input);
  const cached = clamp(mix.cached);
  const perMillion = blended(p, { input, cached });
  if (perMillion <= 0)
    return {
      input: Infinity,
      cached: Infinity,
      output: Infinity,
      total: Infinity,
      cost: 0,
      perMillion: 0,
    };
  const all = (budget / perMillion) * 1e6;
  const down = (n: number) => Math.floor(n + 1e-6);
  const parts = {
    input: down(all * input * (1 - cached)),
    cached: down(all * input * cached),
    output: down(all * (1 - input)),
  };
  const cost = (parts.input * p.input + parts.cached * cachedPrice(p) + parts.output * p.output) / 1e6;
  return {
    ...parts,
    total: parts.input + parts.cached + parts.output,
    cost,
    perMillion,
  };
}
