package shop

class Box(val size: Int) {
    fun open() {}

    fun isFull(): Boolean = size > 3
}

class Bag {
    fun open() {}
}

fun allowed(): Boolean = true

fun label(item: Any): String = "$item"
