import { redisCommands } from "../../lib/binaryIpc";
import type { SearchVectorQueryInput, SearchVectorQueryResult } from "../../lib/types";
// 距离是有限浮点数，不会出现 NaN/Infinity 序列化成的 null。
export const searchVectorIndex = (input: SearchVectorQueryInput): Promise<SearchVectorQueryResult> =>
  redisCommands.searchVectorIndex(input) as Promise<SearchVectorQueryResult>;
