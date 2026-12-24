use crate::row::Row;

pub enum Shape {
    Single(Row),
    Named { row: Row, name: String },
    Empty,
}
