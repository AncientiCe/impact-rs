pub struct Body(Vec<u8>);

impl From<()> for Body {
    fn from(_: ()) -> Self {
        Body(nothing())
    }
}

fn nothing() -> Vec<u8> {
    Vec::new()
}

macro_rules! body_from_impl {
    ($ty:ty) => {
        impl From<$ty> for Body {
            fn from(buf: $ty) -> Self {
                Body(buf.into())
            }
        }
    };
}

body_from_impl!(&'static str);
body_from_impl!(String);
