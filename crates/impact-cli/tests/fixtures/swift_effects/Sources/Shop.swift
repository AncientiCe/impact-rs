struct Row {
    let total: Int
    func scan() -> Int { total + 0 }
}

struct Other {
    func scan() -> Int { 1 }
}

// The element type an extension is for is what `self` holds.
extension Collection<Row> {
    func scanEach() -> Int {
        for row in self { _ = row.scan() }
        return 0
    }

    func scanOne(at index: Index) -> Int { self[index].scan() }
}

extension Array where Element == Row {
    func scanLast() -> Int { self[0].scan() }
}

struct Store {
    // Overloads that differ only in being asynchronous.
    func load(_ id: Int) -> Row { Row(total: id) }
    func load(_ id: Int) async -> Row { Row(total: id) }

    func work(_ step: @escaping (Row) -> Void) {}
    func work(_ step: @escaping (Row) async -> Void) {}
}

func loadNow(store: Store) -> Row { store.load(1) }

func loadLater(store: Store) async -> Row { await store.load(1) }

func workNow(store: Store) { store.work { row in print(row) } }

func workLater(store: Store) { store.work { row in await send(row) } }

func send(_ row: Row) async {}
