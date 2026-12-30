import { act, fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import * as db from '../lib/db';
import type { ApiEndpointRow, FavoriteItem, HistoryItem, ModuleRow, ProjectRow } from '../types';
import { FavoritesPanel } from './FavoritesPanel';
import { HistoryPanel } from './HistoryPanel';
import { ProjectTreePanel } from './ProjectTreePanel';

vi.mock('../lib/db');
vi.mock('@tauri-apps/plugin-dialog', () => ({ confirm: vi.fn().mockResolvedValue(true), message: vi.fn() }));

/** 执行操作，并等待读取完成、结果通知到界面；react-query 在下一个宏任务才发出通知。 */
function settle(action: () => void) {
  return act(async () => {
    action();
    await new Promise((resolve) => setTimeout(resolve, 20));
  });
}

function deferCalls<T>(mock: (...args: never[]) => Promise<T>) {
  const calls: { resolve: (value: T) => void; reject: (e: unknown) => void }[] = [];
  vi.mocked(mock).mockImplementation(() => new Promise<T>((resolve, reject) => { calls.push({ resolve, reject }); }));
  return calls;
}

const item = (id: number, url: string) => ({ id, protocol: 'http', method: 'GET', url }) as HistoryItem;
const favorite = (id: number, name: string) => ({ ...item(id, `https://${name}.test`), name }) as unknown as FavoriteItem;
const project = (id: number, name: string) => ({ id, name, global_config: '{}' }) as ProjectRow;

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  vi.mocked(db.listModulesByProjectIds).mockResolvedValue({});
  vi.mocked(db.listEndpointsByModuleIds).mockResolvedValue({});
});

describe('收藏', () => {
  it('连续删除时，较早的读取迟到不会恢复已删除的收藏', async () => {
    const { confirm } = await import('@tauri-apps/plugin-dialog');
    vi.mocked(confirm).mockResolvedValue(true);
    vi.mocked(db.deleteFavorite).mockResolvedValue(undefined);
    const calls = deferCalls(db.getFavorites);
    render(<FavoritesPanel protocol="http" />);
    await settle(() => calls[0]!.resolve([favorite(1, '甲'), favorite(2, '乙')]));
    await settle(() => fireEvent.click(screen.getAllByRole('button', { name: '删除此收藏' })[0]!));
    await settle(() => fireEvent.click(screen.getAllByRole('button', { name: '删除此收藏' })[1]!));
    await settle(() => calls[2]!.resolve([]));
    await settle(() => calls[1]!.resolve([favorite(2, '乙')]));
    expect(screen.getByText('暂无收藏')).toBeVisible();
  });

  it('读取失败时保留已有列表', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    vi.mocked(db.deleteFavorite).mockResolvedValue(undefined);
    const { confirm } = await import('@tauri-apps/plugin-dialog');
    vi.mocked(confirm).mockResolvedValue(true);
    const calls = deferCalls(db.getFavorites);
    render(<FavoritesPanel protocol="http" />);
    await settle(() => calls[0]!.resolve([favorite(1, '甲')]));
    await settle(() => fireEvent.click(screen.getByRole('button', { name: '删除此收藏' })));
    await settle(() => calls[1]!.reject('数据库被占用'));
    expect(screen.getByText('甲')).toBeVisible();
  });
});

it('历史读取失败时提示，切换协议后重新读取', async () => {
  const calls = deferCalls(db.getHistory);
  const { rerender } = render(<HistoryPanel protocol="http" />);
  expect(screen.getByText('加载中...')).toBeVisible();
  await settle(() => calls[0]!.reject('数据库被占用'));
  expect(screen.getByRole('alert')).toHaveTextContent('历史记录加载失败');
  rerender(<HistoryPanel protocol="ws" />);
  await settle(() => calls[1]!.resolve([{ ...item(1, 'wss://a.test'), protocol: 'ws' }]));
  expect(screen.getByText('wss://a.test')).toBeVisible();
  expect(db.getHistory).toHaveBeenLastCalledWith('ws');
});

