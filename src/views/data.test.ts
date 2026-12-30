// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ConnectionConfig as DbConnectionConfig } from "../workspaces/db/types";
import type { ConnectionProfile } from "../workspaces/es/types/connections";
import type { ConnectionProfile as RedisConnectionProfile } from "../workspaces/redis/lib/types";
import { initCommandPalette } from "./data";
import { dbPaletteItems, esPaletteItems, redisPaletteItems } from "./paletteItems";
import { APP_TEMPLATE } from "./template";

describe("五工作台布局与跨工作台命令面板", () => {
  beforeEach(() => {
    document.body.innerHTML = `<div id="app">${APP_TEMPLATE}</div>`;
  });

  it("一体化顶栏平级展示终端、数据库、Redis、Elasticsearch、接口五个独立 React 工作台", () => {
    const buttons = Array.from(
      document.querySelectorAll<HTMLButtonElement>(".app-titlebar #wsNav button"),
    );
    expect(buttons.map((b) => b.dataset.ws)).toEqual([
      "term",
      "db",
      "redis",
      "es",
      "api",
    ]);
    expect(
      buttons.map((b) => b.querySelector(".ws-lbl")?.textContent?.trim()),
    ).toEqual(["终端", "数据库", "Redis", "Elasticsearch", "接口"]);
    expect(document.querySelector('[data-ws="data"]')).toBeNull();
    expect(
      document.querySelector(
        'section.view[data-ws="term"] #terminalWorkspaceRoot',
      ),
    ).not.toBeNull();
    expect(
      document.querySelector('section.view[data-ws="db"] #dbWorkspaceRoot'),
    ).not.toBeNull();
    expect(
      document.querySelector(
        'section.view[data-ws="redis"] #redisWorkspaceRoot',
      ),
    ).not.toBeNull();
    expect(
      document.querySelector('section.view[data-ws="es"] #esWorkspaceRoot'),
    ).not.toBeNull();
    expect(
      document.querySelector('section.view[data-ws="api"] #apiWorkspaceRoot'),
    ).not.toBeNull();
    expect(document.getElementById("dlgMask")).toBeNull();
  });

  it("快捷搜索面板同步真实数据库、Redis 与 Elasticsearch 连接并精确路由", () => {
    const onSelect = vi.fn();
    const pal = initCommandPalette({ workspaces: ["db", "redis", "es"], onSelect });

    const mockDbConn: DbConnectionConfig = {
      id: "db-prod-1",
      database_type: "postgres",
      name: "orders-pg",
      host: "10.0.2.15",
      port: 5432,
      username: "readonly",
    };
    pal.setItems("db", dbPaletteItems([mockDbConn]));

    const mockRedisConn: RedisConnectionProfile = {
      id: "redis-prod-1",
      name: "prod-cache",
      host: "10.0.3.31",
      port: 6379,
      username: null,
      database: 0,
      has_password: true,
      tls: false,
      verify_server_cert: true,
      ca_certificate_name: null,
      client_certificate_name: null,
      has_ca_certificate: false,
      has_client_certificate: false,
    };
    pal.setItems("redis", redisPaletteItems([mockRedisConn]));

    const mockEsConn: ConnectionProfile = {
      id: "es-prod-1",
      name: "prod-es",
      baseUrl: "https://10.0.3.40:9200",
      username: "elastic",
      auth: { type: "basic" },
      tls: { mode: "default" },
      environment: "prod",
      readonly: false,
      insecureTls: false,
      sshProfileId: null,
      createdAt: "2026-12-09T00:00:00.000Z",
      updatedAt: "2026-12-09T00:00:00.000Z",
      lastUsedAt: "2026-12-09T00:00:00.000Z",
    };
    pal.setItems("es", esPaletteItems([mockEsConn, { ...mockEsConn, id: "es-ssh", sshProfileId: "term-1" }], []));

    pal.open();
    const dbItem = document.querySelector<HTMLElement>(
      '#palList .pal-item[data-workspace="db"][data-connection-id="db-prod-1"]',
    );
    expect(dbItem).not.toBeNull();
    dbItem?.click();
    expect(onSelect).toHaveBeenLastCalledWith("db", "db-prod-1");

    pal.open();
    const redisItem = document.querySelector<HTMLElement>(
      '#palList .pal-item[data-workspace="redis"][data-connection-id="redis-prod-1"]',
    );
    expect(redisItem).not.toBeNull();
    redisItem?.click();
    expect(onSelect).toHaveBeenLastCalledWith("redis", "redis-prod-1");

    pal.open();
    const esItem = document.querySelector<HTMLElement>(
      '#palList .pal-item[data-workspace="es"][data-connection-id="es-prod-1"]',
    );
    expect(esItem?.textContent).toContain("本地直连");
    // 终端主机列表读取失败时解析不到主机名称，仍须标为经隧道访问。
    expect(document.querySelector('#palList [data-workspace="es"][data-connection-id="es-ssh"]')?.textContent).toContain("经 SSH 隧道");
    expect(esItem).not.toBeNull();
    esItem?.click();
    expect(onSelect).toHaveBeenLastCalledWith("es", "es-prod-1");
  });
});
