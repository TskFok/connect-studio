import { describe, expect, it } from "vitest";
import {
  formatSqlIoBytes,
  sqlIoProgressPercent,
} from "../utils/sqlIoProgress";

describe("sqlIoProgressPercent", () => {
  it("total<=0 且无有效字节进度时应为 undefined", () => {
    expect(sqlIoProgressPercent({ current: 0, total: 0 })).toBeUndefined();
    expect(
      sqlIoProgressPercent({
        current: 0,
        total: 0,
        bytes_read: 0,
        bytes_total: 0,
      })
    ).toBeUndefined();
    expect(sqlIoProgressPercent(null)).toBeUndefined();
  });

  it("应按 current/total 计算百分比", () => {
    expect(sqlIoProgressPercent({ current: 1, total: 4 })).toBe(25);
    expect(sqlIoProgressPercent({ current: 4, total: 4 })).toBe(100);
  });

  it("流式导入 total=0 时应按 bytes_read/bytes_total 计算百分比", () => {
    expect(
      sqlIoProgressPercent({
        current: 50,
        total: 0,
        bytes_read: 256 * 1024,
        bytes_total: 1024 * 1024,
      })
    ).toBe(25);
    expect(
      sqlIoProgressPercent({
        current: 100,
        total: 0,
        bytes_read: 2048,
        bytes_total: 1024,
      })
    ).toBe(100);
  });
});

describe("formatSqlIoBytes", () => {
  it("应正确格式化 B / KB / MB / GB", () => {
    expect(formatSqlIoBytes(512)).toBe("512 B");
    expect(formatSqlIoBytes(1536)).toBe("1.5 KB");
    expect(formatSqlIoBytes(5 * 1024 * 1024)).toBe("5.0 MB");
    expect(formatSqlIoBytes(1.5 * 1024 * 1024 * 1024)).toBe("1.50 GB");
  });
});
