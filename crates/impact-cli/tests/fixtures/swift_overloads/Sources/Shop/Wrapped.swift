@propertyWrapper
struct Setting {
    var wrappedValue: Int

    init(wrappedValue: Int, name: String) {
        self.wrappedValue = wrappedValue
    }

    init(name: String) {
        self.wrappedValue = 0
    }
}

struct Rule {
    let help: String

    init(help: String, _ run: () -> Void, examples: () -> String) {
        self.help = help
    }

    init(quiet: Bool) {
        self.help = ""
    }

    static var standard: Rule { Rule(quiet: true) }

    static var spare: Rule { Rule(quiet: false) }
}

struct Panel {
    @Setting(name: "limit") var limit = 3
}

struct Plain {
    @Setting(name: "size") var size: Int
}

func loud() -> Rule {
    Rule(help: "loud") {
        print("run")
    } examples: {
        "example"
    }
}

func apply(_ rules: [Rule]) {}

func applyAll() {
    apply([.standard, .init(quiet: true)])
}

func pick() {
    let rule: Rule = .spare
    print(rule.help)
}

extension Rule {
    static let quietest = Rule(help: "quietest") {
        print("run")
    } examples: {
        "example"
    }
}

@propertyWrapper
struct Marked {
    var wrappedValue: Int

    init(limit: Int = 1) {
        self.wrappedValue = limit
    }
}

struct Tagged {
    @Marked() var tag: Int
}

func pickLater(rule: Rule = .spare) {}

struct Sides {
    static var left: Sides { Sides() }
    static var right: Sides { Sides() }
}

func both() {
    turn(.left + .right)
}

func located(place: Int = #_sourceLocation, _ body: () -> Void) {}

func locate() {
    located {}
}
