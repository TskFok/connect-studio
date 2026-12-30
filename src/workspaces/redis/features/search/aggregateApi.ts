import { commands } from "../../../../ipc/bindings";
import type {
  AggregateReducer_Serialize,
  SearchAggregateInput_Serialize,
  SearchAggregateResult_Serialize,
} from "../../../../ipc/bindings";

export type {
  AggregateFunction,
  AggregateSort,
} from "../../../../ipc/bindings";

export type AggregateReducer = AggregateReducer_Serialize;
export type SearchAggregateInput = SearchAggregateInput_Serialize;
export type SearchAggregateResult = SearchAggregateResult_Serialize;

export const aggregateSearch = (input: SearchAggregateInput): Promise<SearchAggregateResult> => commands.aggregateSearch(input);
