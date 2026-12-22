// @vitest-environment node
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const terminalStyles = readFileSync(
  new URL("../index.css", import.meta.url),
  "utf8",
);

const sharedStyles = readFileSync(
  new URL("../../../styles/tailwind.css", import.meta.url),
  "utf8",
);

describe("terminal base border fallback styles", () => {
  it("使用 :where 保持零特异度，避免覆盖共享连接列表（connection-hub.css）的边框样式", () => {
    const borderFallbackMatch = terminalStyles.match(
      /([^{}]+)\{\s*border-width:\s*0;\s*border-style:\s*solid;\s*border-color:\s*hsl\(var\(--term-border\)\);\s*\}/,
    );

    expect(borderFallbackMatch).not.toBeNull();
    const rawSelectors = borderFallbackMatch![1]
      .replace(/\/\*[\s\S]*?\*\//g, "")
      .trim();

    // 不得出现裸露的类选择器 `.terminal-workspace-root *`（特异度 0,1,0 会压过先加载的 .cs-conn-card/.cs-conn-list-wrap）
    expect(rawSelectors).not.toMatch(
      /(?<!:where\([^)]*)\.terminal-workspace-root\s*\*/,
    );
    expect(rawSelectors).toContain(":where(");
    expect(rawSelectors).toContain(".terminal-workspace-root *");

    // 保留对 button 的 0,0,1 兜底，覆盖 main.css 中 `button { border: 0 }` 的 border-style: none，
    // 让 Tailwind 的 `border` 工具类在按钮上生效，同时仍低于 .cs-conn-btn (0,1,0)。
    expect(rawSelectors).toContain(
      ":where(.terminal-workspace-root) button",
    );
  });

  it("共享组件的 Portal 内容同样只提供零特异度兜底", () => {
    expect(sharedStyles).toContain(":where(.ui-portal, .ui-portal *)");
    expect(sharedStyles).toContain(":where(.ui-portal) button");
    expect(sharedStyles).not.toMatch(/(?<!:where\([^)]*)\.ui-portal\s*\*/);
  });
});
