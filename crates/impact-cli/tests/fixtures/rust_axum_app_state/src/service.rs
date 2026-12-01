mod semantic;

use std::sync::Arc;

use axum::extract::State;
use axum::routing::{get, post};
use axum::Router;

use crate::catalog::Catalog;

#[derive(Clone)]
struct App(Arc<Inner>);

struct Inner {
    catalog: Catalog,
    semantic: semantic::Engine,
}

impl App {
    async fn blocking<F>(&self, f: F) -> String
    where
        F: FnOnce(&Inner) -> String + Send + 'static,
    {
        let state = self.0.clone();
        tokio::task::spawn_blocking(move || f(&state))
            .await
            .unwrap_or_default()
    }
}

async fn search(State(app): State<App>) -> String {
    app.blocking(move |s| s.semantic.search("query")).await
}

async fn lookup(State(app): State<App>) -> String {
    app.blocking(move |s| s.catalog.search("query")).await
}

async fn rebuild(State(app): State<App>) -> String {
    app.blocking(move |s| s.catalog.search("all")).await
}

async fn health() -> String {
    String::from("ok")
}

pub fn serve() -> Router {
    let inner = Inner {
        catalog: Catalog,
        semantic: semantic::Engine::new(),
    };
    Router::new()
        .route("/v1/search", post(search))
        .route("/v1/lookup", get(lookup))
        .route("/v1/rebuild", axum::routing::put(rebuild))
        .route("/health", get(health))
        .with_state(App(Arc::new(inner)))
}
