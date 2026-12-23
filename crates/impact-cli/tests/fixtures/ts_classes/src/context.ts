export interface Options {
  strict: boolean
}

export class Base {
  close(): void {}
}

export class Context extends Base {
  constructor(private readonly options: Options) {
    super()
  }

  get url(): string {
    return ''
  }

  get(key: string): string {
    return key
  }

  json(value: string): string {
    return this.wrap(value)
  }

  wrap(value: string): string {
    return value
  }
}

export class Other {
  wrap(value: string): string {
    return value
  }

  json(value: string): string {
    return value
  }
}
