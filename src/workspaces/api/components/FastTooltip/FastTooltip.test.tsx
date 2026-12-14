// @vitest-environment happy-dom
import { readFileSync } from 'node:fs';
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, act } from '@testing-library/react';
import { FastTooltip, FAST_TOOLTIP_DEFAULT_DELAY_MS } from './FastTooltip';

const hostStyles = readFileSync('src/styles/main.css', 'utf8').replace(
  '@import "./tokens.css";',
  readFileSync('src/styles/tokens.css', 'utf8')
);
const apiTokenStyles = readFileSync('src/workspaces/api/styles/tokens.css', 'utf8');
const apiWorkspaceStyles = readFileSync('src/workspaces/api/styles/api-workspace.css', 'utf8');

describe('FastTooltip', () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
  });
  afterEach(() => {
    vi.useRealTimers();
    document.documentElement.removeAttribute('data-theme');
  });

  it('悬停后按延迟显示文案，并移除原生 title', async () => {
    render(
      <FastTooltip label="快速提示">
        <button type="button" title="慢速原生">
          操作
        </button>
      </FastTooltip>
    );
    const btn = screen.getByRole('button', { name: '操作' });
    expect(btn).not.toHaveAttribute('title');

    fireEvent.mouseEnter(btn);
    await act(async () => {
      vi.advanceTimersByTime(FAST_TOOLTIP_DEFAULT_DELAY_MS - 1);
    });
    expect(document.querySelector('.fast-tooltip')).toBeNull();

    await act(async () => {
      vi.advanceTimersByTime(1);
    });
    await waitFor(() => {
      expect(document.querySelector('.fast-tooltip')).toHaveTextContent('快速提示');
    });

    fireEvent.mouseLeave(btn);
    await act(async () => {
      await waitFor(() => {
        expect(document.querySelector('.fast-tooltip')).toBeNull();
      });
    });
  });

  it('在延迟结束前移出指针则不显示', async () => {
    render(
      <FastTooltip label="不应出现">
        <button type="button">x</button>
      </FastTooltip>
    );
    const btn = screen.getByRole('button', { name: 'x' });
    fireEvent.mouseEnter(btn);
    await act(async () => {
      vi.advanceTimersByTime(FAST_TOOLTIP_DEFAULT_DELAY_MS - 1);
    });
    fireEvent.mouseLeave(btn);
    await act(async () => {
      vi.advanceTimersByTime(5);
    });
    expect(document.querySelector('.fast-tooltip')).toBeNull();
  });

  it('空白文案时不渲染悬浮提示框', async () => {
    render(
      <FastTooltip label="   ">
        <button type="button">空提示</button>
      </FastTooltip>
    );
    const btn = screen.getByRole('button', { name: '空提示' });
    fireEvent.mouseEnter(btn);
    await act(async () => {
      vi.advanceTimersByTime(FAST_TOOLTIP_DEFAULT_DELAY_MS + 10);
    });
    expect(document.querySelector('.fast-tooltip')).toBeNull();
  });

  it.each([
    ['light', '#FFFFFF', '#10141C', '#D5DAE2'],
    ['dark', '#141821', '#ECEFF5', '#333A4A'],
  ] as const)(
    '挂载在 document.body 的悬浮提示在 %s 主题下保留卡片样式',
    async (mode, expectedBg, expectedColor, expectedBorderColor) => {
      const style = document.createElement('style');
      style.textContent = hostStyles + apiTokenStyles + apiWorkspaceStyles;
      document.head.append(style);
      document.documentElement.dataset.theme = mode;

      try {
        render(
          <div className="api-workspace-root">
            <FastTooltip label="https://api.example.com/v1/users/profile">
              <span className="favorite-item-url">https://api.example.com/v1/users/profile</span>
            </FastTooltip>
          </div>
        );

        const urlEl = screen.getByText('https://api.example.com/v1/users/profile');
        fireEvent.mouseEnter(urlEl);
        await act(async () => {
          vi.advanceTimersByTime(FAST_TOOLTIP_DEFAULT_DELAY_MS);
        });

        const tooltip = document.querySelector<HTMLElement>('.fast-tooltip');
        expect(tooltip).not.toBeNull();
        expect(tooltip?.parentElement).toBe(document.body);

        const computed = getComputedStyle(tooltip!);
        expect(computed.paddingTop).toBe('6px');
        expect(computed.paddingLeft).toBe('10px');
        expect(computed.fontSize).toBe('12px');
        expect(computed.borderTopWidth).toBe('1px');
        expect(computed.borderTopStyle).toBe('solid');
        expect(computed.borderRadius).toBe('8px');
        expect(computed.backgroundColor.toLowerCase()).toBe(expectedBg.toLowerCase());
        expect(computed.color.toLowerCase()).toBe(expectedColor.toLowerCase());
        expect(computed.borderTopColor.toLowerCase()).toBe(expectedBorderColor.toLowerCase());
        expect(computed.boxShadow).not.toBe('none');
        expect(computed.overflowWrap).toBe('anywhere');
      } finally {
        style.remove();
      }
    }
  );

  it('锚点贴近视口左边界时将悬浮提示钳制在视口内', async () => {
    const origInnerWidth = window.innerWidth;
    Object.defineProperty(window, 'innerWidth', { configurable: true, value: 800 });
    const origRect = HTMLElement.prototype.getBoundingClientRect;
    const rectSpy = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (
      this: HTMLElement
    ) {
      if (this.classList.contains('fast-tooltip')) {
        return new DOMRect(0, 0, 260, 32);
      }
      if (this.dataset.anchor === 'left-edge') {
        return new DOMRect(12, 120, 40, 20);
      }
      return origRect.call(this);
    });

    try {
      render(
        <FastTooltip label="展开或收起接口列表；+ 新建将默认在此模块下创建接口">
          <button type="button" data-anchor="left-edge">
            模块
          </button>
        </FastTooltip>
      );

      fireEvent.mouseEnter(screen.getByRole('button', { name: '模块' }));
      await act(async () => {
        vi.advanceTimersByTime(FAST_TOOLTIP_DEFAULT_DELAY_MS);
      });

      const tooltip = document.querySelector<HTMLElement>('.fast-tooltip');
      expect(tooltip).not.toBeNull();
      // 8px viewport padding + 260 / 2 = 138px
      expect(tooltip?.style.left).toBe('138px');
    } finally {
      rectSpy.mockRestore();
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: origInnerWidth });
    }
  });
});
