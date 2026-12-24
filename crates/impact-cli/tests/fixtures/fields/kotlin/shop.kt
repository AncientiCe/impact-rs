package shop

data class User(var email: String, val name: String)

class Shop(val owner: User) {
    val title = "Shop"

    fun title(): String = title
}

class Firm(val email: String)

enum class Color { RED, GREEN }

fun typed(u: User) = u.email

fun other(u: User) = u.name

fun nested(s: Shop) = s.owner.email

fun firm(f: Firm) = f.email

fun made() = User(email = "a", name = "b")

fun given() = made().email

fun written(u: User) { u.email = "c" }

fun red(): Color = Color.RED
