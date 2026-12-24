import { expect, it } from "vitest";
import { stableStringify } from "../utils";

it("ignores key order and undefined fields but keeps array order and values significant", () => {
  const text = stableStringify({ b: [{ y: 1, x: 2 }], a: null, skipped: undefined });

  expect(text).toBe('{"a":null,"b":[{"x":2,"y":1}]}');
  expect(stableStringify({ a: null, b: [{ x: 2, y: 1 }] })).toBe(text);
  expect(stableStringify([1, 2])).not.toBe(stableStringify([2, 1]));
  expect(stableStringify({ a: 1 })).not.toBe(stableStringify({ a: "1" }));
});
