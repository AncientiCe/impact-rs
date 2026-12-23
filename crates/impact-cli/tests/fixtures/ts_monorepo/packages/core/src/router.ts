export interface Router {
  dispatch(path: string): string
}

export class TrieRouter implements Router {
  dispatch(path: string) {
    return path
  }
}

export class Unrelated {
  dispatch(path: string) {
    return path
  }
}
