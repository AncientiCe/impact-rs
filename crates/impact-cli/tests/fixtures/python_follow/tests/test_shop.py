import pytest

from shop.people import User


@pytest.fixture
def owner() -> User:
    return User("", None)


def test_firm(firm):
    assert firm.greet() == ""


def test_owner(owner):
    assert owner.greet() == ""


class TestLocal:
    def setup_method(self):
        self.user = User("", None)

    def test_own(self):
        assert self.user.greet() == ""
