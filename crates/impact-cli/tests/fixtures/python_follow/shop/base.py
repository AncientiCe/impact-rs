from typing import Generic, TypeVar

T = TypeVar("T")


class Store(Generic[T]):
    def __init__(self, item: T):
        self.item = item

    def first(self) -> T:
        return self.item

    def close(self):
        pass

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()


class Loose:
    def __getattr__(self, name):
        return name
