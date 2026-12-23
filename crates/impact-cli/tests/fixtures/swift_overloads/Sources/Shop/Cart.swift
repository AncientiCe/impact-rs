struct Row {
    let price: Int
}

class Cart: Basket {
    var rows: [Row] = []
    @Labeled(name: label("open")) var isOpen = true
    lazy var sorted: [Row] = { sortRows() }()

    init(rows: [Row]) {
        self.rows = checked(rows)
    }

    convenience init(id: Int, cached: Bool = false) {
        self.init(rows: load(id))
    }

    deinit {
        close()
    }

    func position(of row: Row) -> Int {
        return 0
    }

    func position(where matches: (Row) -> Bool) -> Int {
        return 1
    }

    func add(_ row: Row, at index: Int = 0) {}

    func add(_ rows: [Row], at index: Int = 0) {}

    func add(_ first: Row, _ others: Row...) {}

    var total: Int {
        sum(rows)
    }

    var note: String {
        get { describe() }
        set { store(newValue) }
    }

    subscript(name: String) -> Row {
        rows[lookUp(name)]
    }

    func tokens() -> [Int] {
        return []
    }

    func compare(_ limit: Int = fallback()) -> Bool {
        return rows.count + count(of: 3) > limit
    }

    func count(of price: Int) -> Int {
        return 0
    }
}
