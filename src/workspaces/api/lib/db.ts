import { invoke } from '@tauri-apps/api/core';
import Database from '@tauri-apps/plugin-sql';
import type { ApixExportedModule } from './projectImportExport';
import type { HistoryItem, FavoriteItem, ProjectRow, ModuleRow, ApiEndpointRow, ProjectSearchResult } from '../types';

let db: Database | null = null;

const DB_PATH = 'sqlite:connect-studio.db';
const SCHEMA_VERSION = 1;
const HISTORY_LIMIT = 100;

const DEFAULT_GLOBAL_CONFIG = '{"headers":[],"variables":[]}';

let initialization: Promise<void> | null = null;

export function initDb(): Promise<void> {
  initialization ??= initializeDb().catch((error) => {
    initialization = null;
    throw error;
  });
  return initialization;
}

async function initializeDb(): Promise<void> {
  const database = await Database.load(DB_PATH);
  await database.execute('PRAGMA foreign_keys = ON');
  const [row] = await database.select<{ user_version: number }[]>('PRAGMA user_version');
  const version = row?.user_version;
  if (!Number.isInteger(version) || version < 0 || version > SCHEMA_VERSION) {
    throw new Error(`不支持的接口数据库版本：${version}`);
  }
  // 每一版使用独立的版本门槛，全部步骤成功后才标记完成，中断后可重试。
  if (version < 1) {
    await migrateToV1(database);
    await database.execute('PRAGMA user_version = 1');
  }
  // 字段加密有独立事务，即使结构已升级也必须检查旧明文。
  await invoke('migrate_api_vault');
  db = database;
}

async function migrateToV1(database: Database): Promise<void> {
  await database.execute(`
    CREATE TABLE IF NOT EXISTS request_history (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      protocol TEXT NOT NULL,
      method TEXT,
      url TEXT NOT NULL,
      headers TEXT,
      params TEXT,
      body TEXT,
      created_at INTEGER NOT NULL,
      remark TEXT,
      response_status INTEGER,
      response_time_ms INTEGER,
      response_headers TEXT,
      response_body TEXT
    )
  `);

  await database.execute(`
    CREATE TABLE IF NOT EXISTS favorites (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      name TEXT NOT NULL,
      protocol TEXT NOT NULL,
      method TEXT,
      url TEXT NOT NULL,
      headers TEXT,
      params TEXT,
      body TEXT,
      created_at INTEGER NOT NULL,
      updated_at INTEGER NOT NULL
    )
  `);

  await database.execute(`
    CREATE TABLE IF NOT EXISTS projects (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      name TEXT NOT NULL,
      sort_order INTEGER NOT NULL DEFAULT 0,
      global_config TEXT NOT NULL,
      created_at INTEGER NOT NULL,
      updated_at INTEGER NOT NULL
    )
  `);

  await database.execute(`
    CREATE TABLE IF NOT EXISTS modules (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      name TEXT NOT NULL,
      sort_order INTEGER NOT NULL DEFAULT 0,
      created_at INTEGER NOT NULL,
      updated_at INTEGER NOT NULL
    )
  `);

  await database.execute(`
    CREATE TABLE IF NOT EXISTS api_endpoints (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      module_id INTEGER NOT NULL REFERENCES modules(id) ON DELETE CASCADE,
      name TEXT NOT NULL,
      protocol TEXT NOT NULL,
      method TEXT,
      url TEXT NOT NULL,
      headers TEXT,
      params TEXT,
      body TEXT,
      response_status INTEGER,
      response_time_ms INTEGER,
      response_headers TEXT,
      response_body TEXT,
      sort_order INTEGER NOT NULL DEFAULT 0,
      created_at INTEGER NOT NULL,
      updated_at INTEGER NOT NULL
    )
  `);

  async function inspect(table: 'request_history' | 'favorites' | 'api_endpoints') {
    const columns = await database.select<{ name: string }[]>(`PRAGMA table_info(${table})`);
    const existing = new Set(columns.map(c => c.name.toLowerCase()));
    return async (name: string, type = 'TEXT') => {
      if (!existing.has(name)) await database.execute(`ALTER TABLE ${table} ADD COLUMN ${name} ${type}`);
    };
  }
  const history = await inspect('request_history');
  const favorites = await inspect('favorites');
  const endpoints = await inspect('api_endpoints');
  await history('params');
  await history('response_status', 'INTEGER');
  await history('response_time_ms', 'INTEGER');
  await history('response_headers');
  await history('response_body');
  await history('remark');
  await favorites('params');
  await endpoints('params');
  await endpoints('response_status', 'INTEGER');
  await endpoints('response_time_ms', 'INTEGER');
  await endpoints('response_headers');
  await endpoints('response_body');
  await database.execute('CREATE INDEX IF NOT EXISTS idx_modules_project ON modules(project_id)');
  await database.execute('CREATE INDEX IF NOT EXISTS idx_endpoints_module ON api_endpoints(module_id)');
  await database.execute(`CREATE INDEX IF NOT EXISTS idx_history_protocol_recent
    ON request_history(protocol, created_at DESC, id DESC)`);
  // 旧库按时间戳裁剪时可能留下超过上限的同毫秒记录。
  await database.execute(`DELETE FROM request_history WHERE id IN (
    SELECT id FROM (
      SELECT id, ROW_NUMBER() OVER (PARTITION BY protocol ORDER BY created_at DESC, id DESC) AS position
      FROM request_history
    ) WHERE position > ${HISTORY_LIMIT}
  )`);
}

