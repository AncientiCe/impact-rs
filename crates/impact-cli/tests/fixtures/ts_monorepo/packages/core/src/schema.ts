export interface Schema {
  kind: string
}

export const Schema = build((kind: string) => {
  return { kind }
})

export function build(init: (kind: string) => Schema) {
  return init
}
