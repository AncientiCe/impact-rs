pub struct CookieJar(cookie::CookieJar);

impl CookieJar {
    pub fn new() -> Self {
        CookieJar(cookie::CookieJar::new())
    }

    pub fn named(&self, name: &str) -> bool {
        self.0.get(name).is_some()
    }
}

pub fn parse() -> usize {
    let jar = cookie::CookieJar::new();
    usize::from(jar.named("id"))
}

pub fn wrapped() -> CookieJar {
    CookieJar::new()
}
