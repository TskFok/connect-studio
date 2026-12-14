import { message, save } from '@tauri-apps/plugin-dialog';
import { writeFile, writeTextFile } from '@tauri-apps/plugin-fs';
import type { HttpResponseState } from '../stores/responseStore';

export function formatResponseSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const megabytes = bytes >= 1024 ** 2;
  const value = bytes / (megabytes ? 1024 ** 2 : 1024);
  return `${Number(value.toFixed(1))} ${megabytes ? 'MB' : 'KB'}`;
}

const extensions = new Map(Object.entries({
  'application/json': 'json', 'application/xml': 'xml', 'application/pdf': 'pdf',
  'application/zip': 'zip', 'application/gzip': 'gz', 'application/octet-stream': 'bin',
  'text/html': 'html', 'text/xml': 'xml', 'text/plain': 'txt', 'text/csv': 'csv',
  'image/png': 'png', 'image/jpeg': 'jpg', 'image/gif': 'gif', 'image/webp': 'webp',
  'image/svg+xml': 'svg', 'audio/mpeg': 'mp3', 'video/mp4': 'mp4',
}));

function suggestedName({ headers, bodyBase64 }: HttpResponseState): string {
  const header = (name: string) => Object.entries(headers).find(([key]) => key.toLowerCase() === name)?.[1] ?? '';
  const disposition = header('content-disposition');
  const encoded = /(?:^|;)\s*filename\*\s*=\s*utf-8'[^']*'([^;\r\n]+)/i.exec(disposition);
  const plain = /(?:^|;)\s*filename\s*=\s*(?:"([^"]+)"|([^;\r\n]+))/i.exec(disposition);
  let name = plain?.[1] ?? plain?.[2] ?? '';
  if (encoded) {
    try {
      name = decodeURIComponent(encoded[1].trim());
    } catch {
      // 非法的百分号编码回退到普通文件名。
    }
  }
  // 响应头只能建议文件名，不能决定保存目录。
  name = (name.split(/[/\\]/).pop() ?? '').replace(/[<>:"|?*\x00-\x1f\u202a-\u202e]/g, '_')
    .trim().replace(/^\.+|[. ]+$/g, '');
  if (/\.[^.]+$/.test(name)) return name;
  const mime = header('content-type').split(';')[0].trim().toLowerCase();
  const ext = extensions.get(mime) ?? (mime.endsWith('+json') ? 'json' : bodyBase64 ? 'bin' : 'txt');
  return `${name || 'response'}.${ext}`;
}

export async function saveResponse(response: HttpResponseState) {
  try {
    const path = await save({
      title: response.truncated ? '保存已截断的响应' : '保存响应',
      defaultPath: suggestedName(response),
    });
    if (!path) return;
    if (response.bodyBase64 != null) {
      const binary = atob(response.bodyBase64);
      const bytes = new Uint8Array(binary.length);
      for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
      await writeFile(path, bytes);
    } else {
      await writeTextFile(path, response.body);
    }
  } catch (error) {
    await message(String(error), { title: '保存响应失败', kind: 'error' });
  }
}
