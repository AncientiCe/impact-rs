import shop
from shop import Order


def test_total():
    assert shop.total(None) == 1


def test_close():
    order = Order(None)
    order.close()


def test_label(order):
    assert order.label == "model"


def test_shadowed(total):
    assert total
