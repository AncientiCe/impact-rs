import { build } from '@shop/core'

describe('schemas', () => {
  const make = () => {
    return build((kind) => ({ kind }))
  }

  it('works', () => {
    expect(make()).toBeDefined()
  })
})
