import type {
  ConnItem,
  ConnTypeId,
  ConnTypeMeta,
  EnvGroup,
  HostItem,
  NewConnTypeTemplate,
  PaletteItem,
  ProtoConfig,
  ProtoId,
} from "../types";

export const PROTO: Record<ProtoId, ProtoConfig> = {
  db: {
    navTitle: "表",
    editorTitle: "SQL 查询",
    on: 1,
    unit: "行",
    ro: "<code>UPDATE</code> <code>DELETE</code> <code>DROP</code> ",
    nav: [
      ["order_items", "1.2M"],
      ["orders", "880K"],
      ["payments", "640K"],
      ["shipments", "310K"],
      ["users", "52K"],
      ["refunds", "4.1K"],
    ],
    editor: () => ({
      lines: [
        '<span class="c">-- 经 bastion 隧道 · 只读副本</span>',
        '<span class="k">SELECT</span> o.id, o.status, o.amount, u.name',
        '<span class="k">FROM</span> orders o',
        '<span class="k">JOIN</span> users u <span class="k">ON</span> u.id = o.user_id',
        '<span class="k">WHERE</span> o.created_at &gt;= <span class="fn">NOW</span>() - <span class="k">INTERVAL</span> <span class="n">7</span> <span class="k">DAY</span>',
        '<span class="k">ORDER BY</span> o.amount <span class="k">DESC</span>',
        '<span class="k">LIMIT</span> <span class="n">128</span>;',
      ],
    }),
    meta: "128 行 · 12 ms",
    result: () =>
      '<table class="grid"><thead><tr><th>id</th><th>status</th><th class="num">amount</th><th>name</th><th>created_at</th></tr></thead><tbody>' +
      [
        ["8812034", "paid", "299.00", "张伟", "2026-12-09 15:58"],
        ["8812102", "shipped", "1290.50", "李娜", "2026-12-09 15:41"],
        ["8812188", "pending", "88.00", "王芳", "2026-12-09 15:20"],
        ["8812240", "paid", "560.00", "刘洋", "2026-12-09 14:52"],
        ["8812301", "refunded", "199.00", "陈静", "2026-12-09 14:07"],
      ]
        .map(
          (r) =>
            `<tr><td class="mono">${r[0]}</td><td>${r[1]}</td><td class="num">${r[2]}</td><td>${r[3]}</td><td class="mono">${r[4]}</td></tr>`,
        )
        .join("") +
      "</tbody></table>",
    insp: () => [
      ["id", "8812034"],
      ["status", "paid"],
      ["amount", "299.00"],
      ["user_id", "40213"],
      ["created_at", "2026-12-09 15:58:12"],
    ],
  },
  redis: {
    navTitle: "Key 空间",
    editorTitle: "命令行",
    on: 0,
    unit: "条",
    ro: "<code>SET</code> <code>DEL</code> <code>FLUSHALL</code> ",
    nav: [
      ["session:ab12", "hash"],
      ["session:cd34", "hash"],
      ["order:8812034", "string"],
      ["cart:40213", "hash"],
      ["rate:api", "zset"],
      ["lock:pay", "string"],
    ],
    editor: () => ({
      lines: [
        '<span class="c"># 集群 · 3 主 · db0</span>',
        '<span class="k">HGETALL</span> session:ab12',
        '<span class="k">TTL</span> session:ab12',
        '<span class="k">ZRANGE</span> rate:api <span class="n">0</span> <span class="n">-1</span> <span class="k">WITHSCORES</span>',
      ],
    }),
    meta: "4 条 · 3 ms",
    result: () =>
      '<div class="kvlist">' +
      [
        ["user_id", "40213"],
        ["role", "vip"],
        ["device", "ios-17.2"],
        ["ttl", "1842 s"],
      ]
        .map((r) => `<div class="kv"><span>${r[0]}</span><span class="mono">${r[1]}</span></div>`)
        .join("") +
      "</div>",
    insp: () => [
      ["key", "session:ab12"],
      ["type", "hash"],
      ["ttl", "1842 s"],
      ["encoding", "listpack"],
      ["size", "96 B"],
    ],
  },
  es: {
    navTitle: "索引",
    editorTitle: "DSL 查询",
    on: 0,
    unit: "个桶",
    ro: "写入与删除请求 ",
    nav: [
      ["logs-app-*", "8.4M"],
      ["logs-nginx-*", "21M"],
      ["metrics-*", "3.1M"],
      ["audit-2026", "1.2M"],
    ],
    editor: () => ({
      lines: [
        '<span class="k">GET</span> /logs-app-*/_search',
        "{",
        '  <span class="p">"size"</span>: <span class="n">0</span>,',
        '  <span class="p">"query"</span>: { <span class="p">"range"</span>: { <span class="p">"@timestamp"</span>: { <span class="p">"gte"</span>: <span class="s">"now-1h"</span> } } },',
        '  <span class="p">"aggs"</span>: { <span class="p">"by_level"</span>: { <span class="p">"terms"</span>: { <span class="p">"field"</span>: <span class="s">"level"</span> } } }',
        "}",
      ],
    }),
    meta: "4 个桶 · 25 ms",
    result: () =>
      (
        [
          ["ERROR", 412, 38],
          ["WARN", 1204, 46],
          ["INFO", 22190, 62],
          ["DEBUG", 1890, 22],
        ] as [string, number, number][]
      )
        .map(
          (r) =>
            `<div class="bar-row"><span class="lb">${r[0]}</span><span class="tr"><i style="width:${r[2]}%"></i></span><span class="vl">${r[1]}</span></div>`,
        )
        .join(""),
    insp: () => [
      ["index", "logs-app-*"],
      ["health", "green"],
      ["shards", "3 主 / 1 副"],
      ["docs", "8,412,004"],
      ["size", "6.2 GB"],
    ],
  },
};