function getDb(): Database {
  if (!db) throw new Error('Database not initialized');
  return db;
}

const protectedFields = [
  'global_config', 'headers', 'params', 'body', 'response_headers', 'response_body',
] as const;
type ProtectedField = typeof protectedFields[number];
type ProtectedRow = Partial<Record<ProtectedField, string | null>>;

/** 每次读写只进行一次批量 IPC。数据库与表单之间只传业务值，密钥留在 Rust。 */
async function transformFields<T extends ProtectedRow>(rows: T[], encrypt: boolean): Promise<T[]> {
  const result = rows.map(row => ({ ...row }));
  const fields: [ProtectedField, string][] = [];
  const targets: [ProtectedRow, ProtectedField][] = [];
  for (const row of result) {
    for (const field of protectedFields) {
      const value = row[field];
      if (!value || (!encrypt && !value.startsWith('cs-api-enc:'))) continue;
      fields.push([field, value]);
      targets.push([row, field]);
    }
  }
  if (!fields.length) return result;
  const values = await invoke<string[]>('api_vault_fields', { encrypt, fields });
  if (!Array.isArray(values) || values.length !== fields.length ||
      values.some(v => typeof v !== 'string' || (encrypt && !v.startsWith('cs-api-enc:v1:')))) {
    throw new Error('API 敏感字段处理失败');
  }
  targets.forEach(([row, field], i) => { row[field] = values[i]; });
  return result;
}

const MAX_STORED_BODY_BYTES = 1024 * 1024;
const TRUNCATED = '\n[响应已截断，数据库仅保留前缀]';

/** 在加密前按 UTF-8 字节限制体积，encodeInto 不会切开多字节字符。 */
export function limitResponseBody<T extends string | null | undefined>(body: T): T | string {
  if (!body || body.length * 3 <= MAX_STORED_BODY_BYTES) return body;
  const encoder = new TextEncoder();
  const buffer = new Uint8Array(MAX_STORED_BODY_BYTES);
  if (encoder.encodeInto(body, buffer).read === body.length) return body;
  const limit = MAX_STORED_BODY_BYTES - encoder.encode(TRUNCATED).length;
  const { read } = encoder.encodeInto(body, buffer.subarray(0, limit));
  return body.slice(0, read) + TRUNCATED;
}

async function protect<T extends ProtectedRow>(row: T): Promise<T> {
  const safe = row.response_body ? { ...row, response_body: limitResponseBody(row.response_body) } : row;
  return (await transformFields([safe], true))[0];
}

async function selectProtected<T extends ProtectedRow>(
  sql: string, params: unknown[] = []
): Promise<T[]> {
  return transformFields(await getDb().select<T[]>(sql, params), false);
}

