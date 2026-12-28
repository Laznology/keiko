import assert from "node:assert/strict";
import { test } from "node:test";
import { blended, presets, split } from "../src/lib/budget.ts";

const gpt = { input: 5, output: 30, cached: 0.5 };

test("one budget buys all three amounts together", () => {
  const s = split(10, gpt, { input: 0.75, cached: 0 });
  assert.ok(s);
  assert.equal(blended(gpt, { input: 0.75, cached: 0 }), 11.25);
  assert.equal(s.input + s.cached + s.output, s.total);
  assert.equal(s.input, 666_666);
  assert.equal(s.output, 222_222);
  assert.ok(s.cost <= 10 + 1e-9 && s.cost > 9.999);
});

test("the cache takes its share out of the input, not the output", () => {
  const s = split(100, gpt, { input: 0.99, cached: 0.8 });
  assert.ok(s);
  assert.ok(Math.abs(s.cached / (s.input + s.cached) - 0.8) < 1e-6);
  assert.ok(Math.abs((s.input + s.cached) / s.total - 0.99) < 1e-6);
  assert.ok(s.cost <= 100 + 1e-9);
});

test("no cached price bills cached input at the input price, as the gateway does", () => {
  const p = { input: 2, output: 8, cached: 0 };
  assert.equal(blended(p, { input: 1, cached: 1 }), 2);
});

test("an empty, zero or negative budget gives nothing", () => {
  assert.equal(split(0, gpt, presets[0]!.mix), null);
  assert.equal(split(-5, gpt, presets[0]!.mix), null);
  assert.equal(split(Number.NaN, gpt, presets[0]!.mix), null);
});

test("0% and 100% input put every token on one side", () => {
  const all = split(1, gpt, { input: 1, cached: 0 });
  const none = split(1, gpt, { input: 0, cached: 0.5 });
  assert.deepEqual([all?.input, all?.cached, all?.output], [200_000, 0, 0]);
  assert.deepEqual([none?.input, none?.cached, none?.output], [0, 0, 33_333]);
  const cachedOnly = split(1, gpt, { input: 1, cached: 1 });
  assert.deepEqual([cachedOnly?.input, cachedOnly?.cached, cachedOnly?.output], [0, 2_000_000, 0]);
});

test("shares outside 0 to 100% are held to the ends", () => {
  assert.deepEqual(split(1, gpt, { input: 1.5, cached: -1 }), split(1, gpt, { input: 1, cached: 0 }));
});

test("a very cheap model gives whole tokens within the budget", () => {
  const cheap = { input: 0.0001, output: 0.0004, cached: 0.00001 };
  const s = split(1000, cheap, { input: 0.99, cached: 0.8 });
  assert.ok(s && Number.isSafeInteger(s.total) && s.total > 1e12);
  assert.ok(s.cost <= 1000 * (1 + 1e-9));
});

test("a mix that costs nothing is unlimited, not a number", () => {
  const s = split(5, { input: 0, output: 0, cached: 0 }, { input: 0.5, cached: 0 });
  assert.equal(s?.total, Infinity);
  assert.equal(s?.cost, 0);
});
