interface Object {
    toString(): string
    valueOf(): Object
    hasOwnProperty(key: string | number | symbol): boolean
}
interface Function {
    readonly length: number
    readonly name: string
    apply(receiver: any, args?: any): any
    call(receiver: any, ...args: any[]): any
}
interface CallableFunction extends Function {}
interface NewableFunction extends Function {}
interface IArguments {
    readonly length: number
    [index: number]: any
}
interface Boolean {
    valueOf(): boolean
}
interface Number {
    valueOf(): number
    toString(radix?: number): string
    toFixed(digits?: number): string
}
interface RegExp {
    test(input: string): boolean
}
interface String {
    readonly length: number
    readonly [index: number]: string
    toLowerCase(): string
    toUpperCase(): string
    trim(): string
    split(pattern: string | RegExp, limit?: number): string[]
    includes(value: string, index?: number): boolean
    slice(start?: number, end?: number): string
    startsWith(value: string): boolean
    endsWith(value: string): boolean
    indexOf(value: string): number
    replace(pattern: string | RegExp, replacement: string): string
}
interface ReadonlyArray<T> {
    readonly length: number
    readonly [index: number]: T
    map<U>(fn: (value: T, index: number, array: readonly T[]) => U): U[]
    filter(fn: (value: T, index: number, array: readonly T[]) => unknown): T[]
    forEach(fn: (value: T, index: number, array: readonly T[]) => void): void
    includes(value: T): boolean
    join(separator?: string): string
    slice(start?: number, end?: number): T[]
}
interface Array<T> extends ReadonlyArray<T> {
    length: number
    [index: number]: T
    push(...items: T[]): number
    pop(): T | undefined
    sort(fn?: (a: T, b: T) => number): this
}
interface Promise<T> {
    then<U>(fn: (value: T) => U): Promise<U>
}
interface Error {
    name: string
    message: string
    stack?: string
}
declare const Error: { new(message?: string): Error }
declare const console: {
    log(...values: any[]): void
    info(...values: any[]): void
    warn(...values: any[]): void
    error(...values: any[]): void
}
declare const Math: {
    round(x: number): number
    floor(x: number): number
    ceil(x: number): number
    sqrt(x: number): number
    abs(x: number): number
    min(...values: number[]): number
    max(...values: number[]): number
    random(): number
    readonly PI: number
}
declare const JSON: { stringify(value: any): string, parse(text: string): any }
declare const Array: { isArray(value: unknown): value is any[] }
declare const Object: { keys(value: object): string[], values<T>(value: Record<string, T>): T[] }
declare function String(value?: any): string
declare function Number(value?: any): number
declare function Boolean(value?: any): boolean
declare function parseInt(text: string, radix?: number): number
declare function parseFloat(text: string): number
type Partial<T> = { [K in keyof T]?: T[K] }
type Readonly<T> = { readonly [K in keyof T]: T[K] }
type Record<K extends string | number | symbol, V> = { [P in K]: V }
type Pick<T, K extends keyof T> = { [P in K]: T[P] }
type Exclude<T, U> = T extends U ? never : T
type Omit<T, K extends string | number | symbol> = Pick<T, Exclude<keyof T, K>>
