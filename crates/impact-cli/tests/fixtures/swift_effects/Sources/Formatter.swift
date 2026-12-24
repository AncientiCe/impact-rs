struct Formatter {
    func each(_ body: (Int, Token) -> Void) {}
    func stamp(_ text: String) {}
    func swap(at index: Int, with text: String) {}
}
