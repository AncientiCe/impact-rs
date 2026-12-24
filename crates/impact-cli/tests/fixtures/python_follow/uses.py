import shop
from shop import Cart, Firm, User, cart as carts
from shop.base import Store
from shop.cart import Log, current, find, make, opened, owner
from shop.people import Address, Color


def annotated(user: User):
    return user.greet()


def as_text(user: "User | None"):
    return user.greet()


def through_module(user: "shop.User"):
    return user.greet()


def field_chain(firm: Firm):
    return firm.owner.address.label()


def through_property(firm: Firm):
    return firm.head.greet()


def looped(cart: Cart):
    for user in cart.users():
        user.greet()


def unpacked(cart: Cart):
    for name, firm in cart.by_name().items():
        firm.greet()


def listed(firm: Firm):
    return [user.greet() for user in firm.staff]


def sorted_by(firm: Firm):
    return sorted(firm.staff, key=lambda user: user.greet())


def generic(cart: Cart):
    return cart.first().greet()


def in_with(user):
    with Cart(user) as cart:
        cart.close()


def in_context(user):
    with opened(user) as cart:
        cart.close()


def proxied():
    current.close()


def through_proxy():
    user = owner.unwrapped()
    user.greet()


def commented():
    users = []  # type: list[User]
    for user in users:
        user.greet()


def made():
    return carts.Log().close()


def narrowed(thing):
    if isinstance(thing, Firm):
        return thing.greet()
    if not isinstance(thing, Log):
        return None
    return thing.close()


def set_twice(log: Log):
    thing = Cart(None)
    thing.first()
    thing = log
    return thing.close()


def either(flag):
    if flag:
        thing = Log()
    else:
        thing = Firm("", None)
    return thing.label()


def chosen(flag, user: User, firm: Firm):
    return (user if flag else firm).greet()


def walrus(firm: Firm):
    if (user := firm.head) is not None:
        return user.greet()


def awaited():
    async def inner():
        user = await load()
        return user.greet()

    return inner


async def load() -> User:
    return User("", Address())


def plain(text: str, names: list[str]):
    text.greet()
    ",".join(names).greet()
    "".greet()


def dynamic():
    return make().greet()


def unknown(thing):
    return thing.greet()


def colored():
    return Color.RED.label()


def built():
    return User(email="", address=Address())


def read(user: User):
    return user.email


def write(firm: Firm):
    firm.email = ""


def guessed(thing):
    return thing.email


class Special(Store[Log]):
    def run(self):
        self.item.close()
        self.close()
