import shop from '@shop/core'
import { build, money, Router, Schema } from '@shop/core'

export function serve(router: Router) {
  return router.dispatch('/')
}

export function price(value: number) {
  return money.round(value)
}

export function define() {
  return Schema('order')
}

export function whole() {
  return shop
}

export const retry = pick(true)

function pick(custom: boolean) {
  return custom ? build : undefined
}
