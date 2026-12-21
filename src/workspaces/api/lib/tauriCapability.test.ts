import { describe, expect, it } from 'vitest';
import defaultCapability from '../../../../src-tauri/capabilities/default.json';
import tauriConfig from '../../../../src-tauri/tauri.conf.json';

interface TauriCapability {
  permissions: Array<string | { identifier: string }>;
}

const capability = defaultCapability as TauriCapability;
const identifiers = capability.permissions.map((p) => (typeof p === 'string' ? p : p.identifier));

describe('Tauri capability', () => {
  it('允许前端同步应用原生主题', () => {
    expect(identifiers).toContain('core:app:allow-set-app-theme');
  });

  it('前端不能直接读写本机文件、执行 SQL 或向任意地址发 HTTP', () => {
    const forbidden = identifiers.filter((id) => /^(fs|sql|http|upload):/.test(id));
    expect(forbidden).toEqual([]);
  });

  it('资源协议只开放终端壁纸目录', () => {
    expect(tauriConfig.app.security.assetProtocol.scope).toEqual(['$APPDATA/terminal-wallpapers/*']);
  });
});
