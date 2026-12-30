// 组装 ES 工作台的 store、选择器与动作。
import { createActionContext } from "./action-context";
import { createConnectionActions } from "./connection-actions";
import { createLifecycleActions } from "./lifecycle-actions";
import { createAppPersistence } from "./persistence";
import { createRequestActions } from "./request-actions";
import { createSearchMetadataActions } from "./search-metadata-actions";
import { createSettingsActions } from "./settings-actions";
import { createViewSelectors } from "./store";
import type { AppStateActions } from "./types";

export type AppState = ReturnType<typeof createAppState>;

export function createAppState() {
  const ctx = createActionContext();
  const { store } = ctx;
  const selectors = createViewSelectors();
  const persistence = createAppPersistence(ctx);
  const { load, ...lifecycle } = createLifecycleActions(ctx, persistence);
  const actions: AppStateActions = {
    registerPendingDraftFlush: persistence.registerPendingDraftFlush,
    flushAppState: persistence.flush,
    getSshProfileForConnection(connection) {
      if (!connection.sshProfileId) return null;
      return selectors.sshProfiles(store.getState()).find((profile) => profile.id === connection.sshProfileId) ?? null;
    },
    ...lifecycle,
    ...createSettingsActions(ctx),
    ...createRequestActions(ctx),
    ...createSearchMetadataActions(ctx),
    ...createConnectionActions(ctx),
  };
  return { store, selectors, actions, load, startPersistence: persistence.start };
}
