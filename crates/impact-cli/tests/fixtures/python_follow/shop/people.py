from __future__ import annotations

import enum
from dataclasses import dataclass
from typing import Optional


class Address:
    city: str = ""

    def label(self) -> str:
        return self.city


@dataclass
class User:
    email: str
    address: Address
    boss: Optional[User] = None

    def greet(self):
        return self.email

    def label(self):
        return "user"


class Firm:
    def __init__(self, email, owner: "User"):
        self.email = email
        self.owner = owner
        self.staff: list[User] = []

    def greet(self):
        return self.email

    def label(self):
        return "firm"

    @property
    def head(self) -> User | None:
        return self.staff[0]


class Color(enum.Enum):
    RED = 1

    def label(self):
        return self.name
