import Testing

func price() -> Int { 1 }

func total() -> Int { price() }

@Suite("Prices") struct PriceTests {
    @Test func plain() { #expect(price() == 1) }

    @Test("with a title", arguments: [1, 2])
    func each(count: Int) { #expect(total() == count) }

    @MainActor @Testing.Test
    func onMain() async { _ = price() }

    @Tested func helper() { _ = price() }
}

@Test func free() { _ = price() }
