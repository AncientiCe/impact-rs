//! Types that other crates have a part in.

use std::net::TcpListener;

pub type Door = TcpListener;

pub trait Open {
    fn open(&self) -> bool;
}

impl Open for Door {
    fn open(&self) -> bool {
        true
    }
}

pub fn through_another_name(door: &Door) -> bool {
    door.open()
}

pub struct Reason;

impl Reason {
    pub fn is_fatal(&self) -> bool {
        true
    }
}

pub enum Failure {
    Unread(Reason),
}

pub fn carried_by_a_case(door: &Door) -> bool {
    match door.run("bell") {
        Err(Failure::Unread(reason)) => reason.is_fatal(),
        _ => false,
    }
}

pub trait Step: Clone {}

#[derive(Clone)]
pub struct Steps;

impl Step for Steps {}

macro_rules! step {
    ($name:ident) => {
        pub fn $name(self) -> Self {
            self
        }
    };
}

impl Steps {
    step!(up);

    pub fn wrapped(self) -> Self {
        self
    }
}

/// Nothing says what `up` gives, so this is a guess and not nothing.
pub fn after_a_made_method(steps: Steps) -> Steps {
    steps.up().wrapped()
}

pub trait Tapped: Sized {
    fn tapped(self) -> Tap<Self> {
        Tap(self)
    }
}

impl<T> Tapped for T {}

pub struct Tap<T>(T);

impl<T> Tap<T> {
    pub fn drip(&self) -> bool {
        true
    }
}

pub fn through_what_every_type_gets(door: &Door) -> bool {
    door.accept().unwrap().tapped().drip()
}

pub trait Render {
    fn render(self) -> u8;
}

impl Render for () {
    fn render(self) -> u8 {
        0
    }
}

pub fn nothing() -> u8 {
    ().render()
}

/// What `freeze` of another crate gives isn't known, which doesn't make it `()`.
pub fn unknown(bytes: bytes::BytesMut) -> u8 {
    bytes.freeze().render()
}
