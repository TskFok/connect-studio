declare module 'json-bigint' {
  export default function JSONBigInt(options?: {
    useNativeBigInt?: boolean;
    protoAction?: 'error' | 'ignore' | 'preserve';
    constructorAction?: 'error' | 'ignore' | 'preserve';
  }): {
    parse(text: string, reviver?: (key: string, value: unknown) => unknown): unknown;
    stringify(value: unknown, replacer?: unknown, space?: number): string;
  };
}
