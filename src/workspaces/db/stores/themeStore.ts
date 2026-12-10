import { create } from "zustand";
import { persist } from "zustand/middleware";

export type ThemeMode = "dark" | "light";

let hostThemeSyncCallback: ((mode: ThemeMode) => void) | null = null;

/** 注册宿主主题同步回调（由 Connect Studio DbWorkspace 挂载时注入） */
export function registerHostThemeSync(cb: ((mode: ThemeMode) => void) | null) {
  hostThemeSyncCallback = cb;
}

interface ThemeState {
  /** 当前主题模式 */
  mode: ThemeMode;
  /** 切换主题 */
  toggleTheme: () => void;
  /** 设置主题 */
  setTheme: (mode: ThemeMode) => void;
  /** 由宿主同步主题到本 store（不回调宿主、不覆盖宿主 DOM） */
  syncFromHost: (mode: ThemeMode) => void;
}

export const useThemeStore = create<ThemeState>()(
  persist(
    (set, get) => ({
      mode: "dark",

      toggleTheme: () => {
        const next = get().mode === "dark" ? "light" : "dark";
        set({ mode: next });
        if (hostThemeSyncCallback) {
          hostThemeSyncCallback(next);
        } else {
          applyThemeToDOM(next);
        }
      },

      setTheme: (mode: ThemeMode) => {
        set({ mode });
        if (hostThemeSyncCallback) {
          hostThemeSyncCallback(mode);
        } else {
          applyThemeToDOM(mode);
        }
      },

      syncFromHost: (mode: ThemeMode) => {
        if (get().mode !== mode) {
          set({ mode });
        }
      },
    }),
    {
      name: "cs-db-theme",
    }
  )
);

/** 将主题 class 同步到 <html> 元素，用于独立运行/单元测试场景 */
export function applyThemeToDOM(mode: ThemeMode) {
  const root = document.documentElement;
  root.setAttribute("data-theme", mode);
}
