declare module "node:test" {
  export interface TestContext {
    readonly name: string
  }

  export type TestFn = (t: TestContext) => void | Promise<void>
  export type SuiteFn = () => void | Promise<void>

  export function describe(name: string, fn: SuiteFn): void
  export function it(name: string, fn: TestFn): void
  export function test(name: string, fn: TestFn): void
}

declare module "node:assert/strict" {
  function ok(value: unknown, message?: string | Error): asserts value
  function equal<T>(actual: unknown, expected: T, message?: string | Error): asserts actual is T
  function notEqual(actual: unknown, expected: unknown, message?: string | Error): void
  function deepEqual<T>(actual: unknown, expected: T, message?: string | Error): asserts actual is T
  function notDeepEqual(actual: unknown, expected: unknown, message?: string | Error): void
  function match(value: string, regExp: RegExp, message?: string | Error): void
  function throws(block: () => unknown, error?: RegExp | Error | ((err: unknown) => boolean), message?: string | Error): void

  const assert: {
    (value: unknown, message?: string | Error): asserts value
    readonly ok: typeof ok
    readonly equal: typeof equal
    readonly notEqual: typeof notEqual
    readonly deepEqual: typeof deepEqual
    readonly notDeepEqual: typeof notDeepEqual
    readonly match: typeof match
    readonly throws: typeof throws
  }

  export {
    ok,
    equal,
    notEqual,
    deepEqual,
    notDeepEqual,
    match,
    throws
  }
  export default assert
}
