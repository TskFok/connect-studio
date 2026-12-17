import { expect, it } from "vitest";

it("两种 DOM 存储各自独立，每次运行前均为空", { repeats: 1 }, () => {
  for (const name of ["localStorage", "sessionStorage"] as const) {
    expect(window[name]).toBeInstanceOf(Storage);
    expect(window[name]).toBe(globalThis[name]);
    expect(window[name].getItem("probe")).toBeNull();
    window[name].setItem("probe", name);
    expect(globalThis[name].getItem("probe")).toBe(name);
  }
});
