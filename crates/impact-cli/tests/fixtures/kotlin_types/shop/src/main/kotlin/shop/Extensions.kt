package shop

import kotlin.properties.ReadOnlyProperty
import kotlin.reflect.KProperty
import org.example.db.Row

fun Cart.isEmpty(): Boolean = items.isEmpty()

fun String.isEmpty(): Boolean = length == 0

fun <T : Any> Row.read(vararg names: String, help: String = "", key: String): T = error(key)

inline fun <reified T : Any> Row.read(key: String): T = read<T>("x", key = key)

fun checks(block: Checks.() -> Unit): Checks = Checks().apply(block)

fun <T> T.saved(): T = this

class Setting<T>(private val default: T) {
    operator fun getValue(owner: Any?, property: KProperty<*>): T = default

    operator fun setValue(owner: Any?, property: KProperty<*>, value: T) {}
}

class Provided {
    operator fun provideDelegate(owner: Any?, property: KProperty<*>): ReadOnlyProperty<Any?, Cart> =
        error(property.name)

    operator fun getValue(owner: Any?, property: KProperty<*>): Cart = error(property.name)
}

class Step(val then: (Int) -> Unit)

fun Step.then(times: Int = 1, next: (Int) -> Unit): Step = this

fun Step.twice(): Step = then(times = 2) { println(it) }
