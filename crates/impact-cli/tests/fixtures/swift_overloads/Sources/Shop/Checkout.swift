func open(row: Row) -> Cart {
    let cart = Cart(rows: [row])
    _ = cart.position(of: row)
    return cart
}

func reopen(id: Int) -> Int {
    let cart = Cart(id: id)
    return cart.position { $0.price > 1 }
}

func fill(cart: Cart, row: Row) {
    cart.add(row, row, row)
}

func peek(tokens: [Int]) -> Int {
    return tokens[0]
}

func sheet(cart: Cart) -> String {
    return cart.note
}

func run(count: (Int) -> Int) -> Int {
    return count(3)
}

func each(ids: [Int]) -> [[Row]] {
    return ids.map(load)
}

class Printer {
    func checked(_ rows: [Row]) {}

    func sum(_ rows: [Row], from start: Int) {}

    func show(rows: [Row]) -> Int {
        return sum(rows)
    }
}
