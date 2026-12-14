import { describe, it, expect, vi, beforeEach } from 'vitest';

vi.mock('./db', () => ({
  importProjectPayload: vi.fn(),
  getProject: vi.fn(),
  listModules: vi.fn(),
  listEndpoints: vi.fn(),
  listEndpointsByModuleIds: vi.fn(),
}));

import * as db from './db';
import { buildProjectExportPayload, importProjectAsNew, importProjectMergeInto, type ApixProjectExportFile } from './projectImportExport';

describe('buildProjectExportPayload', () => {
  const projectRow = {
    id: 1,
    name: 'P',
    sort_order: 0,
    global_config: '{}',
    created_at: 0,
    updated_at: 0,
  };

  beforeEach(() => {
    vi.mocked(db.getProject).mockReset();
    vi.mocked(db.listModules).mockReset();
    vi.mocked(db.listEndpoints).mockReset();
    vi.mocked(db.listEndpointsByModuleIds).mockReset();
  });

  it('moduleIds 仅导出所选模块', async () => {
    vi.mocked(db.getProject).mockResolvedValue(projectRow);
    vi.mocked(db.listModules).mockResolvedValue([
      { id: 10, project_id: 1, name: 'A', sort_order: 0, created_at: 0, updated_at: 0 },
      { id: 20, project_id: 1, name: 'B', sort_order: 1, created_at: 0, updated_at: 0 },
    ]);
    vi.mocked(db.listEndpoints).mockResolvedValue([]);
    vi.mocked(db.listEndpointsByModuleIds).mockResolvedValue({});
    const p = await buildProjectExportPayload(1, { moduleIds: [20] });
    expect(p?.modules).toHaveLength(1);
    expect(p?.modules[0].name).toBe('B');
  });

  it('未传 moduleIds 时导出全部模块', async () => {
    vi.mocked(db.getProject).mockResolvedValue(projectRow);
    vi.mocked(db.listModules).mockResolvedValue([
      { id: 10, project_id: 1, name: 'A', sort_order: 0, created_at: 0, updated_at: 0 },
    ]);
    vi.mocked(db.listEndpoints).mockResolvedValue([]);
    vi.mocked(db.listEndpointsByModuleIds).mockResolvedValue({});
    const p = await buildProjectExportPayload(1);
    expect(p?.modules).toHaveLength(1);
  });

  it('moduleIds 为空数组时不含模块', async () => {
    vi.mocked(db.getProject).mockResolvedValue(projectRow);
    vi.mocked(db.listModules).mockResolvedValue([
      { id: 10, project_id: 1, name: 'A', sort_order: 0, created_at: 0, updated_at: 0 },
    ]);
    vi.mocked(db.listEndpoints).mockResolvedValue([]);
    vi.mocked(db.listEndpointsByModuleIds).mockResolvedValue({});
    const p = await buildProjectExportPayload(1, { moduleIds: [] });
    expect(p?.modules).toEqual([]);
  });

  it('从数据库构建导出对象时移除不可见旧 auth', async () => {
    vi.mocked(db.getProject).mockResolvedValue({
      ...projectRow,
      global_config: JSON.stringify({
        headers: [],
        variables: [],
        auth: { type: 'cookie', value: 'legacy-cookie-secret' },
      }),
    });
    vi.mocked(db.listModules).mockResolvedValue([]);
    vi.mocked(db.listEndpointsByModuleIds).mockResolvedValue({});

    const payload = await buildProjectExportPayload(1);
    const config = JSON.parse(payload!.project.global_config) as Record<string, unknown>;

    expect(payload?.project.global_config).not.toContain('legacy-cookie-secret');
    expect(config).not.toHaveProperty('auth');
  });
});

it('新建与合并 OpenAPI 各提交一次完整批次并去掉旧 auth', async () => {
  const payload: ApixProjectExportFile = {
    format: 'apix-project', version: 1, exportedAt: 1,
    project: { name: 'P', global_config: '{"auth":"old-secret"}' },
    modules: [1, 2].map(i => ({ name: 'A', sort_order: i, endpoints: [
      { name: 'E', protocol: 'http', method: 'POST', url: '/', headers: '[]', params: null,
        body: 'data', response_body: 'ok', sort_order: 0 },
    ] })),
  };
  vi.mocked(db.importProjectPayload).mockResolvedValue(77);
  expect(await importProjectAsNew(payload)).toBe(77);
  await importProjectMergeInto(42, payload);
  expect(db.importProjectPayload).toHaveBeenCalledTimes(2);
  expect(vi.mocked(db.importProjectPayload).mock.calls.map(([target]) => target)).toEqual([null, 42]);
  expect(vi.mocked(db.importProjectPayload).mock.calls[0][1].global_config).not.toContain('old-secret');
  expect(vi.mocked(db.importProjectPayload).mock.calls[1][2]).toEqual(payload.modules);
});
