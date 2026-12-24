import { readFile } from 'node:fs'
import firm, { Color, Company, create, goods, greeter, Handle, LoudBuilder, newUser, shop } from './lib'
import type { Either, Handler, Order, Shop, User, Wrapped } from './lib'
import { Box, Firm, type Register, type Some } from './shop'
import * as all from './shop'

export function typed(user: User) {
  return user.greet()
}
export function inferred() {
  return newUser().greet()
}
export function listed(shop: Shop) {
  shop.staff.map((one) => one.greet())
}
export function looped(shop: Shop) {
  for (const one of shop.staff) one.greet()
}
export function mapped(shop: Shop) {
  shop.byName.get('Ann')?.greet()
}
export async function awaited(shop: Shop) {
  const user = await shop.open()
  user.greet()
}
export function promised(shop: Shop) {
  shop.open().then((user) => user.greet())
}
export function handed(shop: Shop) {
  shop.each((user) => user.greet())
}
export function destructured({ buyer }: Order) {
  buyer.greet()
}
export function chained() {
  new LoudBuilder().add().shout().build().greet()
}
export function boxed() {
  new Box<User>(newUser()).open().greet()
}
export const annotated: Handler = (user) => {
  user.greet()
}
export function returned(): Handler {
  return (user) => user.greet()
}
export function stated() {
  create<User>('user', (user) => user.greet())
}
export function viaNamespace() {
  goods.makeUser().greet()
}
export function viaImportedModule() {
  all.makeUser().greet()
}
export function maybe(user: Wrapped<User>) {
  user?.greet?.()
}
export function narrowed(thing: unknown) {
  if (thing instanceof Firm) thing.greet()
}
export function ofDefault() {
  firm.greet()
}
export function either(one: Either) {
  one?.greet()
}
export function closing() {
  Handle.make().close()
}

export function registers(on: Register<User>) {
  on('new', (user) => user.greet())
}
export function some(user: Some<User>) {
  user.greet?.()
}
export function passedOn() {
  new Company().greet()
}
export function welcomes() {
  greeter.welcome()
}

export function library(stream: { greet(): void }, response: Response) {
  stream.greet()
  response.headers.get('x')?.trim()
  readFile('x', () => {})
}
export function unknown(thing: any) {
  thing.greet()
}

export function reads(user: User) {
  return user.email
}
export function readsNested(shop: Shop) {
  return shop.owner.email
}
export function writes(user: User) {
  user.email = 'new'
}
export function takesApart(user: User) {
  const { email } = user
  return email
}
export function makes(): Order {
  return { buyer: newUser(), total: 1 }
}
export function readsFirm(firm: Firm) {
  return firm.email
}
export function red() {
  return Color.Red
}
export function helps() {
  function greet() {}
  greet()
}
export function handsOn(greet: () => void) {
  greet()
}

const loadShop = () => import('./shop')
async function loadLater() {
  const { makeUser } = await loadShop()
  return makeUser().greet()
}
async function loadHere() {
  const { makeUser: make } = await import('./shop')
  return make().greet()
}
async function loadWhole() {
  const shop = await import('./shop')
  return shop.makeUser().greet()
}
