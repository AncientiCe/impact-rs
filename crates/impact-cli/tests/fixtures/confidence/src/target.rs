pub struct Target;

impl Target {
    pub fn shared(&self) -> bool {
        true
    }
}

pub fn unique_target() -> bool {
    false
}
