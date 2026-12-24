export class User {
  email = ''
  constructor(readonly name: string) {}
  greet(): string {
    return `Hi ${this.name}`
  }
}

export class Firm {
  email = ''
  greet(): string {
    return this.email
  }
}

export interface Shop {
  owner: User
  staff: User[]
  byName: Map<string, User>
  open(): Promise<User>
  each(run: (user: User, at: number) => void): void
  onSale?: (user: User) => void
}

export type Order = {
  buyer: User
  total: number
}

export type Either = User | Firm | undefined

export enum Color {
  Red,
  Green,
}

/** Made without saying what it gives. */
export function makeUser() {
  const user = new User('Ann')
  return user
}

export class Builder {
  add(): this {
    return this
  }
  build(): User {
    return makeUser()
  }
}

export class LoudBuilder extends Builder {
  shout(): this {
    return this
  }
}

export class Box<T> {
  constructor(private readonly held: T) {}
  open(): T {
    return this.held
  }
}

/** One name for a type and for a value. */
export interface Handle {
  close(): void
}
export const Handle: Factory<Handle> = { make: () => ({ close() {} }) }

export interface Factory<T> {
  make(): T
}

export function create<T>(name: string, setup: (made: T) => void): T {
  throw new Error(name + setup)
}

export type Handler = (user: User) => void
export type Wrapped<T> = Partial<T> | null

/** Signatures below each other without a `;`, and a type parameter with its variance. */
export interface Register<in out T> {
  (run: (one: T) => void): void
  <K extends string>(key: K, run: (one: T) => void): void
}
export type Some<T> = { [K in keyof T]?: T[K] }

export interface Greeter {
  welcome(): void
}
export const greeter: Greeter = {
  welcome() {},
}

export const shop: Shop = createShop()
declare function createShop(): Shop

const main = new Firm()
export default main
