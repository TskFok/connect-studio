import { describe, it, expect } from "vitest";
import { SSEParser } from "./sse";

describe("SSEParser", () => {
  it("解析单个完整事件", () => {
    const parser = new SSEParser();
    const events: Array<{ event?: string; data?: string; id?: string }> = [];
    parser.parse("event: message\ndata: hello\n\n", (e) => events.push(e));
    expect(events).toHaveLength(1);
    expect(events[0]).toEqual({ event: "message", data: "hello" });
  });

  it("解析多个事件", () => {
    const parser = new SSEParser();
    const events: Array<{ event?: string; data?: string; id?: string }> = [];
    parser.parse(
      "data: first\n\ndata: second\n\n",
      (e) => events.push(e)
    );
    expect(events).toHaveLength(2);
    expect(events[0].data).toBe("first");
    expect(events[1].data).toBe("second");
  });

  it("跨 chunk 缓冲", () => {
    const parser = new SSEParser();
    const events: Array<{ event?: string; data?: string; id?: string }> = [];
    parser.parse("data: hel", (e) => events.push(e));
    expect(events).toHaveLength(0);
    parser.parse("lo\n\n", (e) => events.push(e));
    expect(events).toHaveLength(1);
    expect(events[0].data).toBe("hello");
  });

  it("flush 剩余 buffer", () => {
    const parser = new SSEParser();
    const events: Array<{ event?: string; data?: string; id?: string }> = [];
    parser.parse("data: pending", (e) => events.push(e));
    expect(events).toHaveLength(0);
    parser.flush((e) => events.push(e));
    expect(events).toHaveLength(1);
    expect(events[0].data).toBe("pending");
  });
});

describe('SSE 行尾与字段', () => {
  it.each(['\n', '\r\n', '\r'])('逐字符输入仍能处理 %j 行尾与心跳', (eol) => {
    const parser = new SSEParser();
    const events: unknown[] = [];
    const stream = [': ping', '', 'id: 42', 'event: update', 'data:   first  ', 'data: second ', '',
      'id: invalid\0id', 'data:', '', ''].join(eol);
    for (const c of stream) parser.parse(c, e => events.push(e));
    expect(events).toEqual([
      { id: '42', event: 'update', data: '  first  \nsecond ' },
      { id: '42', data: '' },
    ]);
  });

  it('跨块 CRLF 不提前派发，空行后连续事件各派发一次', () => {
    const parser = new SSEParser();
    const events: unknown[] = [];
    parser.parse('data: one\r', e => events.push(e));
    parser.parse('\n', e => events.push(e));
    expect(events).toEqual([]);
    parser.parse('\r\ndata: two\r\n\r\n', e => events.push(e));
    expect(events).toEqual([{ data: 'one' }, { data: 'two' }]);
  });
});
