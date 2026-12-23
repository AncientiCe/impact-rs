package app

import org.example.db.Row
import org.example.db.rows
import shop.Book
import shop.Cart
import shop.Checks
import shop.Clock
import shop.Priced
import shop.Provided
import shop.Rule
import shop.Setting
import shop.State
import shop.checks
import shop.isEmpty as hasNothing
import shop.read
import shop.saved

fun companion(row: Row) {
    Cart.of(row).close()
}

fun invoked(book: Book) = Cart(book)

fun chained(book: Book): Boolean = invoked(book).saved().hasNothing()

fun lambdas(carts: List<Cart>) {
    carts.filter { it.total() > 1 }.forEach { cart -> cart.close() }
}

fun scoped(cart: Cart?) {
    cart?.apply { close() }
    cart?.let { total ->
        total.close()
    }
}

fun receivers() {
    checks {
        rule("small") { if (it > 3) fail("too many") else true }
    }
}

fun narrowed(any: Any) {
    if (any !is Cart) return
    any.close()
}

fun matched(any: Any) = when (any) {
    is Clock -> any.now()
    is Book -> any.check(1)
    else -> 0
}

fun imported(row: Row): Any = row.read<String>("a") as Any

fun spread(row: Row, vararg names: String): Any = row.read(*names, help = "h", key = "k")

val stated: Rule = { it > 1 || fail("low") }

context(_: Row)
private fun shelved(cart: Cart) = cart.close()

class Shelf(private val priced: Priced) {
    var current by Setting(Cart(Book(priced)))
    val provided by Provided()

    init {
        current.close()
        provided.close()
    }

    private fun Row.isWanted(): Boolean = true

    fun wanted(all: Row): Boolean {
        val row = all.next
        return !row.isWanted()
    }

    fun local() {
        class Pile : Checks(), Cloneable
        val pile = Pile()
        pile.fail("x")
        rows().let { pile.fail("y") }
    }
}

fun mixed(row: Row, later: State) {
    listOf(Clock, later.next()).size
    row.total()
    listOf(Shelf(Book(row.priced)), later).forEach(::println)
    later.label.isEmpty()
}

fun negated(cart: Cart): Boolean = !cart.hasNothing()

fun dollars(cart: Cart, name: String) {
    println($$"costs $name $${cart.total()}")
    cart.close()
}

fun handedOn(rows: List<Row>): List<Cart> = rows.map(Cart::ofRow)
