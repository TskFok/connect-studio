import { matchesTagFilter, type RequestTagFilter } from "./request-tags";
import type { SavedRequest } from "../types/requests";
import { asString } from "./utils";

export const REQUEST_SORT_ORDER_STEP = 1000;

const zhNameSorter = new Intl.Collator("zh-CN");

function sortOrder(request: SavedRequest) {
  return Number.isFinite(request.sortOrder) ? request.sortOrder : Number.POSITIVE_INFINITY;
}

export function compareSavedRequests(left: SavedRequest, right: SavedRequest) {
  const leftOrder = sortOrder(left);
  const rightOrder = sortOrder(right);
  if (leftOrder !== rightOrder) return leftOrder - rightOrder;

  return asString(right.updatedAt).localeCompare(asString(left.updatedAt)) ||
    zhNameSorter.compare(asString(left.name), asString(right.name));
}

export function sortSavedRequests(requests: SavedRequest[]) {
  return [...requests].sort(compareSavedRequests);
}

export function getConnectionRequests(connectionId: string, savedRequests: SavedRequest[]) {
  return sortSavedRequests(savedRequests.filter((request) => request.connectionId === connectionId));
}

export function filterConnectionRequests(
  requests: SavedRequest[],
  params: {
    searchQuery?: string;
    tagFilter?: RequestTagFilter;
  },
) {
  const query = params.searchQuery?.trim().toLowerCase() ?? "";

  return requests.filter((request) => {
    if (!matchesTagFilter(request, params.tagFilter ?? "all")) {
      return false;
    }

    if (!query) {
      return true;
    }

    const haystack = [request.name, request.method, request.path, ...request.tags].join(" ").toLowerCase();
    return haystack.includes(query);
  });
}

export function computeNextSortOrder(requests: SavedRequest[]) {
  if (requests.length === 0) {
    return 0;
  }

  return Math.max(...requests.map((request) => request.sortOrder)) + REQUEST_SORT_ORDER_STEP;
}

export function buildSortOrdersFromIds(orderedIds: string[]) {
  return new Map(orderedIds.map((id, index) => [id, index * REQUEST_SORT_ORDER_STEP]));
}

export function reorderRequestIds(sourceIds: string[], draggedId: string, targetId: string) {
  if (draggedId === targetId) {
    return sourceIds;
  }

  const next = sourceIds.filter((id) => id !== draggedId);
  const targetIndex = next.indexOf(targetId);
  if (targetIndex < 0) {
    return sourceIds;
  }

  next.splice(targetIndex, 0, draggedId);
  return next;
}

export function assignMissingSortOrders(requests: SavedRequest[]) {
  const grouped = new Map<string, SavedRequest[]>();

  requests.forEach((request) => {
    const bucket = grouped.get(request.connectionId) ?? [];
    bucket.push(request);
    grouped.set(request.connectionId, bucket);
  });

  const normalized: SavedRequest[] = [];

  grouped.forEach((group) => {
    const sorted = sortSavedRequests(group);

    sorted.forEach((request, index) => {
      normalized.push({
        ...request,
        sortOrder: Number.isFinite(request.sortOrder) ? request.sortOrder : index * REQUEST_SORT_ORDER_STEP,
      });
    });
  });

  return normalized;
}
