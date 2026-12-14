import { DatabaseSync, type SQLInputValue } from 'node:sqlite';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ApiEndpointRow, ModuleRow } from '../types';

const invoke = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke }));

const loadMock = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/plugin-sql', () => ({
  default: {
    load: loadMock,
  },
}));

describe('db project helpers', () => {
  let inspections: string[];
  let selects: Array<{ sql: string; params?: unknown[] }>;
  let executes: Array<{ sql: string; params?: unknown[] }>;

  beforeEach(() => {
    vi.resetModules();
    inspections = [];
    selects = [];
    executes = [];
    loadMock.mockReset();
    invoke.mockReset().mockImplementation(async (command, args) => {
      if (command === 'migrate_api_vault') return;
      if (command !== 'api_vault_fields') throw new Error('unexpected command');
      return args.fields.map(([field, value]: [string, string]) => {
        const prefix = 'cs-api-enc:v1:' + field + ':';
        if (args.encrypt) return prefix + btoa(value);
        if (!value.startsWith(prefix)) throw new Error('invalid envelope');
        return atob(value.slice(prefix.length));
      });
    });
  });

  async function loadDb(selectImpl: (sql: string, params?: unknown[]) => unknown[] = () => []) {
    const fakeDb = {
      execute: vi.fn(async (sql: string, params?: unknown[]) => {
        executes.push({ sql, params });
        return { lastInsertId: 99 };
      }),
      select: vi.fn(async (sql: string, params?: unknown[]) => {
        if (sql === 'PRAGMA user_version') return [{ user_version: 0 }];
        if (sql.startsWith('PRAGMA table_info')) inspections.push(sql);
        else selects.push({ sql, params });
        return selectImpl(sql, params);
      }),
    };
    loadMock.mockResolvedValue(fakeDb);
    return import('./db');
  }

  it('项目、收藏、历史和接口使用密文写入，读取时批量解密并兼容明文', async () => {
    const secret = 'TOPSECRET';
    const row = { headers: secret, params: secret, body: secret, response_headers: secret, response_body: secret };
    const db = await loadDb((sql) => {
      if (sql.includes('FROM projects WHERE')) return [{ global_config: secret }];
      if (sql.includes('FROM api_endpoints WHERE id')) return [row];
      if (sql.includes('FROM request_history ORDER')) {
        const values = executes.find(x => x.sql.includes('INSERT INTO request_history'))!.params!;
        return [{ headers: values[3], params: values[4], body: values[5], response_headers: values[10],
          response_body: values[11] }, { headers: 'legacy', body: null, params: '' }];
      }
      return [];
    });
    await db.addProject('P');
    await db.updateProject(1, { global_config: secret });
    await db.addFavorite('F', 'http', 'GET', '/', secret, secret, secret);
    await db.updateFavorite(1, 'F', 'http', 'GET', '/', secret, secret, secret);
    await db.addApiEndpoint(1, 'E', 'http', 'GET', '/', secret, secret, secret);
    await db.updateApiEndpoint(1, row);
    await db.updateApiEndpointResponse(1, { ...row, response_status: 200, response_time_ms: 10 });
    await db.copyApiEndpoint(1, 2);
    await db.addHistory('http', 'GET', '/', secret, secret, secret, 200, 10, secret, secret);
    await db.updateHistory(1, 'http', 'GET', '/', secret, secret, secret, 200, 10, secret, secret);
    const writes = executes.filter(x => /INSERT INTO|UPDATE /.test(x.sql));
    expect(JSON.stringify(writes)).not.toContain(secret);
    expect(writes.map(w => w.params?.filter(x => String(x).startsWith('cs-api-enc:v1:')).length))
      .toEqual([1, 1, 3, 3, 3, 3, 2, 5, 5, 5]);
    expect(await db.getHistory()).toEqual([row, { headers: 'legacy', body: null, params: '' }]);
    expect(invoke.mock.calls.filter(([, args]) => args?.encrypt === false)).toHaveLength(1);
  });

  it('旧库迁移失败时阻止读写，重试成功后再开放数据库', async () => {
    const db = await loadDb();
    invoke.mockRejectedValueOnce(new Error('migration failed'));
    await expect(db.listProjects()).rejects.toThrow('migration failed');
    expect(selects).toHaveLength(0);
    await expect(db.listProjects()).resolves.toEqual([]);
    expect(invoke.mock.calls.map(([command]) => command)).toEqual(['migrate_api_vault', 'migrate_api_vault']);
  });

  it('加密命令失败时禁止将字段回退为明文', async () => {
    const db = await loadDb();
    await db.initDb();
    invoke.mockRejectedValueOnce(new Error('vault locked'));
    await expect(db.addFavorite('F', 'http', 'GET', '/', 'secret', null, null)).rejects.toThrow('vault locked');
    expect(executes.some(x => x.sql.includes('INSERT INTO favorites'))).toBe(false);
  });

  it('loads modules and endpoints in batches without per-row SQL', async () => {
    const db = await loadDb((sql) => {
      if (sql.includes('FROM modules')) {
        return [
          { id: 10, project_id: 1, name: 'A', sort_order: 0, created_at: 0, updated_at: 0 },
          { id: 20, project_id: 2, name: 'B', sort_order: 0, created_at: 0, updated_at: 0 },
        ] satisfies ModuleRow[];
      }
      if (sql.includes('FROM api_endpoints')) {
        return [
          {
            id: 100,
            module_id: 10,
            name: 'List',
            protocol: 'http',
            method: 'GET',
            url: '/x',
            headers: '[]',
            params: null,
            body: null,
            sort_order: 0,
            created_at: 0,
            updated_at: 0,
          },
        ] satisfies ApiEndpointRow[];
      }
      return [];
    });

    const modules = await db.listModulesByProjectIds([1, 2]);
    const endpoints = await db.listEndpointsByModuleIds([10, 20]);

    expect(modules[1]).toHaveLength(1);
    expect(modules[2]).toHaveLength(1);
    expect(endpoints[10]).toHaveLength(1);
    expect(selects.filter((x) => x.sql.includes('FROM modules'))).toHaveLength(1);
    expect(selects.filter((x) => x.sql.includes('FROM api_endpoints'))).toHaveLength(1);
  });

  it('searches project tree with one SQL query and returns hierarchy context', async () => {
    const db = await loadDb((sql) => {
      if (sql.includes('LEFT JOIN modules')) {
        return [
          {
            kind: 'endpoint',
            project_id: 1,
            project_name: 'P',
            module_id: 2,
            module_name: 'M',
            endpoint_id: 3,
            endpoint_name: '登录',
            method: 'POST',
            url: '/login',
            match_text: '登录',
          },
        ];
      }
      return [];
    });

    const results = await db.searchProjectTree('登录');

    expect(selects[0].sql).not.toContain('e.headers');
    expect(results[0]).toMatchObject({ projectId: 1, moduleId: 2, endpointId: 3 });
    expect(selects.filter((x) => x.sql.includes('LEFT JOIN modules'))).toHaveLength(1);
  });

  it('copies and moves endpoints while assigning target module sort order', async () => {
    const db = await loadDb((sql) => {
      if (sql.includes('SELECT * FROM api_endpoints WHERE id')) {
        return [
          {
            id: 1,
            module_id: 10,
            name: '源接口',
            protocol: 'http',
            method: 'GET',
            url: '/a',
            headers: '[]',
            params: null,
            body: null,
            response_status: 200,
            response_time_ms: 12,
            response_headers: '{}',
            response_body: 'ok',
            sort_order: 0,
            created_at: 0,
            updated_at: 0,
          },
        ] satisfies ApiEndpointRow[];
      }
      if (sql.includes('MAX(sort_order)')) return [{ m: 4 }];
      return [];
    });

    await db.copyApiEndpoint(1, 20);
    await db.moveApiEndpoint(1, 30);

    expect(executes.some((x) => x.sql.includes('INSERT INTO api_endpoints'))).toBe(true);
    expect(executes.some((x) => x.sql.includes('UPDATE api_endpoints SET module_id'))).toBe(true);
  });

  it('reorders modules and endpoints with update statements only', async () => {
    const db = await loadDb();

    await db.reorderModules(1, []);
    await db.reorderEndpoints(2, []);
    await db.reorderModules(1, [11, 12, 13]);
    await db.reorderEndpoints(2, [21, 22]);

    expect(selects).toHaveLength(0);
    expect(executes.filter((x) => x.sql.includes('UPDATE modules SET sort_order'))).toHaveLength(1);
    expect(executes.filter((x) => x.sql.includes('UPDATE api_endpoints SET sort_order'))).toHaveLength(1);
    const writes = executes.filter(x => x.sql.includes('SET sort_order'));
    expect(writes[0].params).toEqual([expect.any(Number), '[11,12,13]', 1]);
    expect(writes[1].params).toEqual([expect.any(Number), '[21,22]', 2]);
    expect(writes.every(x => x.sql.includes('FROM json_each'))).toBe(true);
  });

  it('按表检查已有字段，迁移只补缺列', async () => {
    const db = await loadDb(() => ['params', 'response_headers', 'response_body', 'response_status', 'response_time_ms']
      .map(name => ({ name })));
    await db.initDb();
    expect(inspections).toHaveLength(3);
    expect(executes.filter(x => x.sql.startsWith('ALTER TABLE')).map(x => x.sql))
      .toEqual(['ALTER TABLE request_history ADD COLUMN remark TEXT']);
  });

  it('迁移失败不静默忽略', async () => {
    loadMock.mockResolvedValue({
      select: async (sql: string) => sql === 'PRAGMA user_version' ? [{ user_version: 0 }] : [],
      execute: async (sql: string) => {
        if (sql.startsWith('ALTER TABLE')) throw new Error('disk full');
      },
    });
    const db = await import('./db');
    await expect(db.initDb()).rejects.toThrow('disk full');
    expect(invoke).not.toHaveBeenCalled();
  });

  it('请求字段与响应字段并发写入时不读取旧行、不覆盖对方列', async () => {
    const db = await loadDb();
    await Promise.all([
      db.updateApiEndpoint(1, { url: '/new', body: null }),
      db.updateApiEndpointResponse(1, { response_body: 'response', response_headers: null, response_status: 200 }),
    ]);
    expect(selects).toHaveLength(0);
    const writes = executes.filter(x => x.sql.startsWith('UPDATE api_endpoints'));
    expect(writes).toHaveLength(2);
    const definition = writes.find(x => x.sql.includes('url ='))!;
    expect(definition.sql).not.toContain('response_');
    expect(definition.params).toEqual(['/new', null, expect.any(Number), 1]);
    const response = writes.find(x => x.sql.includes('response_body'))!;
    expect(response.sql).not.toMatch(/\b(url|name|body|headers|params|method)\s*=/);
    expect(response.params).toEqual([200, null, expect.stringMatching(/^cs-api-enc:/), expect.any(Number), 1]);
  });

  it('响应体按 UTF-8 字节截断后再加密，历史和接口路径使用同一上限', async () => {
    const db = await loadDb();
    await db.initDb();
    const body = '🙂'.repeat(300000);
    invoke.mockImplementation(async (_, args) => args.fields.map(() => 'cs-api-enc:v1:encrypted'));
    await db.addHistory('http', 'GET', '/', '', null, null, 200, 1, '{}', body);
    await db.updateHistory(1, 'http', 'GET', '/', '', null, null, 200, 1, '{}', body);
    await db.updateApiEndpointResponse(1, { response_body: body });
    const values = invoke.mock.calls.flatMap(([, args]) => args?.fields ?? []).filter(([key]) => key === 'response_body');
    expect(values).toHaveLength(3);
    for (const [, value] of values) {
      expect(value).toContain('已截断');
      expect(new TextEncoder().encode(value).length).toBeLessThanOrEqual(1024 * 1024);
      expect(value).toBe(new TextDecoder().decode(new TextEncoder().encode(value)));
    }
    expect(db.limitResponseBody('a'.repeat(1024 * 1024))).toHaveLength(1024 * 1024);
  });

  it('多模块 OpenAPI 导入使用一次事务命令，不逐条读写', async () => {
    const db = await loadDb();
    await db.initDb();
    invoke.mockResolvedValueOnce(42);
    const ep = { name: 'E', protocol: 'http', method: 'GET', url: '/', headers: '[]', params: null, body: null, sort_order: 0 };
    const modules = [1, 2].map(i => ({ name: 'M', sort_order: i, endpoints: [ep, ep] }));
    await expect(db.importProjectPayload(null, { name: 'P', global_config: '{}' }, modules)).resolves.toBe(42);
    expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(['migrate_api_vault', 'import_api_project']);
    expect(invoke.mock.calls[1][1].payload.modules).toEqual(modules);
    expect(selects).toHaveLength(0);
    expect(executes.some(x => /INSERT INTO|UPDATE /.test(x.sql))).toBe(false);
  });
});

