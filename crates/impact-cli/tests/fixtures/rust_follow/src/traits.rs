use crate::row::{Other, Row};

pub trait Named {
    fn name(&self) -> String;
}

pub trait Labeled: Named {
    fn label(&self) -> String {
        self.name()
    }
}

impl Named for Row {
    fn name(&self) -> String {
        "row".into()
    }
}

impl Labeled for Row {}

impl Named for Other {
    fn name(&self) -> String {
        "other".into()
    }
}

pub trait Shout {
    fn shout(&self) -> String;
}

impl<T: Named> Shout for T {
    fn shout(&self) -> String {
        self.name().to_uppercase()
    }
}

pub fn provided(row: &Row) -> String {
    row.label()
}

pub fn implemented(row: &Row) -> String {
    row.name()
}

pub fn bounded<N: Labeled>(named: N) -> String {
    named.label()
}

pub fn any(named: &dyn Named) -> String {
    named.name()
}

pub fn blanket(row: Row) -> String {
    row.shout()
}