describe('项目树', () => {
  const module = { id: 10, project_id: 1, name: '用户模块' } as ModuleRow;
  const endpoint = { id: 100, module_id: 10, name: '登录接口', protocol: 'http', method: 'GET', url: '' } as ApiEndpointRow;
  const rename = async (label: string, name: string) => {
    fireEvent.click(screen.getByRole('button', { name: label }));
    fireEvent.change(screen.getByPlaceholderText('项目名称'), { target: { value: name } });
    await settle(() => fireEvent.click(screen.getByRole('button', { name: '确定' })));
  };

  it('写入后较早的读取迟到时，仍显示写入后的内容', async () => {
    vi.mocked(db.updateProject).mockResolvedValue(undefined);
    const calls = deferCalls(db.listProjects);
    render(<ProjectTreePanel />);
    await settle(() => calls[0]!.resolve([project(1, '原名')]));
    await rename('重命名项目', '第一次改名');
    const first = calls.length;
    await rename('重命名项目', '第二次改名');
    expect(calls.length).toBeGreaterThan(first);
    await settle(() => calls.slice(first).forEach((call) => call.resolve([project(1, '第二次改名')])));
    await settle(() => calls.slice(1, first).forEach((call) => call.resolve([project(1, '第一次改名')])));
    expect(screen.getByText('第二次改名')).toBeVisible();
  });

  it('重新读取后保留折叠状态，新增的项目默认展开', async () => {
    vi.mocked(db.updateProject).mockResolvedValue(undefined);
    vi.mocked(db.listProjects).mockResolvedValue([project(1, '甲')]);
    vi.mocked(db.listModulesByProjectIds).mockResolvedValue({ 1: [module] });
    vi.mocked(db.listEndpointsByModuleIds).mockResolvedValue({ 10: [endpoint] });
    const onEndpointCountChange = vi.fn();
    render(<ProjectTreePanel onEndpointCountChange={onEndpointCountChange} />);
    await settle(() => undefined);
    expect(screen.getByText('登录接口')).toBeVisible();
    expect(onEndpointCountChange).toHaveBeenLastCalledWith(1);

    await settle(() => fireEvent.click(screen.getByRole('button', { name: '甲' })));
    expect(screen.queryByText('用户模块')).toBeNull();
    vi.mocked(db.listProjects).mockResolvedValue([project(1, '甲'), project(2, '乙')]);
    vi.mocked(db.listModulesByProjectIds).mockResolvedValue({
      1: [module], 2: [{ ...module, id: 20, project_id: 2, name: '订单模块' }],
    });
    fireEvent.click(screen.getByRole('button', { name: '重命名项目' }));
    await settle(() => fireEvent.click(screen.getByRole('button', { name: '确定' })));
    expect(screen.getByText('订单模块')).toBeVisible();
    expect(screen.queryByText('用户模块')).toBeNull();
    expect(JSON.parse(localStorage.getItem('cs.api.project-tree-expanded-projects')!)).toEqual({ 1: false, 2: true });
  });

  it('搜索词变化后忽略较早搜索的结果', async () => {
    vi.mocked(db.listProjects).mockResolvedValue([project(1, '甲')]);
    const calls = deferCalls(db.searchProjectTree);
    render(<ProjectTreePanel />);
    await settle(() => undefined);
    const search = screen.getByRole('searchbox');
    const type = async (value: string, count: number) => {
      fireEvent.change(search, { target: { value } });
      await vi.waitFor(() => expect(calls).toHaveLength(count));
    };
    const result = (projectName: string) => ({ projectId: 1, moduleId: null, endpointId: null, projectName }) as never;
    await type('旧', 1);
    await type('新', 2);
    await settle(() => calls[1]!.resolve([result('新结果')]));
    await settle(() => calls[0]!.resolve([result('旧结果')]));
    expect(screen.getAllByText(/新结果/)[0]).toBeVisible();
    expect(screen.queryByText(/旧结果/)).toBeNull();
  });
});
