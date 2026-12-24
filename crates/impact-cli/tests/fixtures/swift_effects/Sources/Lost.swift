public extension Rules {
    // The parser loses its place in this one, and with it whose code the end of it is.
    static let indent = Rule(
    ) { formatter in
        formatter.each { i, token in
            guard case let .number(number, type) = token else {
            }
            switch type {
                parts = [String(number[prefix.endIndex...])]
            }
            var first = parts[0], second = "", third = ""
            formatter.swap(at: i, with: first)
            let text = first + second
            formatter.stamp(text)
        }
        """
        """
    }
    func group(_ size: Size, of number: inout String) {
        switch size {
        }
        repeat {
            if count > 0, count % size == 0 {
            }
        } while index != number.startIndex
    }
    func ranges() -> [ClosedRange<Int>] {
        forEach(.open("(")) { i, _ in
        }
    }
}
