use crate::amount::{Amount, Cents, Label};
use crate::body::Body;

pub fn unit_body() -> Body {
    Body::from(())
}

pub fn text_body() -> Body {
    Body::from("hello")
}

pub fn formatted_body(name: &str) -> Body {
    Body::from(format!("hello {name}"))
}

pub fn amount_from_literal() -> Amount {
    Amount::from("12")
}

pub fn amount_from_parameter(cents: Cents) -> Amount {
    Amount::from(cents)
}

pub fn amount_from_local() -> Amount {
    let cents = Cents(5);
    Amount::from(cents)
}

pub fn amount_from_unknown(texts: &[&'static str]) -> Amount {
    Amount::from(texts[0])
}

pub fn label_from_unknown(texts: &[&'static str]) -> Label {
    Label::from(texts[0])
}

pub fn label_from_borrowed(text: &String) -> Label {
    Label::from(text)
}
