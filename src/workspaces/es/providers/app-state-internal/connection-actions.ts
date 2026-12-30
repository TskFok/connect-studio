import { createDefaultDraft } from "../../lib/storage";
import {
  deleteEsConnection,
  deleteEsSshProfile,
  markEsConnectionUsed,
  saveEsConnection,
  saveEsSshProfile,
} from "../../lib/tauri";
import { DetailedError } from "../../lib/errors";
import type { AppStateActions } from "./types";
import { now, removeConnectionsFromState, normalizeState } from "./normalize";
import type { AppStateActionContext } from "./action-context";

type ConnectionActionsKeys =
  | "setCurrentConnection"
  | "upsertSshProfile"
  | "upsertConnection"
  | "deleteSshProfile"
  | "deleteConnection";

/** 连接与 SSH 配置的保存和删除。先由 Rust 保存定义与凭据，成功后才更新界面及关联的请求、草稿。 */
export function createConnectionActions({
  getData,
  updateData,
}: AppStateActionContext): Pick<AppStateActions, ConnectionActionsKeys> {
  return {
  setCurrentConnection(connectionId) {
    updateData((current) =>
      normalizeState({
        ...current,
        currentConnectionId: connectionId,
        connections: current.connections.map((connection) =>
          connection.id === connectionId ? { ...connection, lastUsedAt: now() } : connection,
        ),
      }),
    );
    // 只影响下次启动时的排序，失败时不打断当前操作。
    markEsConnectionUsed(connectionId).catch((error) => console.warn("未能记录连接的使用时间：", error));
  },
  async upsertSshProfile(input) {
    const { profile, errorMessage, diagnostics } = await saveEsSshProfile(input);
    if (!profile) {
      throw new DetailedError(errorMessage?.trim() || "SSH 通道验证失败", diagnostics);
    }

    updateData((current) => {
      const affectedConnectionIds = new Set(
        current.connections.filter((connection) => connection.sshProfileId === profile.id).map((connection) => connection.id),
      );

      return {
        ...current,
        sshProfiles: [profile, ...current.sshProfiles.filter((item) => item.id !== profile.id)],
        searchMetadata: Object.fromEntries(
          Object.entries(current.searchMetadata).filter(([connectionId]) => !affectedConnectionIds.has(connectionId)),
        ),
      };
    });

    return profile;
  },
  async upsertConnection(input) {
    const connection = await saveEsConnection(input);

    updateData((current) => {
      const nextSearchMetadata = { ...current.searchMetadata };
      delete nextSearchMetadata[connection.id];

      return normalizeState({
        ...current,
        connections: [connection, ...current.connections.filter((item) => item.id !== connection.id)],
        searchMetadata: nextSearchMetadata,
        drafts: {
          ...current.drafts,
          [connection.id]: current.drafts[connection.id] ?? createDefaultDraft(connection.id),
        },
        currentConnectionId: connection.id,
      });
    });

    return connection;
  },
  async deleteSshProfile(profileId) {
    if (!getData().sshProfiles.some((item) => item.id === profileId)) {
      return;
    }

    await deleteEsSshProfile(profileId);

    updateData((current) =>
      normalizeState({
        ...current,
        sshProfiles: current.sshProfiles.filter((item) => item.id !== profileId),
        searchMetadata: Object.fromEntries(
          Object.entries(current.searchMetadata).filter(
            ([connectionId]) =>
              current.connections.find((connection) => connection.id === connectionId)?.sshProfileId !== profileId,
          ),
        ),
        connections: current.connections.map((connection) =>
          connection.sshProfileId === profileId ? { ...connection, sshProfileId: null } : connection,
        ),
      }),
    );
  },
  async deleteConnection(connectionId) {
    if (!getData().connections.some((item) => item.id === connectionId)) {
      return;
    }

    await deleteEsConnection(connectionId);

    updateData((current) => removeConnectionsFromState(current, new Set([connectionId])));
  },
  };
}
