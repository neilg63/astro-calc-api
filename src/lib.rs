//! REST API over `astro-calc-core`.
//!
//! Most endpoints are a `GET` that answers for one moment (`dt` or `jd`), optionally at one
//! place, and returns JSON. The bulk endpoints are `POST`s that take many records in a JSON body. See the README for the parameters.
//!
//! The crate is a server and also a library: [`router`] is the whole API as an Axum router,
//! and [`routes`] has its parts, for an application that adds access control or endpoints of
//! its own.

pub mod config;
pub mod error;
pub mod handlers;
pub mod harmonic;
pub mod limits;
pub mod models;
pub mod reply;
pub mod routes;
pub mod state;

use std::sync::Arc;

/// The version of Axum the routes are built with, so that an application can use the same.
pub use axum;

pub use state::AppState;

/// The whole API, open to everyone.
pub fn router(state: Arc<AppState>) -> axum::Router {
    routes::serve(routes::all(), state)
}