export const RS_ROWS: Record<ProtoId, number> = {
  db: 128,
  redis: 4,
  es: 4,
};

export const TYPES: Record<ConnTypeId, NewConnTypeTemplate> = {
  mysql: {
    color: "var(--p-db)",
    icon: "i-db",
    name: "orders-db",
    host: "10.0.3.21",
    port: "3306",
    user: "reader",
    db: "orders",
    fields: [
      ["name", "名称", "orders-db"],
      ["host", "主机", "10.0.3.21"],
      ["port", "端口", "3306"],
      ["user", "用户名", "reader"],
      ["pass", "密码", "••••••••"],
      ["db", "数据库", "orders"],
    ],
  },
  pg: {
    color: "var(--p-db)",
    icon: "i-db",
    name: "users-db",
    host: "10.0.3.22",
    port: "5432",
    user: "reader",
    db: "users",
    fields: [
      ["name", "名称", "users-db"],
      ["host", "主机", "10.0.3.22"],
      ["port", "端口", "5432"],
      ["user", "用户名", "reader"],
      ["pass", "密码", "••••••••"],
      ["db", "数据库", "users"],
    ],
  },
  redis: {
    color: "var(--p-redis)",
    icon: "i-redis",
    name: "cache",
    host: "10.0.3.31",
    port: "6379",
    user: "",
    db: "0",
    fields: [
      ["name", "名称", "cache"],
      ["host", "主机", "10.0.3.31"],
      ["port", "端口", "6379"],
      ["pass", "密码", "••••••••"],
      ["db", "库序号", "0"],
      ["mode", "模式", "集群"],
    ],
  },
  es: {
    color: "var(--p-es)",
    icon: "i-es",
    name: "logs",
    host: "10.0.3.40",
    port: "9200",
    user: "elastic",
    db: "",
    fields: [
      ["name", "名称", "logs"],
      ["host", "主机", "10.0.3.40"],
      ["port", "端口", "9200"],
      ["user", "用户名", "elastic"],
      ["pass", "密码", "••••••••"],
      ["idx", "索引", "logs-app-*"],
    ],
  },
};

export const PAL: PaletteItem[] = [
  { g: "连接", n: "orders-db", h: "MySQL · 经 bastion 隧道", p: "db", t: 1 },
  { g: "连接", n: "cache", h: "Redis · 经 bastion 隧道", p: "redis", t: 1 },
  { g: "连接", n: "logs", h: "Elasticsearch · 经 bastion 隧道", p: "es", t: 1 },
  { g: "连接", n: "users-db", h: "PostgreSQL · 本地直连", p: "db", t: 0 },
  { g: "连接", n: "local-redis", h: "Redis · 本地直连", p: "redis", t: 0 },
  { g: "表", n: "order_items", h: "orders-db", p: "db", t: 1 },
  { g: "表", n: "orders", h: "orders-db", p: "db", t: 1 },
  { g: "key", n: "session:ab12", h: "cache", p: "redis", t: 1 },
  { g: "索引", n: "logs-app-*", h: "logs", p: "es", t: 1 },
];

export const TY: Record<ConnTypeId, ConnTypeMeta> = {
  mysql: { n: "MySQL 8.0", port: "3306", c: "var(--p-db)", ic: "i-db", proto: "db" },
  pg: { n: "PostgreSQL 16", port: "5432", c: "var(--p-db)", ic: "i-db", proto: "db" },
  redis: { n: "Redis 7.2", port: "6379", c: "var(--p-redis)", ic: "i-redis", proto: "redis" },
  es: { n: "Elasticsearch 8.14", port: "9200", c: "var(--p-es)", ic: "i-es", proto: "es" },
};

export const ENVS: EnvGroup[] = [
  { k: "prod", n: "生产环境", net: "10.0.3.", cnt: 42 },
  { k: "staging", n: "预发环境", net: "10.0.2.", cnt: 31 },
  { k: "dev", n: "开发环境", net: "10.0.1.", cnt: 55 },
  { k: "arch", n: "归档", net: "10.0.9.", cnt: 12 },
];