async function trimHistory(database: Database, protocol: string): Promise<void> {
  await database.execute(
    `DELETE FROM request_history WHERE protocol = ? AND id NOT IN (
      SELECT id FROM request_history WHERE protocol = ?
      ORDER BY created_at DESC, id DESC LIMIT ${HISTORY_LIMIT}
    )`,
    [protocol, protocol]
  );
}

export async function addHistory(
  protocol: string,
  method: string | null,
  url: string,
  headers: string,
  params: string | null,
  body: string | null,
  responseStatus?: number,
  responseTimeMs?: number,
  responseHeaders?: string,
  responseBody?: string,
  remark?: string | null
): Promise<void> {
  await initDb();
  const database = getDb();
  const now = Date.now();
  const safe = await protect({
    headers, params, body, response_headers: responseHeaders, response_body: responseBody,
  });
  await database.execute(
    `INSERT INTO request_history (protocol, method, url, headers, params, body, remark, created_at, response_status, response_time_ms, response_headers, response_body)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)`,
    [
      protocol,
      method || null,
      url,
      safe.headers,
      safe.params,
      safe.body,
      remark ?? null,
      now,
      responseStatus ?? null,
      responseTimeMs ?? null,
      safe.response_headers ?? null,
      safe.response_body ?? null,
    ]
  );

  await trimHistory(database, protocol);
}

export async function updateHistory(
  id: number,
  protocol: string,
  method: string | null,
  url: string,
  headers: string,
  params: string | null,
  body: string | null,
  responseStatus?: number,
  responseTimeMs?: number,
  responseHeaders?: string,
  responseBody?: string,
  remark?: string | null
): Promise<void> {
  await initDb();
  const database = getDb();
  const now = Date.now();
  const safe = await protect({
    headers, params, body, response_headers: responseHeaders, response_body: responseBody,
  });
  await database.execute(
    `UPDATE request_history
     SET protocol = $1, method = $2, url = $3, headers = $4, params = $5, body = $6,
         remark = $7,
         created_at = $8, response_status = $9, response_time_ms = $10,
         response_headers = $11, response_body = $12
     WHERE id = $13`,
    [
      protocol,
      method || null,
      url,
      safe.headers,
      safe.params,
      safe.body,
      remark ?? null,
      now,
      responseStatus ?? null,
      responseTimeMs ?? null,
      safe.response_headers ?? null,
      safe.response_body ?? null,
      id,
    ]
  );
  await trimHistory(database, protocol);
}

export async function getHistory(protocol?: string): Promise<HistoryItem[]> {
  await initDb();
  const where = protocol ? ' WHERE protocol = $1' : '';
  const limit = protocol ? HISTORY_LIMIT : HISTORY_LIMIT * 3;
  return selectProtected<HistoryItem>(
    `SELECT * FROM request_history${where} ORDER BY created_at DESC, id DESC LIMIT ${limit}`,
    protocol ? [protocol] : []
  );
}

export async function clearHistory(): Promise<void> {
  await initDb();
  const database = getDb();
  await database.execute('DELETE FROM request_history');
}

export async function deleteHistoryById(id: number): Promise<void> {
  await initDb();
  const database = getDb();
  await database.execute('DELETE FROM request_history WHERE id = $1', [id]);
}

export async function getHistoryById(id: number): Promise<HistoryItem | null> {
  await initDb();
  const rows = await selectProtected<HistoryItem>('SELECT * FROM request_history WHERE id = $1', [id]);
  return rows[0] ?? null;
}

export async function addFavorite(
  name: string,
  protocol: string,
  method: string | null,
  url: string,
  headers: string,
  params: string | null,
  body: string | null
): Promise<number> {
  await initDb();
  const database = getDb();
  const now = Date.now();
  const safe = await protect({ headers, params, body });
  const result = await database.execute(
    `INSERT INTO favorites (name, protocol, method, url, headers, params, body, created_at, updated_at)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)`,
    [name, protocol, method || null, url, safe.headers, safe.params, safe.body, now, now]
  );
  return result.lastInsertId ?? 0;
}

