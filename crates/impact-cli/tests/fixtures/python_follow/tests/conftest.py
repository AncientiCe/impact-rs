import pytest

from shop import Firm


@pytest.fixture
def firm(owner):
    firm = Firm("", owner)
    yield firm
