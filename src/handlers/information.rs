//! What the service offers: its endpoints, bodies and stars.

use astro_calc_core::{Body, CoordSystem, GeoPos, Perspective, named_stars};
use axum::extract::State;
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::handlers::App;
use crate::reply::{Json, moment};

pub async fn not_found() -> ApiError {
    ApiError::not_found("no such endpoint; see / for the list")
}

/// `/`: what the service offers.
pub async fn index(State(app): App) -> Json<Value> {
    let range = app.eph.coverage(399).map(|(a, b)| json!({ "from": moment(a), "to": moment(b) }));
    Json(json!({
        "name": env!("CARGO_PKG_NAME"),
        "version": env!("CARGO_PKG_VERSION"),
        "ephemeris_range": range,
        "station_table": app.stations.is_some(),
        "endpoints": [
            "/bodies", "/stars", "/longitude", "/longitudes", "/position", "/positions", "/extended-position", "/extended-positions", "/extended-pheno", "/timeline", "/ascendant", "/ascendant-timeline", "/angles", "/houses",
            "/ayanamsha", "/rise-set", "/rise-sets", "/rise-set-events", "/solar-time", "/delta-t", "/transposed-positions", "/transposed-transits", "/stations", "/moon-phases", "/eclipses", "/solar-transits", "/tithis", "/nakshatra", "/nakshatras", "/dasha", "/dasha/systems", "/indian-day", "/sphutas", "/greek-lots", "/pheno", "/aspects"
        ],
    }))
}

/// `/bodies`: the body keys, and whether each can be computed with the loaded files.
pub async fn bodies(State(app): App) -> Json<Value> {
    let jd = app.eph.coverage(399).map_or(2_451_545.0, |(a, b)| 0.5 * (a + b));
    let list: Vec<Value> = Body::NAMED
        .iter()
        .map(|b| {
            let ok = app.eph.calc_position(*b, jd, GeoPos::default(), CoordSystem::Ecliptic, Perspective::Geocentric).is_ok();
            json!({ "key": b.key(), "available": ok })
        })
        .collect();
    Json(json!({ "bodies": list, "stars": "see /stars; address a star as hip:NUMBER" }))
}

/// `/stars`: the built-in named stars.
pub async fn stars() -> Json<Value> {
    let list: Vec<Value> = named_stars()
        .iter()
        .map(|s| json!({ "key": s.body().to_string(), "name": s.name, "hip": s.hip, "magnitude": if s.magnitude.is_nan() { Value::Null } else { json!(s.magnitude) } }))
        .collect();
    Json(json!({ "stars": list }))
}