export async function getFavorites(protocol?: string): Promise<FavoriteItem[]> {
  await initDb();
  let query = 'SELECT * FROM favorites ORDER BY updated_at DESC';
  const params: unknown[] = [];

  if (protocol) {
    query = 'SELECT * FROM favorites WHERE protocol = $1 ORDER BY updated_at DESC';
    params.push(protocol);
  }

  return selectProtected<FavoriteItem>(query, params);
}

export async function updateFavorite(
  id: number,
  name: string,
  protocol: string,
  method: string | null,
  url: string,
  headers: string,
  params: string | null,
  body: string | null
): Promise<void> {
  await initDb();
  const database = getDb();
  const now = Date.now();
  const safe = await protect({ headers, params, body });
  await database.execute(
    `UPDATE favorites SET name = $1, protocol = $2, method = $3, url = $4, headers = $5, params = $6, body = $7, updated_at = $8 WHERE id = $9`,
    [name, protocol, method || null, url, safe.headers, safe.params, safe.body, now, id]
  );
}

export async function deleteFavorite(id: number): Promise<void> {
  await initDb();
  const database = getDb();
  await database.execute('DELETE FROM favorites WHERE id = $1', [id]);
}

export async function getFavoriteById(id: number): Promise<FavoriteItem | null> {
  await initDb();
  const rows = await selectProtected<FavoriteItem>('SELECT * FROM favorites WHERE id = $1', [id]);
  return rows[0] ?? null;
}

// --- Projects / modules / api_endpoints ---

export async function listProjects(): Promise<ProjectRow[]> {
  await initDb();
  return selectProtected<ProjectRow>(
    'SELECT * FROM projects ORDER BY sort_order ASC, id ASC'
  );
}

export async function getProject(id: number): Promise<ProjectRow | null> {
  await initDb();
  const rows = await selectProtected<ProjectRow>('SELECT * FROM projects WHERE id = $1', [id]);
  return rows[0] ?? null;
}

export async function addProject(name: string): Promise<number> {
  await initDb();
  const database = getDb();
  const now = Date.now();
  const maxRows = await database.select<[{ m: number | null }]>(
    'SELECT MAX(sort_order) as m FROM projects'
  );
  const sortOrder = (maxRows[0]?.m ?? -1) + 1;
  const safe = await protect({ global_config: DEFAULT_GLOBAL_CONFIG });
  const result = await database.execute(
    `INSERT INTO projects (name, sort_order, global_config, created_at, updated_at)
     VALUES ($1, $2, $3, $4, $5)`,
    [name.trim() || '未命名项目', sortOrder, safe.global_config, now, now]
  );
  return result.lastInsertId ?? 0;
}

export async function updateProject(
  id: number,
  patch: { name?: string; global_config?: string; sort_order?: number }
): Promise<void> {
  await initDb();
  const database = getDb();
  const now = Date.now();
  const row = await getProject(id);
  if (!row) return;
  const safe = await protect({ global_config: patch.global_config ?? row.global_config });
  await database.execute(
    `UPDATE projects SET name = $1, global_config = $2, sort_order = $3, updated_at = $4 WHERE id = $5`,
    [
      patch.name ?? row.name,
      safe.global_config,
      patch.sort_order ?? row.sort_order,
      now,
      id,
    ]
  );
}

export async function deleteProject(id: number): Promise<void> {
  await initDb();
  const database = getDb();
  await database.execute('DELETE FROM projects WHERE id = $1', [id]);
}

export async function listModules(projectId: number): Promise<ModuleRow[]> {
  await initDb();
  const database = getDb();
  return database.select<ModuleRow[]>(
    'SELECT * FROM modules WHERE project_id = $1 ORDER BY sort_order ASC, id ASC',
    [projectId]
  );
}

function buildInClause(ids: number[]): { clause: string; params: number[] } {
  const uniq = Array.from(new Set(ids.filter((id) => Number.isFinite(id))));
  return {
    clause: uniq.map((_, idx) => `$${idx + 1}`).join(', '),
    params: uniq,
  };
}

