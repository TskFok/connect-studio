import { describe, it, expect, vi } from "vitest";
import {
  buildUrl,
  buildDisplayUrl,
  buildDisplayUrlFromQueryFields,
  parseUrlToBaseAndParams,
  sendHttpRequest,
  cancelHttpRequest,
} from "./http";

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: invokeMock,
}));

describe('sendHttpRequest', () => {
  it('启用忽略证书校验时将设置传递给 Tauri 命令', async () => {
    invokeMock.mockResolvedValue({
      status: 200,
      status_text: 'OK',
      headers: { 'content-type': 'application/json' },
      body: '{"ok":true}',
      time_ms: 12,
    });

    const response = await sendHttpRequest({
      method: 'GET',
      url: 'https://expired.example.test',
      ignoreTlsCertificateErrors: true,
    });

    expect(response).toEqual({
      status: 200,
      statusText: 'OK',
      headers: { 'content-type': 'application/json' },
      body: '{"ok":true}',
      timeMs: 12,
    });
    expect(invokeMock).toHaveBeenCalledWith('http_request', {
      payload: expect.objectContaining({
        method: 'GET',
        url: 'https://expired.example.test',
        ignore_tls_certificate_errors: true,
      }),
    }, undefined);
  });
});

describe("buildUrl", () => {
  it("无参数时返回原 URL", () => {
    expect(buildUrl("https://api.example.com", {})).toBe(
      "https://api.example.com"
    );
  });

  it("添加单个参数", () => {
    expect(buildUrl("https://api.example.com", { foo: "bar" })).toBe(
      "https://api.example.com?foo=bar"
    );
  });

  it("添加多个参数", () => {
    expect(
      buildUrl("https://api.example.com", { a: "1", b: "2" })
    ).toMatch(/a=1.*b=2|b=2.*a=1/);
  });

  it("URL 已有查询字符串时追加", () => {
    const result = buildUrl("https://api.example.com?x=1", { y: "2" });
    expect(result).toContain("x=1");
    expect(result).toContain("y=2");
  });

  it("过滤空 key", () => {
    expect(
      buildUrl("https://api.example.com", { "": "ignored", foo: "bar" } as Record<string, string>)
    ).toBe("https://api.example.com?foo=bar");
  });
});

describe("buildDisplayUrl", () => {
  it("[0] 等字符保持原样不编码", () => {
    expect(buildDisplayUrl("https://api.example.com", { arr: "[0]" })).toBe(
      "https://api.example.com?arr=[0]"
    );
  });

  it("& 和 = 会被编码", () => {
    expect(buildDisplayUrl("https://api.example.com", { "a&b": "c=d" })).toBe(
      "https://api.example.com?a%26b=c%3Dd"
    );
  });

  it("base 以 ? 结尾时与 Params 表拼接不重复 &", () => {
    expect(
      buildDisplayUrl("https://api.example.com?", { foo: "bar" })
    ).toBe("https://api.example.com?foo=bar");
  });

  it("Record 无标志时空 value 不带 =", () => {
    expect(buildDisplayUrl("https://api.example.com", { foo: "" })).toBe(
      "https://api.example.com?foo"
    );
  });

  it("空 value 与有 value 的键并列时正确拼接", () => {
    expect(
      buildDisplayUrl("https://api.example.com", { a: "", b: "2" })
    ).toBe("https://api.example.com?a&b=2");
  });
});

describe("buildDisplayUrlFromQueryFields", () => {
  it("空 value 且无 queryEmptyShowsEquals 时不带 =", () => {
    expect(
      buildDisplayUrlFromQueryFields("https://api.example.com", [
        { key: "a", value: "", enabled: true },
      ])
    ).toBe("https://api.example.com?a");
  });

  it("空 value 且 queryEmptyShowsEquals 时保留 =", () => {
    expect(
      buildDisplayUrlFromQueryFields("https://api.example.com", [
        { key: "a", value: "", enabled: true, queryEmptyShowsEquals: true },
      ])
    ).toBe("https://api.example.com?a=");
  });

  it("trailingAmpersand 时在查询串末尾保留 &", () => {
    expect(
      buildDisplayUrlFromQueryFields(
        "https://api.example.com",
        [{ key: "a", value: "1", enabled: true }],
        { trailingAmpersand: true }
      )
    ).toBe("https://api.example.com?a=1&");
  });
});

