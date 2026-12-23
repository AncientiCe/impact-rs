package shop

import org.example.db.Row

interface Priced {
    fun price(): Int
}

abstract class Item<T : Priced>(protected val inner: T) : Priced {
    override fun price(): Int = inner.price()

    open fun check(limit: Int) {}
}

class Book(inner: Priced) : Item<Priced>(inner) {
    override fun check(limit: Int) {
        super.check(limit)
    }
}

class Cart private constructor(val items: List<Book>) {
    fun total(): Int = items.map { it.price() }.sum()

    fun close() {}

    companion object {
        fun of(row: Row, offset: Int = 0): Cart = of(row, listOf<Book>())

        fun of(row: Row, items: List<Book>): Cart = Cart(items)

        fun ofRow(row: Row): Cart = of(row)

        operator fun invoke(vararg items: Book): Cart = Cart(items.toList())
    }
}

object Clock {
    fun now(): Long = 1L
}

enum class State(val label: String) {
    OPEN("open") {
        override fun next(): State = CLOSED
    },
    CLOSED("closed") {
        override fun next(): State = OPEN
    };

    abstract fun next(): State
}

typealias Rule = Checks.(Int) -> Boolean

class Checks {
    fun fail(message: String): Nothing = error(message)

    fun rule(name: String, body: Rule) {}
}