function groupRowsByNumberKey<T>(rows: T[], key: keyof T): Record<number, T[]> {
  const out: Record<number, T[]> = {};
  for (const row of rows) {
    const id = Number(row[key]);
    if (!Number.isFinite(id)) continue;
    if (!out[id]) out[id] = [];
    out[id].push(row);
  }
  return out;
}

export async function listModulesByProjectIds(projectIds: number[]): Promise<Record<number, ModuleRow[]>> {
  await initDb();
  const { clause, params } = buildInClause(projectIds);
  if (!clause) return {};
  const database = getDb();
  const rows = await database.select<ModuleRow[]>(
    `SELECT * FROM modules WHERE project_id IN (${clause}) ORDER BY project_id ASC, sort_order ASC, id ASC`,
    params
  );
  return groupRowsByNumberKey(rows, 'project_id');
}

export async function addModule(projectId: number, name: string, sortOrderOverride?: number): Promise<number> {
  await initDb();
  const database = getDb();
  const now = Date.now();
  let sortOrder: number;
  if (sortOrderOverride !== undefined) {
    sortOrder = sortOrderOverride;
  } else {
    const maxRows = await database.select<[{ m: number | null }]>(
      'SELECT MAX(sort_order) as m FROM modules WHERE project_id = $1',
      [projectId]
    );
    sortOrder = (maxRows[0]?.m ?? -1) + 1;
  }
  const result = await database.execute(
    `INSERT INTO modules (project_id, name, sort_order, created_at, updated_at)
     VALUES ($1, $2, $3, $4, $5)`,
    [projectId, name.trim() || '未命名模块', sortOrder, now, now]
  );
  return result.lastInsertId ?? 0;
}

export async function updateModule(
  id: number,
  patch: { name?: string; sort_order?: number }
): Promise<void> {
  await initDb();
  const database = getDb();
  const now = Date.now();
  const rows = await database.select<ModuleRow[]>('SELECT * FROM modules WHERE id = $1', [id]);
  const row = rows[0];
  if (!row) return;
  await database.execute(
    `UPDATE modules SET name = $1, sort_order = $2, updated_at = $3 WHERE id = $4`,
    [patch.name ?? row.name, patch.sort_order ?? row.sort_order, now, id]
  );
}

export async function deleteModule(id: number): Promise<void> {
  await initDb();
  const database = getDb();
  await database.execute('DELETE FROM modules WHERE id = $1', [id]);
}

export async function listEndpoints(moduleId: number): Promise<ApiEndpointRow[]> {
  await initDb();
  return selectProtected<ApiEndpointRow>(
    'SELECT * FROM api_endpoints WHERE module_id = $1 ORDER BY sort_order ASC, id ASC',
    [moduleId]
  );
}

export async function listEndpointsByModuleIds(moduleIds: number[]): Promise<Record<number, ApiEndpointRow[]>> {
  await initDb();
  const { clause, params } = buildInClause(moduleIds);
  if (!clause) return {};
  const rows = await selectProtected<ApiEndpointRow>(
    `SELECT * FROM api_endpoints WHERE module_id IN (${clause}) ORDER BY module_id ASC, sort_order ASC, id ASC`,
    params
  );
  return groupRowsByNumberKey(rows, 'module_id');
}

export async function getEndpoint(id: number): Promise<ApiEndpointRow | null> {
  await initDb();
  const rows = await selectProtected<ApiEndpointRow>('SELECT * FROM api_endpoints WHERE id = $1', [id]);
  return rows[0] ?? null;
}

export async function getModuleById(id: number): Promise<ModuleRow | null> {
  await initDb();
  const database = getDb();
  const rows = await database.select<ModuleRow[]>('SELECT * FROM modules WHERE id = $1', [id]);
  return rows[0] ?? null;
}

