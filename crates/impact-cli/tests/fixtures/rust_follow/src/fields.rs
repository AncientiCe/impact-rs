pub struct User {
    pub email: String,
    pub name: String,
}

pub struct Shop {
    pub owner: User,
}

pub struct Firm {
    pub email: String,
}

impl User {
    /// Not the field.
    pub fn name(&self) -> usize {
        1
    }
}

pub fn typed(user: &User) -> usize {
    user.email.len()
}

pub fn other(user: &User) -> usize {
    user.name.len()
}

pub fn calls(user: &User) -> usize {
    user.name()
}

pub fn nested(shop: Shop) -> String {
    shop.owner.email
}

pub fn firm(firm: Firm) -> String {
    firm.email
}

pub fn made(email: String) -> User {
    User {
        email,
        name: String::new(),
    }
}

pub fn written(user: &mut User) {
    user.email = String::new();
}

pub fn taken_apart(user: User) -> String {
    let User { email, .. } = user;
    email
}

pub fn printed(user: User) {
    println!("{}", user.email);
}
