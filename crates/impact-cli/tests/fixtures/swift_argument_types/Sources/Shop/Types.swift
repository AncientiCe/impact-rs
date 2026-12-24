struct Row {}

struct Tag: ExpressibleByStringLiteral {
    init(stringLiteral value: String) {}
}

struct Item {
    let id: Int
    var row: Row
    var tag: Item { self }
    let name: String
}

enum Kind {
    case plain
    case sized(Int)
}

enum Mark {
    case start
    case text(String)
}

protocol Priced {}

struct Fruit: Priced {}

class Animal {}

class Cat: Animal {}

typealias Handler = (Int, String) -> Void

class Store {
    func find(_ row: Row) {}
    func find(_ name: String) {}
    func find(_ id: Int) {}

    func seek(_ kind: Kind) {}
    func seek(_ mark: Mark) {}

    func route(_ tags: Tag...) {}
    func route(_ tags: [Tag]) {}

    func pay(_ priced: Priced) {}
    func pay(_ row: Row) {}

    func feed(_ animal: Animal) {}
    func feed(_ cat: Cat) {}

    func mixed(_ row: Row) {}
    func mixed<T>(_ other: T) {}

    func run(_ body: (Int) -> Void) {}
    func run(_ body: (Int, Int, Int) -> Void) {}
    func run(_ body: Handler) {}

    func serve(_ body: @Sendable @escaping (Row, [Mark]) async -> Void) {}
    func serve(_ body: @Sendable @escaping (Kind) async throws -> Void) {}

    var isOpen: Bool { true }
    func isOpen(_ hour: Int) -> Bool { true }

    func decode<T: Decodable>(_ type: T.Type) -> T { fatalError() }

    func make(_ type: Animal.Type) {}
    func make(_ names: [String]) {}

    func cut(_ range: Range<Int>) {}
    func cut(_ range: ClosedRange<Int>) {}

    func put(_ rows: ArraySlice<Row>) {}
    func put(_ rows: [Row]) {}

    func sort(by path: KeyPath<Item, Int>) {}
    func sort(by path: KeyPath<Item, String>) {}

    func fill(_ rows: [Row]) {}
    func fill(_ names: [String]) {}
}

struct Label {
    init(_ row: Row) {}
    init(_ text: String) {}
}

extension Item {
    func show() {}
}