describe('接口 SQLite 迁移与历史容量', () => {
  let sqlite: DatabaseSync;

  beforeEach(() => {
    vi.resetModules();
    invoke.mockReset().mockResolvedValue(undefined);
    sqlite = new DatabaseSync(':memory:');
    // Tauri SQL 按位置接收 $1、$2 等参数，node:sqlite 将其识别为命名参数。
    const bindings = (params: SQLInputValue[]) =>
      Object.fromEntries(params.map((value, i) => ['$' + (i + 1), value]));
    loadMock.mockResolvedValue({
      select: async (sql: string, params: SQLInputValue[] = []) =>
        sqlite.prepare(sql).all(bindings(params)),
      execute: async (sql: string, params: SQLInputValue[] = []) =>
        sql.includes('?') ? sqlite.prepare(sql).run(...params) : sqlite.prepare(sql).run(bindings(params)),
    });
  });

  afterEach(() => {
    sqlite.close();
    vi.restoreAllMocks();
  });

  it('从版本 0 补齐旧表和索引，重启跳过结构迁移并重新检查明文', async () => {
    sqlite.exec(`CREATE TABLE request_history (
      id INTEGER PRIMARY KEY, protocol TEXT, url TEXT, method TEXT, headers TEXT, body TEXT, created_at INTEGER
    );
    INSERT INTO request_history (id, protocol, url, created_at) VALUES (1, 'ws', '/legacy', 1);
    WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n < 101)
    INSERT INTO request_history (protocol, url, created_at) SELECT 'http', '/' || n, 2 FROM seq`);
    const db = await import('./db');
    await Promise.all([db.initDb(), db.initDb()]);
    expect(sqlite.prepare('PRAGMA user_version').get()).toEqual({ user_version: 1 });
    expect(sqlite.prepare('PRAGMA index_list(request_history)').all()).toContainEqual(
      expect.objectContaining({ name: 'idx_history_protocol_recent' })
    );
    expect(await db.getHistory('ws')).toMatchObject([{
      url: '/legacy', remark: null, params: null, response_status: null, response_time_ms: null,
      response_headers: null, response_body: null,
    }]);
    expect(sqlite.prepare("SELECT COUNT(*) AS n, MIN(id) AS first FROM request_history WHERE protocol = 'http'").get())
      .toEqual({ n: 100, first: 3 });
    vi.resetModules();
    const prepare = vi.spyOn(sqlite, 'prepare');
    await (await import('./db')).initDb();
    expect(prepare.mock.calls.map(([sql]) => sql)).toEqual(['PRAGMA foreign_keys = ON', 'PRAGMA user_version']);
    expect(invoke.mock.calls).toEqual([['migrate_api_vault'], ['migrate_api_vault']]);
  });

  it('索引创建中断时保留版本 0，修复后可重试', async () => {
    sqlite.exec('CREATE TABLE idx_history_protocol_recent (id INTEGER)');
    const db = await import('./db');
    await expect(db.initDb()).rejects.toThrow(/idx_history_protocol_recent/);
    expect(sqlite.prepare('PRAGMA user_version').get()).toEqual({ user_version: 0 });
    expect(invoke).not.toHaveBeenCalled();
    sqlite.exec('DROP TABLE idx_history_protocol_recent');
    await db.initDb();
    expect(sqlite.prepare('PRAGMA user_version').get()).toEqual({ user_version: 1 });
  });

  it('拒绝打开未知的较新版本，避免降级写入', async () => {
    sqlite.exec('PRAGMA user_version = 99');
    await expect((await import('./db')).initDb()).rejects.toThrow(/99/);
    expect(sqlite.prepare('PRAGMA user_version').get()).toEqual({ user_version: 99 });
    expect(invoke).not.toHaveBeenCalled();
  });

  it('同毫秒写入第 101 条 HTTP 时按 id 精准裁剪，保留 WS 和 SSE 各 100 条', async () => {
    const db = await import('./db');
    await db.initDb();
    vi.spyOn(Date, 'now').mockReturnValue(1000);
    sqlite.exec(`WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n < 100),
      protocols(protocol) AS (VALUES('ws'), ('sse'), ('http'))
      INSERT INTO request_history (protocol, url, created_at)
      SELECT protocol, '/' || n, CASE WHEN protocol = 'http' THEN 1000 ELSE 1 END FROM protocols CROSS JOIN seq
      ORDER BY protocol, n`);
    await db.addHistory('http', 'GET', '/101', '', null, null);
    const all = await db.getHistory();
    expect(all).toHaveLength(300);
    expect(all.filter(row => row.protocol === 'ws')).toHaveLength(100);
    expect(all.filter(row => row.protocol === 'sse')).toHaveLength(100);
    expect((await db.getHistory('http')).map(row => row.url))
      .toEqual(Array.from({ length: 100 }, (_, i) => '/' + (101 - i)));
    expect(sqlite.prepare('SELECT COUNT(*) AS n FROM request_history').get()).toEqual({ n: 300 });

    await db.updateHistory(all[0].id, 'ws', null, '/changed', '', null, null);
    expect(sqlite.prepare("SELECT COUNT(*) AS n FROM request_history WHERE protocol = 'ws'").get()).toEqual({ n: 100 });
    expect((await db.getHistory('ws'))[0].url).toBe('/changed');
  });
});
