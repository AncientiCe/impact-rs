package shop

fun openAll(item: Any, wanted: Boolean) {
    when (item) {
        is Box if item.isFull() -> item.open()
        is Bag if (wanted && allowed()) -> {
            item.open()
        }
        else if allowed() -> label(item)
        else -> Unit
    }
}

fun plain(item: Any, wanted: Boolean) {
    label(item)
    if (wanted) listOf(1).forEach { n -> label(n) }
    val text = if (wanted) "a" else if (allowed()) "b" else "if x -> y"
    label(text)
}

fun after(box: Box) = box.open()
