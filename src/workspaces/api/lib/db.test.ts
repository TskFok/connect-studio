import { beforeEach, describe, expect, it, vi } from 'vitest';

const invoke = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke }));

/** SQL、迁移与加解密在 Rust（api_store.rs）中测试，这里只验证前端与命令的契约。 */
describe('接口数据层命令', () => {
  beforeEach(() => {
    vi.resetModules();
    invoke.mockReset().mockResolvedValue(undefined);
  });

  it('初始化失败后允许重试，成功后复用同一次初始化', async () => {
    const db = await import('./db');
    invoke.mockRejectedValueOnce('不支持的接口数据库版本：2');
    await expect(db.initDb()).rejects.toBe('不支持的接口数据库版本：2');
    await db.initDb();
    await db.initDb();
    expect(invoke.mock.calls).toEqual([['api_init', undefined, undefined], ['api_init', undefined, undefined]]);
  });

  it('历史记录以业务明文提交给 Rust，缺省响应字段为 undefined', async () => {
    const db = await import('./db');
    await db.addHistory('http', 'GET', '/a', 'h', 'p', null, 200, 12, 'rh', 'rb', 'note');
    await db.updateHistory(7, 'sse', null, '/b', 'h', null, null);
    expect(invoke.mock.calls).toEqual([
      ['api_add_history', { entry: {
        protocol: 'http', method: 'GET', url: '/a', headers: 'h', params: 'p', body: null,
        responseStatus: 200, responseTimeMs: 12, responseHeaders: 'rh', responseBody: 'rb', remark: 'note',
      } }, undefined],
      ['api_update_history', { id: 7, entry: {
        protocol: 'sse', method: null, url: '/b', headers: 'h', params: null, body: null,
        responseStatus: undefined, responseTimeMs: undefined, responseHeaders: undefined,
        responseBody: undefined, remark: null,
      } }, undefined],
    ]);
  });

  it('批量读取先去重，空列表不发起命令', async () => {
    const db = await import('./db');
    invoke.mockResolvedValueOnce({ 1: [{ id: 3 }] }).mockResolvedValueOnce({ 3: [{ id: 9 }] });
    expect(await db.listModules(1)).toEqual([{ id: 3 }]);
    expect(await db.listEndpointsByModuleIds([3, 3, Number.NaN])).toEqual({ 3: [{ id: 9 }] });
    expect(await db.listModulesByProjectIds([])).toEqual({});
    await db.reorderModules(1, []);
    expect(invoke.mock.calls).toEqual([
      ['api_list_modules', { projectIds: [1] }, undefined],
      ['api_list_endpoints', { moduleIds: [3] }, undefined],
    ]);
  });

  it('接口字段补丁区分定义列与响应列，空补丁不写入', async () => {
    const db = await import('./db');
    await db.updateApiEndpoint(1, { url: '/x', params: null });
    await db.updateApiEndpointResponse(1, {
      response_status: 200, response_time_ms: 1, response_headers: null, response_body: 'b',
    });
    await db.updateApiEndpoint(1, { url: undefined });
    expect(invoke.mock.calls).toEqual([
      ['api_update_endpoint', { id: 1, patch: { url: '/x', params: null }, response: false }, undefined],
      ['api_update_endpoint', { id: 1, patch: {
        response_status: 200, response_time_ms: 1, response_headers: null, response_body: 'b',
      }, response: true }, undefined],
    ]);
  });

  it('排序、复制与移动调用对应命令', async () => {
    const db = await import('./db');
    await db.reorderModules(1, [3, 2]);
    await db.reorderEndpoints(2, [5]);
    await db.copyApiEndpoint(5, 4);
    await db.moveApiEndpoint(5, 4);
    expect(invoke.mock.calls).toEqual([
      ['api_reorder', { parentId: 1, ids: [3, 2], endpoints: false }, undefined],
      ['api_reorder', { parentId: 2, ids: [5], endpoints: true }, undefined],
      ['api_copy_endpoint', { id: 5, targetModuleId: 4 }, undefined],
      ['api_move_endpoint', { id: 5, targetModuleId: 4 }, undefined],
    ]);
  });

  it('项目树搜索去除空白并映射为层级结果', async () => {
    const db = await import('./db');
    expect(await db.searchProjectTree('   ')).toEqual([]);
    invoke.mockResolvedValueOnce([{
      kind: 'endpoint', project_id: 1, project_name: 'P', module_id: 2, module_name: 'M',
      endpoint_id: 3, endpoint_name: 'E', protocol: 'http', method: 'GET', url: '/u', match_text: 'E',
    }]);
    expect(await db.searchProjectTree(' E ')).toEqual([{
      kind: 'endpoint', projectId: 1, projectName: 'P', moduleId: 2, moduleName: 'M',
      endpointId: 3, endpointName: 'E', protocol: 'http', method: 'GET', url: '/u', matchText: 'E',
    }]);
    expect(invoke.mock.calls).toEqual([['api_search_project_tree', { keyword: 'E' }, undefined]]);
  });

  it('OpenAPI 导入整体交给 Rust 事务', async () => {
    const db = await import('./db');
    invoke.mockResolvedValueOnce(42);
    const modules = [{ name: 'm', sort_order: 0, endpoints: [] }];
    expect(await db.importProjectPayload(null, { name: 'P', global_config: '{}' }, modules)).toBe(42);
    expect(invoke).toHaveBeenCalledWith('api_import_project', {
      payload: { name: 'P', global_config: '{}', target: null, modules },
    }, undefined);
  });
});
