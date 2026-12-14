import type { SSERawEvent } from '../types';

export class SSEParser {
  private line = '';
  private afterCR = false;
  private data: string[] = [];
  private event?: string;
  private id?: string;

  parse(chunk: string, onEvent: (event: SSERawEvent) => void): void {
    if (!chunk) return;
    // CR 本身就是换行。下一块若从 LF 开始，只跳过配对的这一个字符。
    let start = this.afterCR && chunk.startsWith('\n') ? 1 : 0;
    this.afterCR = chunk.endsWith('\r');
    for (let i = start; i < chunk.length; i++) {
      if (chunk[i] !== '\r' && chunk[i] !== '\n') continue;
      this.consume(this.line + chunk.slice(start, i), onEvent);
      this.line = '';
      if (chunk[i] === '\r' && chunk[i + 1] === '\n') i++;
      start = i + 1;
    }
    this.line += chunk.slice(start);
  }

  flush(onEvent: (event: SSERawEvent) => void): void {
    if (this.line) this.consume(this.line, onEvent);
    this.consume('', onEvent);
    this.line = '';
    this.afterCR = false;
  }

  private consume(line: string, onEvent: (event: SSERawEvent) => void) {
    if (!line) {
      if (this.data.length) {
        const message: SSERawEvent = { data: this.data.join('\n') };
        if (this.event) message.event = this.event;
        if (this.id !== undefined) message.id = this.id;
        onEvent(message);
      }
      this.data = [];
      this.event = undefined;
      return;
    }
    if (line.startsWith(':')) return;
    const colon = line.indexOf(':');
    const field = colon < 0 ? line : line.slice(0, colon);
    const value = colon < 0 ? '' : line.slice(colon + 1).replace(/^ /, '');
    if (field === 'data') this.data.push(value);
    if (field === 'event') this.event = value;
    if (field === 'id' && !value.includes('\0')) this.id = value;
  }
}
