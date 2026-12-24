struct User {
  int email;
  int name;
  int size() const { return email + name; }
};

struct Shop {
  User owner;
};

struct Firm { int email; };

int typed(const User& u) { return u.email; }

int other(const User* u) { return u->name; }

int nested(const Shop& s) { return s.owner.email; }

int firm(const Firm& f) { return f.email; }

User made() { return User{.email = 1, .name = 2}; }

int given() { return made().email; }

void written(User* u) { u->email = 3; }