export const HGRP: ["prod" | "staging" | "dev", string][] = [
  ["prod", "生产环境"],
  ["staging", "预发环境"],
  ["dev", "开发环境"],
];

export const ERR_TXT: Record<"timeout" | "auth", string> = {
  timeout: "超时",
  auth: "认证失败",
};

const SVCS = [
  "order", "payment", "user", "inventory", "coupon", "shipment", "refund", "search",
  "risk", "report", "cms", "push", "auth", "log", "metric", "audit", "crm", "erp",
  "wms", "tms", "settle", "invoice", "member", "points", "ticket", "notice", "gateway",
  "config", "trace", "profile",
];

const TAGS = ["核心", "订单", "支付", "用户", "日志", "报表", "缓存", "内部"];

let seed = 11;
function rnd(n: number): number {
  seed = (seed * 1103515245 + 12345) % 2147483648;
  return Math.floor((seed / 2147483648) * n);
}

export function createMockConns(): ConnItem[] {
  const conns: ConnItem[] = [
    { n: "orders-db", t: "mysql", h: "10.0.3.21", g: "prod", src: "bastion", star: 1, ms: 12, last: 1, tags: ["核心", "订单"], on: true, err: null },
    { n: "cache", t: "redis", h: "10.0.3.31", g: "prod", src: "bastion", star: 1, ms: 3, last: 2, tags: ["缓存"], on: true, err: null },
    { n: "logs", t: "es", h: "10.0.3.40", g: "prod", src: "bastion", star: 1, ms: 25, last: 3, tags: ["日志"], on: true, err: null },
    { n: "users-db", t: "pg", h: "127.0.0.1", g: "dev", src: "local", star: 1, ms: 18, last: 4, tags: ["用户"], on: true, err: null },
    { n: "local-redis", t: "redis", h: "127.0.0.1", g: "dev", src: "local", star: 1, ms: 1, last: 5, tags: ["缓存"], on: true, err: null },
    { n: "risk-es", t: "es", h: "10.0.3.52", g: "prod", src: "bastion", star: 1, ms: 0, on: false, err: "auth", last: 6, tags: ["风控"] },
  ];

  const used: Record<string, number> = {};
  const typeList: ConnTypeId[] = ["mysql", "pg", "redis", "es"];

  ENVS.forEach((e) => {
    for (let i = 0; i < e.cnt; i++) {
      const svc = SVCS[(i + rnd(3)) % SVCS.length];
      const tk = typeList[(i + rnd(2)) % 4];
      const base = svc + (tk === "es" ? "-es" : tk === "redis" ? "-cache" : "-db");
      used[base] = (used[base] || 0) + 1;
      const name = used[base] > 1 ? `${base}-${used[base]}` : base;
      if (conns.some((c) => c.n === name)) continue;
      const tunnel = e.k === "arch" ? rnd(4) === 0 : rnd(10) < 6;
      const on = e.k === "arch" ? rnd(5) === 0 : rnd(10) < 7;
      const err = on ? (rnd(100) < 2 ? "auth" : null) : rnd(100) < 14 ? "timeout" : null;
      conns.push({
        n: name,
        t: tk,
        h: `${e.net}${20 + ((i * 3) % 60)}`,
        g: e.k,
        src: tunnel ? (rnd(3) === 0 ? "web-01" : "bastion") : "local",
        star: 0,
        on,
        err,
        ms: on ? 5 + rnd(60) : 0,
        last: 10 + rnd(400),
        tags: [TAGS[(i + rnd(4)) % TAGS.length]],
      });
    }
  });

  return conns;
}

export function createMockHosts(): HostItem[] {
  const hosts: HostItem[] = [
    { n: "bastion", a: "10.0.0.5:22", g: "prod", on: true, s: 2 },
    { n: "web-01", a: "10.0.1.11:22", g: "dev", on: true, s: 1 },
    { n: "build-runner", a: "10.0.1.40:22", g: "dev", on: false, s: 0 },
  ];

  const names = ["app", "api", "worker", "cron", "mq", "edge", "db-proxy", "cache-proxy", "log", "metric"];
  const groups: ["prod" | "staging" | "dev", string, number][] = [
    ["prod", "10.0.0.", 9],
    ["staging", "10.0.2.", 7],
    ["dev", "10.0.1.", 11],
  ];

  groups.forEach(([groupKey, prefix, count]) => {
    for (let i = 1; i <= count; i++) {
      const nm = `${groupKey}-${names[(i + rnd(3)) % names.length]}-${i < 10 ? `0${i}` : i}`;
      if (hosts.some((h) => h.n === nm)) continue;
      hosts.push({
        n: nm,
        a: `${prefix}${10 + i}:22`,
        g: groupKey,
        on: rnd(10) < 7,
        s: rnd(3) === 0 ? 1 : 0,
      });
    }
  });

  return hosts;
}
