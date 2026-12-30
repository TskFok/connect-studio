import type { ConnectionSearchMetadata } from "../../types/requests";
import { createAppStore, type AppStore } from "./store";
import type { AppStateShape } from "./types";

/** 动作共用的 store 与不参与渲染的运行时数据；每个 Provider 创建一次。 */
export type AppStateActionContext = {
  store: AppStore;
  getData: () => AppStateShape;
  /** updater 返回原对象表示没有变化，不通知订阅者。 */
  updateData: (updater: (current: AppStateShape) => AppStateShape) => void;
  aiKey: {
    /** 钥匙串中的密钥所绑定的服务地址。 */
    scope: string | null;
    /** AI 设置逐个保存，避免密钥与地址错配。 */
    saveQueue: Promise<void>;
  };
  metadataRequests: {
    fields: Map<string, Promise<string[] | null>>;
    names: Map<string, Promise<ConnectionSearchMetadata>>;
    /** 按连接递增；请求返回时代数已变则丢弃结果。 */
    generation: Map<string, number>;
  };
};

export function createActionContext(): AppStateActionContext {
  const store = createAppStore();
  return {
    store,
    getData: () => store.getState().data,
    updateData(updater) {
      const current = store.getState().data;
      const data = updater(current);
      if (data !== current) store.setState({ data });
    },
    aiKey: { scope: null, saveQueue: Promise.resolve() },
    metadataRequests: { fields: new Map(), names: new Map(), generation: new Map() },
  };
}
