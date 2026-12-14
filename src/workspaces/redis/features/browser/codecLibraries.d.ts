declare module "lz4js" {
  export function decompressBlock(source: Uint8Array, destination: Uint8Array, sourceStart: number, sourceLength: number, destinationStart: number): number;
}
declare module "msgpackr/unpack-no-eval" {
  export { addExtension, C1, Unpackr } from "msgpackr";
}
