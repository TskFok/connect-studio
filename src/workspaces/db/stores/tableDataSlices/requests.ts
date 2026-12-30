// 表数据在途请求的登记、取消与过期判断。只记录请求身份，不读写 store。

export interface TableRequest {
  connId: string;
  key: string;
  executionId: string;
  /** 发起时的加载代次，用于判断数据请求是否已被更新的操作取代。 */
  loadId: number;
  kind: "data" | "count";
  whereClause: string;
  cancelled: boolean;
}

const requests = new Set<TableRequest>();
const writes = new Set<{ key: string }>();
let loadId = 0;
let requestCounter = 0;

export const currentLoadId = () => loadId;

/** 查询条件、当前表或数据已变：此前发出的数据请求全部过期。返回新的代次。 */
export const supersedeLoads = () => ++loadId;

export function beginTableRequest(
  connId: string,
  key: string,
  kind: TableRequest["kind"],
  whereClause: string
): TableRequest {
  const request = {
    connId,
    key,
    kind,
    whereClause,
    executionId:
      globalThis.crypto?.randomUUID?.() ??
      `table-${Date.now()}-${++requestCounter}`,
    loadId,
    cancelled: false,
  };
  requests.add(request);
  return request;
}

export function finishTableRequest(request: TableRequest) {
  requests.delete(request);
}

export function activeTableRequests(key: string | null) {
  return [...requests].filter(
    (request) => request.key === key && !request.cancelled
  );
}

/** 使匹配的请求结果作废；请求仍会执行完，只是不再写回。 */
export function discardTableRequests(
  matches: (request: TableRequest) => boolean
) {
  for (const request of requests)
    if (matches(request)) request.cancelled = true;
}

/** 更早发起的同条件统计已过时，迟到时不得覆盖本次结果。 */
export function discardEarlierCounts(request: TableRequest) {
  for (const other of requests) {
    if (other === request) break;
    if (
      other.kind === "count" &&
      other.key === request.key &&
      other.whereClause === request.whereClause
    )
      other.cancelled = true;
  }
}

/** 除 except 外，是否仍有对同一张表、同一筛选条件且结果有效的统计。 */
export function isCounting(
  key: string,
  whereClause: string,
  except?: TableRequest
) {
  return activeTableRequests(key).some(
    (request) =>
      request !== except &&
      request.kind === "count" &&
      request.whereClause === whereClause
  );
}

/** 登记一次写入。写入无法撤回；表关闭后 isCurrent 为 false，结果不再刷新该表。 */
export function beginTableWrite(key: string) {
  const write = { key };
  writes.add(write);
  return {
    isCurrent: () => writes.has(write),
    finish: () => void writes.delete(write),
  };
}

export function hasTableWrite(key: string | null) {
  return [...writes].some((write) => write.key === key);
}

export function discardTableWrites(matches: (key: string) => boolean) {
  for (const write of writes) if (matches(write.key)) writes.delete(write);
}

/** 当前表存在可中断的只读请求；写入期间不允许中断。 */
export function canCancelTableLoad(key: string | null) {
  return !hasTableWrite(key) && activeTableRequests(key).length > 0;
}

export function forgetAllTableRequests() {
  supersedeLoads();
  discardTableRequests(() => true);
  requests.clear();
  writes.clear();
}
