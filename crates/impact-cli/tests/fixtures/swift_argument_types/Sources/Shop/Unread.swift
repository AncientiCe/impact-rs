class Shelf {
    func seekStart(store: Store, mark: Mark) { store.seek(mark) }

    func seekPlain(store: Store) { store.seek(.plain) }

    // Not Swift, but what the parser can make of code it doesn't know.
    extension Mark {
        func name() {}
    }
}
