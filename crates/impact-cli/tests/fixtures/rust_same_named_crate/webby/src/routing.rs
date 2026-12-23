use crate::body::Body;

pub struct Router<S = ()> {
    state: S,
}

impl<S: Default> Router<S> {
    pub fn new() -> Self {
        Self::with_state(S::default())
    }

    pub fn with_state(state: S) -> Self {
        Self { state }
    }

    pub fn finish(&self) -> Body {
        set_length();
        Body::empty()
    }

    pub fn convert<T>(&self) {}

    pub fn convert_unit(&self) {
        self.convert::<()>()
    }

    pub fn peek(&self) -> Option<char> {
        None
    }

    pub fn bump(&self, next: Option<char>) -> bool {
        match next {
            Some(':') if self.peek() == Some(']') => true,
            _ => false,
        }
    }
}

pub struct Route;

impl Route {
    pub fn new() -> Self {
        Route
    }
}

fn set_length() {}

pub fn typed() {
    let _ = Router::<()>::new();
}

pub fn status() -> u16 {
    crate::core::status::ok()
}

pub fn outer() {
    fn inner() {
        set_length();
    }
    inner();
}

pub fn takes(route: &Router, name: String) {
    route.finish();
    name.finish();
}
