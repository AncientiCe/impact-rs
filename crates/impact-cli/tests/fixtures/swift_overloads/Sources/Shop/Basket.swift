class Basket {
    init() {}

    func close() {}

    func ship() {
        weigh()
    }

    func weigh() {}
}

class Crate: Basket {
    override func weigh() {}

    func seal() {
        super.weigh()
        func strap() {
            tie()
        }
        strap()
    }

    func strap() {}
}

protocol Priced: Labeled {}

protocol Labeled {}

extension Labeled {
    func tag() {}
}

extension Priced {
    func show() {
        tag()
    }
}
