import typing as t

from .base import Model


def audited(func):
    return func


def by_price(item):
    return item


class Money:
    def __init__(self, amount):
        self.amount = amount

    def add(self):
        return self

    def items(self):
        return []


class Order(Model):
    def __init__(self, money: Money):
        self.money = money

    @property
    def price(self) -> int:
        return 1

    def items(self):
        return []

    @audited
    def close(self):
        self.save()
        return self.money.add()

    def add(self):
        return dict(a=1).items()


def total(order: t.Optional[Order]):
    return order.price


def sort_orders(orders):
    return sorted(orders, key=by_price)


def register(app):
    def handler():
        return total(None)

    return handler
