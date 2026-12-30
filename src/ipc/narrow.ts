/**
 * 收窄绑定类型中的部分字段：用于 Rust 端取值范围更小，但生成的类型无法表达的情况。
 *
 * 字段必须存在于绑定类型，新类型必须是原类型的子集；Rust 字段改名或改类型后会在使用处报错。
 */
export type Narrow<
  T,
  R extends { [K in keyof R]: K extends keyof T ? T[K] : never },
> = Omit<T, keyof R> & R;
