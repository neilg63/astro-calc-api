//! REST API over `astro-calc-core`.
//!
//! Most endpoints are a `GET` that answers for one moment (`dt` or `jd`), optionally at one
//! place, and returns JSON. The bulk endpoints are `POST`s that take many records in a JSON body. See the README for the parameters.

pub mod bulk;
pub mod config;
mod dasha;
pub mod error;
pub mod handlers;
mod motion;
mod nakshatra;
pub mod params;
pub mod reply;
pub mod sheet;
mod greek_lots;
mod transit_events;
mod sphuta;

use std::path::Path;
use std::sync::Arc;

use astro_calc_core::{EphemError, Ephemeris, StationTable};
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};

/// What the handlers share: the ephemeris and, if present, a pre-computed station table.
pub struct AppState {
    pub eph: Ephemeris,
    pub stations: Option<StationTable>,
    /// Largest spreadsheet the bulk endpoints accept, in bytes.
    pub max_spreadsheet_bytes: usize,
}

impl AppState {
    /// Loads every `.bsp` file in `data_dir`, and `stations.bin` there if it was built from
    /// the same ephemeris.
    pub fn load(data_dir: impl AsRef<Path>) -> Result<Self, EphemError> {
        let table = data_dir.as_ref().join("stations.bin");
        Self::load_with_table(data_dir, table)
    }

    /// Loads every `.bsp` file in `data_dir` and the station table at `table`, which is
    /// ignored if it is missing or was built from a different ephemeris.
    pub fn load_with_table(data_dir: impl AsRef<Path>, table: impl AsRef<Path>) -> Result<Self, EphemError> {
        let eph = Ephemeris::open_dir(&data_dir)?;
        let stations = StationTable::open(table).ok().filter(|t| t.matches(&eph));
        let max_spreadsheet_bytes = (config::DEFAULT_MAX_SPREADSHEET_UPLOAD_MB * 1024.0 * 1024.0) as usize;
        Ok(Self { eph, stations, max_spreadsheet_bytes })
    }
}

/// The application's routes.
pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(handlers::index))
        .route("/bodies", get(handlers::bodies))
        .route("/stars", get(handlers::stars))
        .route("/longitude", get(handlers::longitude))
        .route("/longitudes", get(handlers::longitudes))
        .route("/position", get(handlers::position))
        .route("/positions", get(handlers::positions))
        .route("/extended-position", get(handlers::extended_position))
        .route("/extended-positions", get(handlers::extended_positions))
        .route("/extended-pheno", get(handlers::extended_pheno))
        .route("/timeline", get(handlers::timeline))
        // Former names, kept so existing clients keep working.
        .route("/progress", get(handlers::timeline))
        .route("/ascendant-progress", get(handlers::ascendant_timeline))
        .route("/ascendant", get(handlers::ascendant))
        .route("/ascendant-timeline", get(handlers::ascendant_timeline))
        .route("/angles", get(handlers::angles))
        .route("/houses", get(handlers::houses))
        .route("/ayanamsha", get(handlers::ayanamsha))
        .route("/rise-set", get(handlers::rise_set))
        .route("/rise-sets", get(handlers::rise_sets))
        .route("/rise-set-events", get(handlers::rise_set_events))
        .route("/transposed-positions", get(handlers::transposed_positions))
        .route("/transposed-transits", get(handlers::transposed_transits))
        .route("/stations", get(handlers::stations))
        .route("/moon-phases", get(handlers::moon_phases))
        .route("/tithis", get(handlers::tithis))
        .route("/nakshatra", get(handlers::nakshatra))
        .route("/nakshatras", get(handlers::nakshatras))
        .route("/dasha", get(handlers::dasha))
        .route("/dasha/systems", get(handlers::dasha_systems))
        .route("/indian-day", get(handlers::indian_day))
        .route("/sphutas", get(handlers::sphutas))
        .route("/greek-lots", get(handlers::greek_lots))
        .route("/pheno", get(handlers::pheno))
        .route("/aspects", get(handlers::aspects))
        .route("/bulk/charts", post(bulk::charts))
        .route("/bulk/aspects/pairs", post(bulk::aspects_pairs))
        .route("/bulk/aspects/one-to-many", post(bulk::aspects_one_to_many))
        .route("/bulk/aspects/many-to-many", post(bulk::aspects_many_to_many))
        .route("/bulk/sheet/preview", post(sheet::preview))
        .route("/bulk/charts/sheet", post(sheet::charts))
        .route("/bulk/aspects/pairs/sheet", post(sheet::aspects_pairs))
        .route("/bulk/aspects/one-to-many/sheet", post(sheet::aspects_one_to_many))
        .route("/bulk/aspects/many-to-many/sheet", post(sheet::aspects_many_to_many))
        .layer(DefaultBodyLimit::max(bulk::MAX_BODY_BYTES))
        .fallback(handlers::not_found)
        // Writes each answer out, its times in the form `df` asks for.
        .layer(axum::middleware::from_fn(reply::format_times))
        .with_state(state)
}
