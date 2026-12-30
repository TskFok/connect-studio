import { createElement } from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { SearchInput } from "../components/common/SearchInput";
import { readSafeInputValue, sanitizeQuotes } from "../../../utils/safeInput";

describe("sanitizeQuotes", () => {
  it("空字符串不变", () => {
    expect(sanitizeQuotes("")).toBe("");
  });

  it("无弯引号的字符串不变", () => {
    expect(sanitizeQuotes('hello "world"')).toBe('hello "world"');
    expect(sanitizeQuotes("it's fine")).toBe("it's fine");
  });

  it("左双弯引号 → 直双引号", () => {
    expect(sanitizeQuotes("\u201Chello")).toBe('"hello');
  });

  it("右双弯引号 → 直双引号", () => {
    expect(sanitizeQuotes("hello\u201D")).toBe('hello"');
  });

  it("左右双弯引号同时替换", () => {
    expect(sanitizeQuotes("\u201Chello\u201D")).toBe('"hello"');
  });

  it("左单弯引号 → 直单引号", () => {
    expect(sanitizeQuotes("\u2018hello")).toBe("'hello");
  });

  it("右单弯引号 → 直单引号", () => {
    expect(sanitizeQuotes("hello\u2019")).toBe("hello'");
  });

  it("混合弯引号全部替换", () => {
    expect(sanitizeQuotes("\u201Cname\u201D = \u2018value\u2019")).toBe(
      '"name" = \'value\''
    );
  });

  it("普通直引号不受影响", () => {
    const input = "SELECT * FROM `users` WHERE name = 'test'";
    expect(sanitizeQuotes(input)).toBe(input);
  });
});

describe("readSafeInputValue", () => {
  it.each(["input", "textarea"] as const)(
    "%s 中的弯引号就地还原为直引号，并保持光标位置",
    (tag) => {
      const field = document.createElement(tag);
      field.value = "a = \u201Cx\u201D and b";
      field.setSelectionRange(5, 5);
      expect(readSafeInputValue(field)).toBe('a = "x" and b');
      expect(field.value).toBe('a = "x" and b');
      expect(field.selectionStart).toBe(5);
    }
  );

  it("无弯引号时原样返回，不改写输入框", () => {
    const input = document.createElement("input");
    input.value = "normal text";
    input.setSelectionRange(3, 6);
    expect(readSafeInputValue(input)).toBe("normal text");
    expect([input.selectionStart, input.selectionEnd]).toEqual([3, 6]);
  });
});

describe("输入框的自动处理", () => {
  it.each([
    ["Input", Input],
    ["Textarea", Textarea],
  ] as const)("%s 关闭自动大写、自动纠正与拼写检查", (_, Field) => {
    render(createElement(Field as typeof Input, { "aria-label": "字段" }));
    const field = screen.getByRole("textbox", { name: "字段" });
    expect(field).toHaveAttribute("autocapitalize", "none");
    expect(field).toHaveAttribute("autocorrect", "off");
    expect(field).toHaveAttribute("spellcheck", "false");
  });

  it("搜索框的弯引号还原为直引号", () => {
    const onChange = vi.fn();
    render(
      createElement(SearchInput, { "aria-label": "搜索", value: "", onChange })
    );
    fireEvent.change(screen.getByRole("textbox", { name: "搜索" }), {
      target: { value: "\u201Cname\u201D" },
    });
    expect(onChange).toHaveBeenCalledWith('"name"');
  });
});