describe("parseUrlToBaseAndParams", () => {
  it("解析无查询串的 URL", () => {
    const r = parseUrlToBaseAndParams("https://api.example.com/path");
    expect(r.base).toBe("https://api.example.com/path");
    expect(r.params).toEqual([]);
  });

  it("解析带单个参数的 URL", () => {
    const r = parseUrlToBaseAndParams("https://api.example.com?foo=bar");
    expect(r.base).toBe("https://api.example.com");
    expect(r.params).toEqual([{ key: "foo", value: "bar" }]);
  });

  it("解析带 path 的 URL", () => {
    const r = parseUrlToBaseAndParams("https://api.example.com/path?foo=bar");
    expect(r.base).toBe("https://api.example.com/path");
    expect(r.params).toEqual([{ key: "foo", value: "bar" }]);
  });

  it("解析带多个参数的 URL", () => {
    const r = parseUrlToBaseAndParams("https://api.example.com?a=1&b=2");
    expect(r.base).toBe("https://api.example.com");
    expect(r.params).toHaveLength(2);
    expect(r.params).toContainEqual({ key: "a", value: "1" });
    expect(r.params).toContainEqual({ key: "b", value: "2" });
  });

  it("无效 URL 时返回原输入和空 params", () => {
    const r = parseUrlToBaseAndParams("not-a-valid-url");
    expect(r.base).toBe("not-a-valid-url");
    expect(r.params).toEqual([]);
  });

  it("保留仅根路径时的尾部斜杠（便于在地址栏输入路径）", () => {
    const r = parseUrlToBaseAndParams("https://api.example.com/");
    expect(r.base).toBe("https://api.example.com/");
    expect(r.params).toEqual([]);
  });

  it("保留单独 ?（空查询）以便继续输入查询串", () => {
    const r = parseUrlToBaseAndParams("https://api.example.com?");
    expect(r.base).toBe("https://api.example.com?");
    expect(r.params).toEqual([]);
  });

  it("path 后单独 ? 同样保留", () => {
    const r = parseUrlToBaseAndParams("https://api.example.com/path?");
    expect(r.base).toBe("https://api.example.com/path?");
    expect(r.params).toEqual([]);
  });

  it("?key 无 = 与 ?key= 可区分", () => {
    const noEq = parseUrlToBaseAndParams("https://api.example.com?a");
    expect(noEq.params).toEqual([{ key: "a", value: "" }]);
    expect(noEq.params[0].emptyValueHasTrailingEquals).toBeUndefined();

    const withEq = parseUrlToBaseAndParams("https://api.example.com?a=");
    expect(withEq.params).toEqual([
      { key: "a", value: "", emptyValueHasTrailingEquals: true },
    ]);
  });

  it("search 以 & 结尾时标记 trailingAmpersand", () => {
    const r = parseUrlToBaseAndParams("https://api.example.com?a=1&");
    expect(r.trailingAmpersand).toBe(true);
    expect(r.params).toEqual([{ key: "a", value: "1" }]);
  });

  it("?& 时仍标记尾随 & 且无参", () => {
    const r = parseUrlToBaseAndParams("https://api.example.com?&");
    expect(r.trailingAmpersand).toBe(true);
    expect(r.params).toEqual([]);
  });
});

it('相对地址有序保留重复参数、空值、无等号参数并仅编码一次', () => {
  const { base, params } = parseUrlToBaseAndParams('/p?a=1&a=2&flag&x=&q=a%26b+c');
  expect(base).toBe('/p');
  expect(buildUrl(base, params.map(p => ({ ...p, queryEmptyShowsEquals: p.emptyValueHasTrailingEquals }))))
    .toBe('/p?a=1&a=2&flag&x=&q=a%26b+c');
  expect(buildUrl('/p?', { x: '' })).toBe('/p?x=');
});

it('向 Rust 发送超时和请求 ID，尊重已有小写 content-type 并透传截断信息', async () => {
  invokeMock.mockResolvedValueOnce({
    status: 200, status_text: 'OK', time_ms: 2, truncated: true, size_bytes: 3,
    headers: { 'set-cookie': 'a=1\nb=2' }, body: 'abc',
  });
  const result = await sendHttpRequest({
    method: 'POST', url: 'https://a.test', requestId: 'id', timeoutMs: 500,
    headers: { 'content-type': 'custom' }, body: new URLSearchParams('a=1&a=2'),
  });
  expect(invokeMock).toHaveBeenLastCalledWith('http_request', { payload: expect.objectContaining({
    request_id: 'id', timeout_ms: 500, headers: { 'content-type': 'custom' }, body_base64: btoa('a=1&a=2'),
  }) }, undefined);
  expect(result).toMatchObject({ truncated: true, sizeBytes: 3, headers: { 'set-cookie': 'a=1\nb=2' } });
});

it('按 Tauri 参数名取消指定请求', async () => {
  invokeMock.mockResolvedValueOnce(true);
  expect(await cancelHttpRequest('request-a')).toBe(true);
  expect(invokeMock).toHaveBeenLastCalledWith('cancel_http_request', { requestId: 'request-a' }, undefined);
});

it('透传按原始字节计数的二进制响应', async () => {
  invokeMock.mockResolvedValueOnce({
    status: 200, status_text: 'OK', headers: {}, body: '�', body_base64: '/w==',
    time_ms: 3, truncated: false, size_bytes: 1,
  });
  expect(await sendHttpRequest({ method: 'GET', url: 'https://example.com' }))
    .toMatchObject({ sizeBytes: 1, bodyBase64: '/w==' });
});
