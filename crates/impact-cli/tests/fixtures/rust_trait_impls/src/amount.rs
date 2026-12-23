use std::fmt;

pub struct Amount(pub i64);

pub struct Cents(pub i64);

impl From<Cents> for Amount {
    fn from(cents: Cents) -> Self {
        Amount(whole(cents.0))
    }
}

impl From<&str> for Amount {
    fn from(text: &str) -> Self {
        Amount(parsed(text))
    }
}

impl fmt::Display for Amount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", rounded(self.0))
    }
}

impl fmt::Debug for Amount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", raw(self.0))
    }
}

fn whole(cents: i64) -> i64 {
    cents / 100
}

fn parsed(text: &str) -> i64 {
    text.len() as i64
}

fn rounded(value: i64) -> i64 {
    value
}

fn raw(value: i64) -> i64 {
    value
}

pub struct Label(pub String);

impl From<&str> for Label {
    fn from(text: &str) -> Self {
        Label(text.to_string())
    }
}
