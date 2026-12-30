import {
  buildConsoleContent,
  parseConsoleRequest,
} from "../../lib/console-parser";
import { createDefaultDraft } from "../../lib/storage";
import { buildSortOrdersFromIds } from "../../lib/request-list";
import {
  applyDuplicateRequest,
  applyImportConnectionRequests,
  applySaveRequestFromDraft,
} from "../../lib/request-state-mutations";
import { mergeTagChanges, normalizeRequestTags } from "../../lib/request-tags";
import type { AppStateActions } from "./types";
import { now, normalizeState } from "./normalize";
import type { AppStateActionContext } from "./action-context";

type RequestActionsKeys =
  | "updateDraft"
  | "createBlankDraft"
  | "selectSavedRequest"
  | "saveRequestFromDraft"
  | "updateRequest"
  | "bulkUpdateRequestTags"
  | "deleteRequest"
  | "duplicateRequest"
  | "reorderConnectionRequests"
  | "importConnectionRequests"
  | "recordExecution";

/** 草稿与已保存请求的增删改、排序、导入，以及执行记录。 */
export function createRequestActions({
  getData,
  updateData,
}: AppStateActionContext): Pick<AppStateActions, RequestActionsKeys> {
  return {
  updateDraft(connectionId, updater) {
    updateData((current) => {
      const currentDraftState = current.drafts[connectionId] ?? createDefaultDraft(connectionId);
      return {
        ...current,
        drafts: {
          ...current.drafts,
          [connectionId]: updater(currentDraftState),
        },
      };
    });
  },
  createBlankDraft(connectionId) {
    updateData((current) => ({
      ...current,
      drafts: {
        ...current.drafts,
        [connectionId]: createDefaultDraft(connectionId),
      },
    }));
  },
  selectSavedRequest(requestId) {
    updateData((current) => {
      const request = current.requests.find((item) => item.id === requestId);
      if (!request) {
        return current;
      }

      return normalizeState({
        ...current,
        currentConnectionId: request.connectionId,
        drafts: {
          ...current.drafts,
          [request.connectionId]: {
            connectionId: request.connectionId,
            name: request.name,
            content: buildConsoleContent(request.method, request.path, request.body),
            activeSavedRequestId: request.id,
            response: request.lastResponse,
          },
        },
      });
    });
  },
  saveRequestFromDraft(payload) {
    const { request, next } = applySaveRequestFromDraft(getData(), payload);
    updateData((current) => ({ ...current, ...next }));

    return request;
  },
  updateRequest(requestId, payload) {
    updateData((current) => {
      const target = current.requests.find((item) => item.id === requestId);
      if (!target) {
        return current;
      }

      const nextName = payload.name !== undefined ? payload.name.trim() || "未命名请求" : target.name;
      const nextTags = payload.tags !== undefined ? normalizeRequestTags(payload.tags) : target.tags;

      return {
        ...current,
        requests: current.requests.map((request) =>
          request.id === requestId
            ? {
                ...request,
                name: nextName,
                tags: nextTags,
                updatedAt: now(),
              }
            : request,
        ),
        drafts: Object.fromEntries(
          Object.entries(current.drafts).map(([connectionId, draft]) => [
            connectionId,
            draft.activeSavedRequestId === requestId
              ? {
                  ...draft,
                  name: nextName,
                }
              : draft,
          ]),
        ),
      };
    });
  },
  bulkUpdateRequestTags(requestIds, payload) {
    const ids = new Set(requestIds);
    if (ids.size === 0) {
      return;
    }

    updateData((current) => ({
      ...current,
      requests: current.requests.map((request) =>
        ids.has(request.id)
          ? {
              ...request,
              tags: mergeTagChanges(request.tags, payload.add ?? [], payload.remove ?? []),
              updatedAt: now(),
            }
          : request,
      ),
    }));
  },
  deleteRequest(requestId) {
    updateData((current) => {
      const request = current.requests.find((item) => item.id === requestId);
      if (!request) {
        return current;
      }

      const currentDraftState = current.drafts[request.connectionId] ?? createDefaultDraft(request.connectionId);
      const nextDraft =
        currentDraftState.activeSavedRequestId === requestId
          ? { ...currentDraftState, activeSavedRequestId: null }
          : currentDraftState;

      return {
        ...current,
        requests: current.requests.filter((item) => item.id !== requestId),
        drafts: {
          ...current.drafts,
          [request.connectionId]: nextDraft,
        },
      };
    });
  },
  duplicateRequest(requestId, name) {
    const source = getData().requests.find((item) => item.id === requestId);
    if (!source) {
      throw new Error("请求不存在。");
    }

    const { duplicate, next } = applyDuplicateRequest(getData(), source, name);

    updateData((current) => ({
      ...current,
      ...next,
    }));

    return duplicate;
  },
  reorderConnectionRequests(connectionId, orderedRequestIds) {
    const sortOrders = buildSortOrdersFromIds(orderedRequestIds);

    updateData((current) => ({
      ...current,
      requests: current.requests.map((request) => {
        if (request.connectionId !== connectionId) {
          return request;
        }

        const nextSortOrder = sortOrders.get(request.id);
        if (nextSortOrder === undefined) {
          return request;
        }

        return {
          ...request,
          sortOrder: nextSortOrder,
        };
      }),
    }));
  },
  importConnectionRequests(connectionId, entries, mode) {
    const { importedRequests, next } = applyImportConnectionRequests(getData(), connectionId, entries, mode);

    updateData((current) =>
      normalizeState({
        ...current,
        ...next,
      }),
    );

    return importedRequests;
  },
  recordExecution(connectionId, content, response) {
    const parsed = parseConsoleRequest(content);
    updateData((current) => {
      const draft = current.drafts[connectionId] ?? createDefaultDraft(connectionId);
      const nextRequests = current.requests.map((request) =>
        request.id === draft.activeSavedRequestId
          ? {
              ...request,
              method: parsed.method,
              path: parsed.path,
              body: parsed.bodyText,
              lastResponse: response,
              lastStatus: response.status,
              lastDurationMs: response.durationMs,
              updatedAt: now(),
            }
          : request,
      );

      return {
        ...current,
        requests: nextRequests,
        drafts: {
          ...current.drafts,
          [connectionId]: {
            ...draft,
            content,
            response,
          },
        },
      };
    });
  },
  };
}
