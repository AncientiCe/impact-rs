import { Context } from './index'
import type { Options } from './context'

export function create(options: Options) {
  return new Context(options)
}

export function handle(c: Context) {
  return c.json(c.url)
}

export function finish(options: Options) {
  const context = new Context(options)
  context.close()
}

export function lookup(cache: Map<string, string>) {
  return cache.get('a')
}

export function untyped(c) {
  return c.url
}
