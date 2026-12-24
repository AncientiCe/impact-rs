struct Row {
    func scan() {}
}

class Cart {
    let rows: [Row]
    var byName: [String: Row] = [:]
    var next: Cart?
    let shelf = Shelf()
    let pair: (Cart, Shelf)

    struct Options {
        func apply() {}
    }

    init(rows: [Row]) {
        self.rows = rows
    }

    func scan() {}

    func copy() -> Self { self }

    func options() -> Options { Options() }

    func each(_ body: (Row, Shelf) -> Void) {}

    subscript(name: String) -> Row { rows[0] }

    static let shared: Cart = make()

    static func make() -> Cart { Cart(rows: []) }
}

class Shelf {
    struct Options {
        func apply() {}
    }

    func scan() {}

    func count(of row: Row) -> Int { 0 }
}

class DeepShelf: Shelf {
    override func scan() {}
}

struct Box<Content> {
    let content: Content

    func open() -> Content { content }
}

protocol Scanner {
    var target: Cart { get }
    func current() -> Shelf
}

struct Pistol: Scanner {
    var target: Cart { Cart.make() }
    func current() -> Shelf { Shelf() }
    func scan() {}
}

extension String {
    func scan() {}
}

typealias Basket = Cart

extension Cart {
    func load(id: Int, then: (Row) -> Void) async throws -> Row { rows[0] }
}

extension String {
    var each: [Cart] { [Cart.make()] }
}

extension Array {
    func none() -> Bool { true }

    subscript(at index: Shelf) -> Element { self[0] }
}

enum State {
    case sold(Cart)
    case kept(shelf: Shelf, row: Row)
    case scan
}

struct Mark {
    static var plain: Mark { Mark.make() }
    static func make() -> Mark { Mark() }
}

struct Tint {
    static var plain: Tint { Tint.make() }
    static func make() -> Tint { Tint() }
}

@propertyWrapper
struct Labeled {
    var wrappedValue: String
    init(wrappedValue: String, mark: Mark) { self.wrappedValue = wrappedValue }
}

struct Tag {
    var raw: String
    var label: String { raw }
}

enum Ticket {
    case code(String)
    case none

    var code: String { "none" }
}

protocol Bounded {
    var span: ClosedRange<Int> { get }
}

extension Bounded {
    var upperBound: Int { span.upperBound }
}

extension ClosedRange: Bounded where Bound == Int {
    var span: ClosedRange<Int> { self }
}

struct Window: Bounded {
    var span: ClosedRange<Int>
}

class Titled {
    var title: String { "none" }
}

class Poster: Titled {
    var title = "poster"
}

extension Cart {
    var size: String { "\(rows.count)" }
}

struct CartList: Sequence {
    func makeIterator() -> IndexingIterator<[Cart]> { [Cart.make()].makeIterator() }
}

let counter = 3

struct Runner {
    init(title: String, run: (Cart) -> Void) {}
}

struct Lamp {
    init() {}
}

protocol Named {}

extension Named {
    static var kind: String { "named" }
}

extension Desk {
    func latest() -> Cart? { nil }
}

extension Cart {
    func copy() -> Cart? { self }
}

extension Shelf {
    func copy() -> Shelf? { self }
}

extension Tag {
    func raw(upTo end: Int) -> String { "" }
}
