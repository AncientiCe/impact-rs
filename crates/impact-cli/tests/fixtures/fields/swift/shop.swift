struct User {
    var email: String
    let name: String
}

struct Shop {
    let owner: User
}

struct Firm { let email: String }

enum Color { case red, green }

func typed(u: User) -> String { u.email }

func other(u: User) -> String { u.name }

func nested(s: Shop) -> String { s.owner.email }

func firm(f: Firm) -> String { f.email }

func made() -> User { User(email: "a", name: "b") }

func given() -> String { made().email }

func written(u: inout User) { u.email = "c" }

func red() -> Color { Color.red }