export async function addApiEndpoint(
  moduleId: number,
  name: string,
  protocol: string,
  method: string | null,
  url: string,
  headers: string,
  params: string | null,
  body: string | null,
  sortOrderOverride?: number
): Promise<number> {
  await initDb();
  const database = getDb();
  const now = Date.now();
  let sortOrder: number;
  if (sortOrderOverride !== undefined) {
    sortOrder = sortOrderOverride;
  } else {
    const maxRows = await database.select<[{ m: number | null }]>(
      'SELECT MAX(sort_order) as m FROM api_endpoints WHERE module_id = $1',
      [moduleId]
    );
    sortOrder = (maxRows[0]?.m ?? -1) + 1;
  }
  const safe = await protect({ headers, params, body });
  const result = await database.execute(
    `INSERT INTO api_endpoints (module_id, name, protocol, method, url, headers, params, body, sort_order, created_at, updated_at)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)`,
    [
      moduleId,
      name.trim() || '未命名接口',
      protocol,
      method,
      url,
      safe.headers,
      safe.params,
      safe.body,
      sortOrder,
      now,
      now,
    ]
  );
  return result.lastInsertId ?? 0;
}

const definitionColumns = ['name', 'protocol', 'method', 'url', 'headers', 'params', 'body', 'sort_order'] as const;
const responseColumns = ['response_status', 'response_time_ms', 'response_headers', 'response_body'] as const;

/** 仅从固定白名单构造列名，显式 null 表示清空，缺省字段完全不写入。 */
async function writeEndpointColumns(
  id: number,
  patch: Partial<ApiEndpointRow>,
  allowed: readonly (keyof ApiEndpointRow)[]
) {
  const columns = allowed.filter(key => patch[key] !== undefined);
  if (!columns.length) return;
  await initDb();
  const safe = await protect(Object.fromEntries(columns.map(key => [key, patch[key]])) as Partial<ApiEndpointRow>);
  const assignments = columns.map((key, i) => `${key} = $${i + 1}`);
  await getDb().execute(
    `UPDATE api_endpoints SET ${assignments.join(', ')}, updated_at = $${columns.length + 1} WHERE id = $${columns.length + 2}`,
    [...columns.map(key => safe[key]), Date.now(), id]
  );
}

export function updateApiEndpoint(id: number, patch: Partial<Pick<ApiEndpointRow, typeof definitionColumns[number]>>) {
  return writeEndpointColumns(id, patch, definitionColumns);
}

export function updateApiEndpointResponse(id: number, patch: Pick<ApiEndpointRow, typeof responseColumns[number]>) {
  return writeEndpointColumns(id, patch, responseColumns);
}

/** Rust 在单一事务中批量加密并插入整个 OpenAPI 项目。 */
export async function importProjectPayload(
  target: number | null,
  project: { name: string; global_config: string },
  modules: ApixExportedModule[]
): Promise<number> {
  await initDb();
  return invoke<number>('import_api_project', {
    payload: {
      ...project, target, now: Date.now(),
      modules: modules.map(module => ({
        ...module,
        endpoints: module.endpoints.map(ep => ({ ...ep, response_body: limitResponseBody(ep.response_body) })),
      })),
    },
  });
}

export async function deleteApiEndpoint(id: number): Promise<void> {
  await initDb();
  const database = getDb();
  await database.execute('DELETE FROM api_endpoints WHERE id = $1', [id]);
}

async function getNextEndpointSortOrder(moduleId: number): Promise<number> {
  const database = getDb();
  const rows = await database.select<[{ m: number | null }]>(
    'SELECT MAX(sort_order) as m FROM api_endpoints WHERE module_id = $1',
    [moduleId]
  );
  return (rows[0]?.m ?? -1) + 1;
}

export async function copyApiEndpoint(id: number, targetModuleId: number): Promise<number> {
  await initDb();
  const database = getDb();
  const row = await getEndpoint(id);
  if (!row) return 0;
  const source = await protect(row);
  const now = Date.now();
  const sortOrder = await getNextEndpointSortOrder(targetModuleId);
  const result = await database.execute(
    `INSERT INTO api_endpoints (
      module_id, name, protocol, method, url, headers, params, body, sort_order,
      response_status, response_time_ms, response_headers, response_body, created_at, updated_at
    ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)`,
    [
      targetModuleId,
      `${source.name} 副本`,
      source.protocol,
      source.method,
      source.url,
      source.headers,
      source.params,
      source.body,
      sortOrder,
      source.response_status ?? null,
      source.response_time_ms ?? null,
      source.response_headers ?? null,
      source.response_body ?? null,
      now,
      now,
    ]
  );
  return result.lastInsertId ?? 0;
}

