use std::sync::Arc;

use crate::row::Row;
use crate::shapes::Shape;
use crate::store::{Cursor, Guard, Holder, Store};

pub fn field(store: &Store) -> bool {
    store.rows[0].scan()
}

pub fn in_a_loop(store: &Store) {
    for row in store.rows.iter().rev() {
        row.scan();
    }
}

pub fn of_a_map(store: &Store) {
    for (_, row) in &store.by_name {
        row.scan();
    }
}

pub fn of_an_option(store: &Store) -> bool {
    store.last.as_ref().unwrap().scan()
}

pub fn if_let(store: &Store) -> bool {
    if let Some(row) = &store.last {
        return row.scan();
    }
    false
}

pub fn let_else(store: &Store) -> bool {
    let Some(row) = store.first() else {
        return false;
    };
    row.scan()
}

pub fn locked(store: &Store) -> bool {
    let row = store.current.lock().unwrap();
    row.scan()
}

pub async fn awaited(store: &Store) -> bool {
    match store.load().await {
        Ok(row) => row.scan(),
        Err(_) => false,
    }
}

pub fn in_a_closure(store: &Store) -> usize {
    store.rows.iter().filter(|row| row.scan()).count()
}

pub fn mapped(store: &Store) -> bool {
    let row = store.last.as_ref().map(|row| Row::new(row.id));
    row.unwrap_or_default().scan()
}

pub fn handed(store: &Store) {
    store.each(|row, _| {
        row.scan();
    });
}

pub fn handed_by_bound(store: &Store) {
    store.with(|row| {
        row.scan();
    });
}

pub fn in_a_macro(store: &Store) {
    assert!(store.rows[0].scan(), "no row");
}

pub fn generic(holder: Holder<Row>) -> bool {
    holder.get().scan() && holder.held.scan()
}

pub fn dereferenced(guard: Guard) -> bool {
    guard.scan()
}

pub fn iterated(cursor: Cursor) -> usize {
    cursor.filter(|row| row.scan()).count()
}

pub fn carried(shape: Shape) -> bool {
    match shape {
        Shape::Single(row) => row.scan(),
        Shape::Named { row, .. } => row.scan(),
        Shape::Empty => false,
    }
}

pub fn a_block(store: &Store, is_first: bool) -> bool {
    let row = if is_first {
        &store.rows[0]
    } else {
        store.first().unwrap()
    };
    row.scan()
}

pub fn a_function_in_a_field(store: &Store) -> bool {
    (store.check)(1).scan()
}

pub fn shared(row: Arc<Row>) -> bool {
    let other = Arc::clone(&row);
    other.scan()
}

/// The length of a list, and not of `Other`.
pub fn length(store: &Store) -> usize {
    store.rows.len()
}
