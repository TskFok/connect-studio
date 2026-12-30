import { fireEvent, screen, waitFor } from '@testing-library/react';
import { render } from '../../../test/renderWithQueries';
import { expect, it, vi } from 'vitest';
import { useRequestStore } from '../stores/requestStore';
import { useResponseStore } from '../stores/responseStore';
import { HistoryPanel } from './HistoryPanel';
import { FavoritesPanel } from './FavoritesPanel';

vi.mock('../lib/db', () => {
  const item = { protocol: 'http', method: 'GET', headers: '[]', created_at: 1 };
  return {
    updateProject: vi.fn(),
    getHistory: async () => [
      { ...item, id: 1, url: 'https://history.test', response_status: 201, response_body: 'saved' },
      { ...item, id: 2, url: 'https://empty.test' },
    ],
    getFavorites: async () => [{ ...item, id: 3, url: 'https://favorite.test', name: '收藏请求' }],
  };
});

it.each([
  ['https://history.test', 'saved'],
  ['https://empty.test', ''],
  ['https://favorite.test', ''],
])('选择 %s 只展示本条记录的响应，发送时不附带项目认证', async (url, body) => {
  const request = useRequestStore.getState();
  await request.loadFrom({
    protocol: 'http', url: '/a',
    source: {
      kind: 'project', projectId: 1, moduleId: 2, endpointId: 3,
      globalConfig: {
        baseUrl: 'https://project.test',
        headers: [{ key: 'Authorization', value: 'Bearer PROJECT', description: '' }],
        variables: [{ key: 'session', value: 'PROJECT', description: '', target: 'params' }],
      },
    },
  });
  expect(request.getResolvedForSend().headers.Authorization).toBe('Bearer PROJECT');
  useResponseStore.getState().setHttpResponse({ error: 'old', body: 'old', status: 500 });
  render(<><HistoryPanel protocol="http" /><FavoritesPanel protocol="http" /></>);
  fireEvent.click(await screen.findByText(url));
  await waitFor(() => expect(request.getResolvedForSend().url).toBe(url));
  expect(request.getResolvedForSend()).toMatchObject({ headers: {}, queryParams: {} });
  expect(JSON.stringify(request.getResolvedForSend())).not.toContain('PROJECT');
  const http = useResponseStore.getState().http;
  expect(http.body).toBe(body);
  expect(http.status).toBe(body ? 201 : undefined);
  expect(http.error).toBeUndefined();
});
