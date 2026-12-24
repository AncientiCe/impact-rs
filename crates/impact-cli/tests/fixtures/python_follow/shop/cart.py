from __future__ import annotations

import typing as t
from contextlib import contextmanager

from . import people
from .base import Loose, Store

if t.TYPE_CHECKING:
    from .people import User

    P = t.TypeVar("P", covariant=True)

    class Proxied(t.Protocol[P]):
        def unwrapped(self) -> P: ...

    class UserProxy(Proxied[User], User): ...

__all__ = ["Cart"]
__all__ += ["opened"]

Party = t.Union["people.Firm", "User"]


class Cart(Store["User"]):
    def __init__(self, user):
        super().__init__(user)
        self.log = Log()

    def close(self):
        super().close()
        self.log.close()

    def users(self) -> t.Iterator[User]:
        yield self.item

    def by_name(self) -> dict[str, people.Firm]:
        return {}


class Log:
    def close(self):
        pass

    def write(self):
        pass

    flush = write


class Counter:
    def close(self):
        pass


class Proxy:
    pass


current: Cart = Proxy()  # type: ignore
owner: UserProxy = Proxy()  # type: ignore


@contextmanager
def opened(user: User):
    cart = Cart(user)
    yield cart


def find(party: Party, name=None):
    return party.greet()


def make():
    return Loose()