export async function moveApiEndpoint(id: number, targetModuleId: number): Promise<void> {
  await initDb();
  const database = getDb();
  const sortOrder = await getNextEndpointSortOrder(targetModuleId);
  await database.execute(
    'UPDATE api_endpoints SET module_id = $1, sort_order = $2, updated_at = $3 WHERE id = $4',
    [targetModuleId, sortOrder, Date.now(), id]
  );
}

export async function reorderModules(projectId: number, moduleIds: number[]): Promise<void> {
  if (!moduleIds.length) return;
  await initDb();
  const database = getDb();
  const now = Date.now();
  await database.execute(
    `UPDATE modules SET sort_order = positions.key, updated_at = $1
     FROM json_each($2) AS positions WHERE modules.id = positions.value AND project_id = $3`,
    [now, JSON.stringify(moduleIds), projectId]
  );
}

export async function reorderEndpoints(moduleId: number, endpointIds: number[]): Promise<void> {
  if (!endpointIds.length) return;
  await initDb();
  const database = getDb();
  const now = Date.now();
  await database.execute(
    `UPDATE api_endpoints SET sort_order = positions.key, updated_at = $1
     FROM json_each($2) AS positions WHERE api_endpoints.id = positions.value AND module_id = $3`,
    [now, JSON.stringify(endpointIds), moduleId]
  );
}

interface ProjectSearchDbRow {
  kind: 'project' | 'module' | 'endpoint';
  project_id: number;
  project_name: string;
  module_id?: number | null;
  module_name?: string | null;
  endpoint_id?: number | null;
  endpoint_name?: string | null;
  protocol?: string | null;
  method?: string | null;
  url?: string | null;
  match_text?: string | null;
}

export async function searchProjectTree(keyword: string): Promise<ProjectSearchResult[]> {
  await initDb();
  const q = keyword.trim();
  if (!q) return [];
  const like = `%${q}%`;
  const database = getDb();
  const rows = await database.select<ProjectSearchDbRow[]>(
    `SELECT
       CASE
         WHEN e.id IS NOT NULL AND (
           e.name LIKE $1 OR e.url LIKE $1 OR COALESCE(e.method, '') LIKE $1
         ) THEN 'endpoint'
         WHEN m.id IS NOT NULL AND m.name LIKE $1 THEN 'module'
         ELSE 'project'
       END AS kind,
       p.id AS project_id,
       p.name AS project_name,
       m.id AS module_id,
       m.name AS module_name,
       e.id AS endpoint_id,
       e.name AS endpoint_name,
       e.protocol AS protocol,
       e.method AS method,
       e.url AS url,
       COALESCE(e.name, e.url, m.name, p.name) AS match_text
     FROM projects p
     LEFT JOIN modules m ON m.project_id = p.id
     LEFT JOIN api_endpoints e ON e.module_id = m.id
     WHERE p.name LIKE $1
        OR m.name LIKE $1
        OR e.name LIKE $1
        OR e.url LIKE $1
        OR COALESCE(e.method, '') LIKE $1
     ORDER BY p.sort_order ASC, p.id ASC, m.sort_order ASC, m.id ASC, e.sort_order ASC, e.id ASC
     LIMIT 100`,
    [like]
  );
  return rows.map((row) => ({
    kind: row.kind,
    projectId: row.project_id,
    projectName: row.project_name,
    moduleId: row.module_id ?? null,
    moduleName: row.module_name ?? null,
    endpointId: row.endpoint_id ?? null,
    endpointName: row.endpoint_name ?? null,
    protocol: (row.protocol as ProjectSearchResult['protocol']) ?? null,
    method: row.method ?? null,
    url: row.url ?? null,
    matchText: row.match_text ?? null,
  }));
}
