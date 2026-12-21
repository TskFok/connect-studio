import { createDefaultDraft } from "../../lib/storage";
import {
  buildSshTunnelConfig,
  getSshSecretFromForm,
} from "../../lib/connections";
import {
  getAuthSecretFromForm,
  getAuthSecretKey,
  normalizeConnectionProfileSecurity,
  normalizeSshProfileSecurity,
} from "../../lib/connection-security";
import {
  deleteConnectionSecret,
  deleteConnectionSshSecret,
  deleteConnectionPassword,
  getConnectionSecret,
  getConnectionSshSecret,
  getConnectionPassword,
  saveConnectionSecret,
  saveConnectionSshSecret,
  saveConnectionPassword,
} from "../../lib/tauri";
import { normalizeBaseUrl } from "../../lib/http-client";
import type { ConnectionProfile, SshProfile } from "../../types/connections";
import { AppStateContextValue } from "./types";
import { now, removeConnectionsFromState, normalizeState } from "./normalize";
import type { AppStateActionContext } from "./action-context";

type ConnectionActionsKeys =
  | "upsertSshProfile"
  | "upsertConnection"
  | "deleteSshProfile"
  | "deleteConnection"
  | "getPassword"
  | "getSshSecret";

/** 连接与 SSH 配置的保存、删除以及凭据读取。 */
export function createConnectionActions({
  state,
  setState,
}: AppStateActionContext): Pick<AppStateContextValue, ConnectionActionsKeys> {
  return {
  async upsertSshProfile(formValues, existingProfileId, trustedHostKeySha256) {
    const timestamp = now();
    const tunnel = buildSshTunnelConfig(formValues);
    const previous = existingProfileId ? state.sshProfiles.find((item) => item.id === existingProfileId) ?? null : null;
    const normalizedPrevious = previous ? normalizeSshProfileSecurity(previous) : null;
    const profileId = previous?.id ?? crypto.randomUUID();
    const sshSecret = getSshSecretFromForm(formValues);

    if (sshSecret) {
      await saveConnectionSshSecret(profileId, sshSecret);
    } else {
      await deleteConnectionSshSecret(profileId);
    }

    const profile = {
      id: profileId,
      name: formValues.name.trim() || `${tunnel.username}@${tunnel.host}`,
      tunnel,
      createdAt: previous?.createdAt ?? timestamp,
      updatedAt: timestamp,
      lastVerifiedAt: timestamp,
      hostKeyPolicy: normalizedPrevious?.hostKeyPolicy ?? "trustOnFirstUse",
      trustedHostKeySha256: trustedHostKeySha256 ?? normalizedPrevious?.trustedHostKeySha256 ?? null,
    } satisfies SshProfile;

    setState((current) => {
      const nextProfiles = current.sshProfiles.filter((item) => item.id !== profileId);
      nextProfiles.unshift(profile);
      const affectedConnectionIds = new Set(
        current.connections.filter((connection) => connection.sshProfileId === profileId).map((connection) => connection.id),
      );

      return {
        ...current,
        sshProfiles: nextProfiles,
        searchMetadata: Object.fromEntries(
          Object.entries(current.searchMetadata).filter(([connectionId]) => !affectedConnectionIds.has(connectionId)),
        ),
      };
    });

    return profile;
  },
  async upsertConnection(formValues, existingConnectionId) {
    const timestamp = now();
    const normalizedBaseUrl = normalizeBaseUrl(formValues.baseUrl);
    const auth = { type: formValues.authType };
    const previous = existingConnectionId
      ? state.connections.find((item) => item.id === existingConnectionId) ?? null
      : null;
    const connectionId = previous?.id ?? crypto.randomUUID();

    if (previous) {
      await deleteConnectionSecret(previous.id, getAuthSecretKey(previous.auth, previous.username));
      if (previous.username !== formValues.username) {
        await deleteConnectionPassword(previous.id, previous.username);
      }
    }

    const authSecret = getAuthSecretFromForm(formValues);
    await saveConnectionSecret(connectionId, getAuthSecretKey(auth, formValues.username), authSecret);
    if (auth.type === "basic") {
      await saveConnectionPassword(connectionId, formValues.username, formValues.password);
    }

    const profile = {
      id: connectionId,
      name: formValues.name.trim() || normalizedBaseUrl,
      baseUrl: normalizedBaseUrl,
      username: formValues.username.trim(),
      auth,
      tls: {
        mode: formValues.tlsMode,
        caPath: formValues.tlsCaPath.trim() || undefined,
        fingerprint: formValues.tlsFingerprint.trim() || undefined,
      },
      environment: formValues.environment,
      readonly: formValues.readonly,
      insecureTls: formValues.tlsMode === "insecure" || formValues.insecureTls,
      sshProfileId: formValues.sshProfileId.trim() || null,
      sshTunnel: null,
      createdAt: previous?.createdAt ?? timestamp,
      updatedAt: timestamp,
      lastUsedAt: timestamp,
    } satisfies ConnectionProfile;

    setState((current) => {
      const nextConnections = current.connections.filter((item) => item.id !== connectionId);
      nextConnections.unshift(profile);
      const nextDrafts = {
        ...current.drafts,
        [connectionId]: current.drafts[connectionId] ?? createDefaultDraft(connectionId),
      };
      const nextSearchMetadata = { ...current.searchMetadata };
      delete nextSearchMetadata[connectionId];

      return normalizeState({
        ...current,
        connections: nextConnections,
        searchMetadata: nextSearchMetadata,
        drafts: nextDrafts,
        currentConnectionId: connectionId,
      });
    });

    return profile;
  },
  async deleteSshProfile(profileId) {
    const target = state.sshProfiles.find((item) => item.id === profileId);
    if (!target) {
      return;
    }

    await deleteConnectionSshSecret(profileId);

    setState((current) =>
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
          connection.sshProfileId === profileId
            ? {
                ...connection,
                sshProfileId: null,
              }
            : connection,
        ),
      }),
    );
  },
  async deleteConnection(connectionId) {
    const target = state.connections.find((item) => item.id === connectionId);
    if (!target) {
      return;
    }

    await deleteConnectionPassword(target.id, target.username);
    await deleteConnectionSecret(target.id, getAuthSecretKey(target.auth, target.username));

    setState((current) => removeConnectionsFromState(current, new Set([connectionId])));
  },
  async getPassword(connection) {
    const normalized = normalizeConnectionProfileSecurity(connection);
    const authSecret = await getConnectionSecret(connection.id, getAuthSecretKey(normalized.auth, normalized.username));
    if (authSecret) {
      return normalized.auth.type === "basic" ? authSecret.split(":", 2)[1] ?? authSecret : authSecret;
    }
    return getConnectionPassword(connection.id, connection.username);
  },
  async getSshSecret(sshProfile) {
    if (!sshProfile || sshProfile.source === "terminal") {
      return null;
    }
    return getConnectionSshSecret(sshProfile.id);
  },
  };
}
