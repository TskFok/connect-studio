// 按字段订阅的 AppState 外部 store：视图字段变化才通知对应订阅者，动作保持稳定引用。
import { getAiCredentialScope } from "../../types/ai-settings";
import {
  AppStateContextValue,
  AppStateView,
  AppStateActions,
  viewKeys,
  actionKeys,
} from "./types";

export type AppStateStore = ReturnType<typeof createAppStateStore>;

export function createAppStateStore(initialValue: AppStateContextValue) {
  let currentValue = initialValue;
  const listeners = new Set<() => void>();
  const fieldListeners = new Map<keyof AppStateView, Set<() => void>>();
  const actions = Object.fromEntries(actionKeys.map((key) => [key, (...args: unknown[]) => {
    if (key === "getAiApiKey") {
      const expectedScope = args[0] as string | null | undefined;
      if (!expectedScope || expectedScope !== getAiCredentialScope(currentValue.aiSettings)) return Promise.resolve(null);
    }
    return (currentValue[key] as (...parameters: unknown[]) => unknown)(...args);
  }])) as AppStateActions;

  return {
    getSnapshot: () => currentValue,
    getFieldSnapshot: <K extends keyof AppStateView>(key: K): AppStateView[K] => currentValue[key],
    getActions: () => actions,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    subscribeField: (key: keyof AppStateView, listener: () => void) => {
      let group = fieldListeners.get(key);
      if (!group) {
        group = new Set();
        fieldListeners.set(key, group);
      }
      group.add(listener);
      return () => { group.delete(listener); };
    },
    publish(nextValue: AppStateContextValue) {
      if (currentValue === nextValue) return;
      const previousValue = currentValue;
      currentValue = nextValue;
      for (const key of viewKeys) {
        if (!Object.is(previousValue[key], nextValue[key])) {
          fieldListeners.get(key)?.forEach((listener) => listener());
        }
      }
      listeners.forEach((listener) => listener());
    },
  };
}

