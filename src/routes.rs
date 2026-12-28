//! The routes, in groups that an application can guard, leave out or add to.
//!
//! The API itself has no access control. An application that needs some wraps the groups in
//! its own middleware before [`serve`] finishes them:
//!
//! ```
//! use std::sync::Arc;
//!
//! use astro_calc_api::axum::{Router, extract::Request, middleware::{Next, from_fn}, response::Response};
//! use astro_calc_api::{AppState, error::ApiError, limits::Limits, routes};
//!
//! async fn signed_in(mut request: Request, next: Next) -> Result<Response, ApiError> {
//!     if !request.headers().contains_key("authorization") {
//!         return Err(ApiError::unauthorized("a token is required"));
//!     }
//!     // Check the token here. What it allows can go with the request:
//!     request.extensions_mut().insert(Limits { max_records: Some(500), ..Limits::default() });
//!     Ok(next.run(request).await)
//! }
//!
//! fn app(state: Arc<AppState>) -> Router {
//!     let guarded = routes::calculations().merge(routes::bulk()).route_layer(from_fn(signed_in));
//!     routes::serve(routes::information().merge(guarded), state)
//! }
//! ```
//!
//! The guard runs before the handler, and before any of the request's body is read. It is
//! not run for paths that are no route, which stay a plain 404.

use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware::from_fn;
use axum::routing::{get, post};

use crate::handlers::{angles, bulk, eclipses, events, indian, information, lots, positions, rise_set, sheet, timeline};
use crate::limits::MAX_BODY_BYTES;
use crate::reply::format_times;
use crate::state::AppState;

/// Routes still to be given their state, by [`serve`].
pub type Routes = Router<Arc<AppState>>;

/// What the service offers: `/`, `/bodies` and `/stars`.
pub fn information() -> Routes {
    Router::new().route("/", get(information::index)).route("/bodies", get(information::bodies)).route("/stars", get(information::stars))
}

/// Every calculation for one moment or one span of time: all the `GET` endpoints but those
/// of [`information()`].
pub fn calculations() -> Routes {
    Router::new()
        .route("/longitude", get(positions::longitude))
        .route("/longitudes", get(positions::longitudes))
        .route("/position", get(positions::position))
        .route("/positions", get(positions::positions))
        .route("/extended-position", get(positions::extended_position))
        .route("/extended-positions", get(positions::extended_positions))
        .route("/extended-pheno", get(positions::extended_pheno))
        .route("/pheno", get(positions::pheno))
        .route("/aspects", get(positions::aspects))
        .route("/timeline", get(timeline::timeline))
        .route("/ascendant-timeline", get(timeline::ascendant_timeline))
        // Former names, kept so existing clients keep working.
        .route("/progress", get(timeline::timeline))
        .route("/ascendant-progress", get(timeline::ascendant_timeline))
        .route("/ascendant", get(angles::ascendant))
        .route("/angles", get(angles::angles))
        .route("/houses", get(angles::houses))
        .route("/ayanamsha", get(angles::ayanamsha))
        .route("/rise-set", get(rise_set::rise_set))
        .route("/rise-sets", get(rise_set::rise_sets))
        .route("/rise-set-events", get(rise_set::rise_set_events))
        .route("/solar-time", get(rise_set::solar_time))
        .route("/delta-t", get(rise_set::delta_t))
        .route("/transposed-positions", get(rise_set::transposed_positions))
        .route("/transposed-transits", get(rise_set::transposed_transits))
        .route("/stations", get(events::stations))
        .route("/moon-phases", get(events::moon_phases))
        .route("/eclipses", get(eclipses::eclipses))
        .route("/solar-transits", get(eclipses::solar_transits))
        .route("/tithis", get(events::tithis))
        .route("/nakshatra", get(indian::nakshatra))
        .route("/nakshatras", get(indian::nakshatras))
        .route("/dasha", get(indian::dasha))
        .route("/dasha/systems", get(indian::dasha_systems))
        .route("/indian-day", get(indian::indian_day))
        .route("/sphutas", get(indian::sphutas))
        .route("/greek-lots", get(lots::greek_lots))
}

/// Calculations over many records, from JSON or a spreadsheet: every `POST` endpoint, all
/// under `/bulk/`.
pub fn bulk() -> Routes {
    Router::new()
        .route("/bulk/charts", post(bulk::charts))
        .route("/bulk/aspects/pairs", post(bulk::aspects_pairs))
        .route("/bulk/aspects/one-to-many", post(bulk::aspects_one_to_many))
        .route("/bulk/aspects/many-to-many", post(bulk::aspects_many_to_many))
        .route("/bulk/sheet/preview", post(sheet::preview))
        .route("/bulk/charts/sheet", post(sheet::charts))
        .route("/bulk/aspects/pairs/sheet", post(sheet::aspects_pairs))
        .route("/bulk/aspects/one-to-many/sheet", post(sheet::aspects_one_to_many))
        .route("/bulk/aspects/many-to-many/sheet", post(sheet::aspects_many_to_many))
}

/// Every route of the API.
pub fn all() -> Routes {
    information().merge(calculations()).merge(bulk())
}

/// Finishes a set of routes into a service: adds the limit on the size of a body, the answer
/// for unknown paths and the layer that writes times as `df` asks, then gives them `state`.
///
/// An application's own routes can be merged in first. Those that answer with
/// [`reply::Json`](crate::reply::Json) need that layer, so they belong in here; they can
/// have a state of their own, given to them by `with_state` before they are merged.
pub fn serve(routes: Routes, state: Arc<AppState>) -> Router {
    routes.layer(DefaultBodyLimit::max(MAX_BODY_BYTES)).fallback(information::not_found).layer(from_fn(format_times)).with_state(state)
}
