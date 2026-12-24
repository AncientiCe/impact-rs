import Other

func byParameter(cart: Cart) { cart.scan() }

func byVariable() {
    let cart = Cart(rows: [])
    cart.scan()
}

func byAnnotation() {
    let cart: Cart? = nil
    cart?.scan()
    cart!.scan()
}

func byResult() { Cart.make().scan() }

func byChain(cart: Cart) { cart.copy().next?.scan() }

func byStatic() { Cart.shared.scan() }

func byAlias(basket: Basket) { basket.scan() }

func byCast(item: Any) { (item as? Cart)?.scan() }

func byBinding(cart: Cart) {
    if let next = cart.next { next.scan() }
    guard let other = cart.next else { return }
    other.scan()
}

func byGeneric(box: Box<Cart>) {
    box.open().scan()
    box.content.scan()
}

func byBound<Kind: Cart>(kind: Kind) { kind.scan() }

func byTuple(cart: Cart) { cart.pair.0.scan() }

func byFallback(cart: Cart?, spare: Cart) { (cart ?? spare).scan() }

func byRequirement(scanner: any Scanner) { scanner.target.scan() }

func rowByIndex(cart: Cart) { cart.rows[0].scan() }

func rowByLoop(cart: Cart) {
    for row in cart.rows { row.scan() }
}

func rowByNumberedLoop(cart: Cart) {
    for (index, row) in cart.rows.enumerated() { row.scan() }
}

func rowByKey(cart: Cart) { cart.byName["a"]?.scan() }

func rowByPair(cart: Cart) {
    for (name, row) in cart.byName { row.scan() }
}

func rowByClosure(cart: Cart) { cart.rows.forEach { $0.scan() } }

func rowByNamedClosure(cart: Cart) { cart.rows.forEach { row in row.scan() } }

func rowByFirst(cart: Cart) { cart.rows.filter { true }.first?.scan() }

func rowByOwnClosure(cart: Cart) { cart.each { row, shelf in row.scan() } }

func rowBySubscript(cart: Cart) { cart["a"].scan() }

func shelfByOwnClosure(cart: Cart) { cart.each { $1.scan() } }

func shelfByField(cart: Cart) { cart.shelf.scan() }

func shelfByRequirement(scanner: Scanner) { scanner.current().scan() }

func shelfByShadow(cart: Cart, shelf: Shelf) {
    let cart = shelf
    cart.scan()
}

func text(name: String) {
    name.scan()
    "a".scan()
}

func outside(device: Device) { device.scan() }

func unknown() { find().scan() }

func options(cart: Cart, shelf: Shelf) {
    cart.options().apply()
}

func inner(options: Shelf.Options) { options.apply() }

struct Desk {
    let cart: Cart
    var spare: Shelf

    func own() {
        cart.scan()
        self.cart.scan()
    }

    var ownProperty: Int {
        spare.scan()
        return 1
    }
}

extension Cart.Options {
    func reapply() { self.apply() }
}

func byLocalType() {
    class Small: Cart {}
    Small.make()
    Small(rows: []).scan()
}

func byLibraryExtension(text: String) { text.each[0].scan() }

func fetch(cart: Cart) async throws {
    let row = try await cart.load(id: 1) { row in row.scan() }
}

func state(shelf: Shelf, state: State) {
    if case .sold(let cart) = state { cart.scan() }
    switch state {
    case let .kept(shelf, row): shelf.scan()
    case .scan: break
    }
    if case .scan = state {}
}

struct Labels {
    @Labeled(mark: .plain) var name = "a"
}

func each(rows: [Row]) {
    for row in rows.sorted() { row.scan() }
}

func outsideResult(device: Device) { device.first.scan() }

func tagLabel(tag: Tag) -> String { tag.label }

func ticketCode(ticket: Ticket) -> String { ticket.code }

func windowEnd(window: Window) -> Int { window.upperBound }

func rangeEnd(range: ClosedRange<Int>) -> Int { range.upperBound }

func posterTitle(poster: Poster) -> String { poster.title }

func afterOperator(shelf: Shelf, cart: Cart) -> String { "size: " + cart.size + "." }

func ofUnknownElements(carts: CartList) {
    let all = Array(carts)
    _ = all.map { $0.size }
}

func ofMappedFlag(flag: Bool?) {
    _ = flag.map { $0 ? [Cart.make()] : [] }?.first?.size
}

func besideOperator(shelf: Shelf, cart: Cart) -> String { cart.size + shelf.name }

func ofParameter<N: Named>(_ named: N) -> String { "a" + N.kind }

func ofConstraint<N>(_ named: N.Type) -> String where N: Named { N.kind }

struct Holder<N: Named> {
    func ofType() -> String { N.kind }
}

func madeForNobody(library: Library) { library.take(.init()) }

func byGuard(desk: Desk) {
    guard let own = desk.latest(), let cart = own.copy() else { return }
    cart.scan()
}

func byCase(sale: State) {
    switch sale {
    case let .sold(sale): sale.scan()
    default: break
    }
}

func tagRaw(tag: Tag) -> String { tag.raw }

func tagStart(tag: Tag) -> String { tag.raw(upTo: 1) }
