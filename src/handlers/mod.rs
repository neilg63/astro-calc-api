//! Endpoint handlers, by family. Each resolves its parameters, calls the core library and
//! shapes JSON. None of them knows who is asking: see [`crate::routes`] for where an
//! application adds access control.

use std::sync::Arc;

use axum::extract::{FromRequestParts, Query, State};
use axum::http::request::Parts;
use serde_json::Value;

use crate::error::ApiError;
use crate::models::params::Params;
use crate::reply::Json;
use crate::state::AppState;

pub mod angles;
pub mod bulk;
pub mod eclipses;
mod common;
pub mod events;
pub mod indian;
pub mod information;
pub mod json;
pub mod lots;
pub mod positions;
pub mod rise_set;
pub mod sheet;
pub mod timeline;

/// What a handler answers with: JSON whose times are still to be written out, or an error.
pub type Reply = Result<Json<Value>, ApiError>;
/// The state every handler shares.
pub type App = State<Arc<AppState>>;

/// Extracts [`Params`], turning a malformed query string into a JSON error.
pub struct Q(pub Params);

impl<S: Send + Sync> FromRequestParts<S> for Q {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match Query::<Params>::from_request_parts(parts, state).await {
            Ok(Query(p)) => Ok(Q(p)),
            Err(e) => Err(ApiError::bad(e.body_text())),
        }
    }
}
