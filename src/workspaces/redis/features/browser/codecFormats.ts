import type { ValueFormat } from "../../../../ipc/bindings";

/** 可选的显示格式：绑定中的格式由后端编解码，其余在前端 worker 中解码。 */
export type DisplayFormat = ValueFormat | "msgpack" | "protobuf" | "php";
export const isStructuredFormat = (format: DisplayFormat): format is Exclude<DisplayFormat, ValueFormat> =>
  ["msgpack", "protobuf", "php"].includes(format);
