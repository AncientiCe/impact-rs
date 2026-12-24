func findRow(store: Store, row: Row) { store.find(row) }

func findName(store: Store) { store.find("name") }

func findNumber(store: Store) {
    let id = 3
    store.find(id)
}

func findUnknown(store: Store) { store.find(outside()) }

func seekKind(store: Store) { store.seek(.sized(2)) }

func seekMark(store: Store) { store.seek(.start) }

func routeOne(store: Store) { store.route("a", "b") }

func routeAll(store: Store) { store.route(["a", "b"]) }

func payFruit(store: Store, fruit: Fruit) { store.pay(fruit) }

func payRow(store: Store) { store.pay(Row()) }

func feedAnimal(store: Store, animal: Animal) { store.feed(animal) }

func feedCat(store: Store, cat: Cat) { store.feed(cat) }

func mixedRow(store: Store, row: Row) { store.mixed(row) }

func mixedName(store: Store) { store.mixed("name") }

func runOne(store: Store) { store.run { print($0) } }

func runThree(store: Store) { store.run { a, b, c in print(a) } }

func runHandler(store: Store) {
    store.run { (id: Int, name: String) in
        print(name)
    }
}

func fillRows(store: Store, row: Row) { store.fill([row]) }

func fillNames(store: Store) { store.fill(["a"]) }

func labelRow(row: Row) { _ = Label(row) }

func labelText() { _ = Label("text") }

func sortNumber(store: Store) { store.sort(by: \.tag.id) }

func sortName(store: Store) { store.sort(by: \Item.name) }

func makeCat(store: Store) { store.make(Cat.self) }

func cutHalfOpen(store: Store, end: Int) { store.cut(0 ..< end) }

func cutClosed(store: Store, end: Int) { store.cut(0 ... end) }

func putRows(store: Store, row: Row) { store.put([row]) }

func serveOne(store: Store) { store.serve { kind in store.seek(kind) } }

func serveTwo(store: Store) { store.serve { row, _ in store.find(row) } }

func readOpen(store: Store) -> Bool { store.isOpen }

func askOpen(store: Store) -> Bool { store.isOpen(3) }

func readDecoded(store: Store) { store.decode(Item.self).tag.show() }
