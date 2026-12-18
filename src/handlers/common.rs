//! What several handlers share: the ayanamsha in force, and answers that hold more than one
//! perspective.

use astro_calc_core::{Ayanamsha, Body, CoordSystem, GeoPos, JdUt, Perspective};
use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::handlers::json::ps_key;
use crate::models::params::{Params, perspective_key};
use crate::state::AppState;

/// Runs CPU-bound work off the async threads.
pub(crate) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work).await.map_err(|e| ApiError { status: StatusCode::INTERNAL_SERVER_ERROR, message: e.to_string() })
}

/// A moment fixed by the Sun, which a series counts from in place of the moment asked about:
/// the last solar noon (`ref=mc`) or solar midnight (`ref=ic`) at or before it. Every moment
/// of one solar day has the same one, so the answer is the same all that day.
pub(crate) struct SolarRef {
    key: &'static str,
    geo: GeoPos,
    /// The solar noon or midnight itself.
    pub jd: JdUt,
    /// The one after it: when the answer changes.
    next: JdUt,
}

impl SolarRef {
    /// What `ref` asks for at the place of the request, or `None` without it.
    pub(crate) fn find(app: &AppState, q: &Params, jd: JdUt) -> Result<Option<Self>, ApiError> {
        let Some(text) = q.solar_ref.as_deref().map(str::trim).filter(|t| !t.is_empty()) else { return Ok(None) };
        let key = match text.to_ascii_lowercase().as_str() {
            "mc" | "noon" => "mc",
            "ic" | "midnight" => "ic",
            _ => return Err(ApiError::bad("unknown ref (use mc for solar noon or ic for solar midnight)")),
        };
        let geo = q.geo()?.ok_or_else(|| ApiError::bad("ref needs a location: loc=lat,lng or lat and lng"))?;
        let (last, next) = if key == "mc" {
            (app.eph.last_solar_noon(jd, geo)?, app.eph.next_solar_noon(jd, geo)?)
        } else {
            (app.eph.last_solar_midnight(jd, geo)?, app.eph.next_solar_midnight(jd, geo)?)
        };
        Ok(Some(Self { key, geo, jd: last.value, next: next.value }))
    }

    /// Whether the reference is solar noon; otherwise it is solar midnight.
    pub(crate) fn is_noon(&self) -> bool {
        self.key == "mc"
    }

    /// Where `days` solar days in a row begin, the first of them `back` days before the
    /// reference, and where the last ends: `days + 1` moments, each the Sun's own noon or
    /// midnight, not a whole number of days from the reference.
    pub(crate) fn day_bounds(&self, app: &AppState, back: usize, days: usize) -> Result<Vec<f64>, ApiError> {
        // Half a day from one crossing, the last before is the one before it and the
        // next after is the one after it.
        let step = |from: f64, forward: bool| -> Result<f64, ApiError> {
            let at = if forward { from + 0.5 } else { from - 0.5 };
            let found = match (self.is_noon(), forward) {
                (true, true) => app.eph.next_solar_noon(at, self.geo),
                (true, false) => app.eph.last_solar_noon(at, self.geo),
                (false, true) => app.eph.next_solar_midnight(at, self.geo),
                (false, false) => app.eph.last_solar_midnight(at, self.geo),
            }?;
            Ok(found.value.value())
        };
        let mut first = self.jd.value();
        for _ in 0..back {
            first = step(first, false)?;
        }
        let mut bounds = Vec::with_capacity(days + 1);
        bounds.push(first);
        for _ in 0..days {
            bounds.push(step(bounds[bounds.len() - 1], true)?);
        }
        Ok(bounds)
    }

    /// The moment to count from, and the reference if one was asked for.
    pub(crate) fn resolve(app: &AppState, q: &Params, jd: JdUt) -> Result<(JdUt, Option<Self>), ApiError> {
        let found = Self::find(app, q, jd)?;
        Ok((found.as_ref().map_or(jd, |r| r.jd), found))
    }

    /// Adds `ref` and `next_ref_date` to a response whose `date` is the reference moment.
    pub(crate) fn describe(&self, response: &mut Value) {
        response["ref"] = json!(self.key);
        response["next_ref_date"] = crate::reply::moment(self.next.value());
    }
}

/// The requested ayanamshas with their values, and the one to subtract from longitudes if
/// `sid=1` and the coordinates are ecliptic.
pub(crate) fn ayanamsha_values(app: &AppState, q: &Params, jd: JdUt, cs: CoordSystem) -> Result<(Value, Option<f64>), ApiError> {
    let ayas = q.ayanamshas()?;
    let values = app.eph.ayanamshas(jd, &ayas)?;
    let list: Vec<Value> = ayas.iter().zip(&values).map(|(a, v)| json!({ "key": a.key(), "value": v })).collect();
    let applied = if q.sid == Some(true) && (cs == CoordSystem::Ecliptic || q.all_systems()) {
        Some(*values.first().ok_or_else(|| ApiError::bad("sid=1 needs an ayanamsha: aya=key"))?)
    } else {
        None
    };
    Ok((Value::Array(list), applied))
}

/// The ayanamsha to subtract in the longitude endpoints: the first one named in `aya`.
pub(crate) fn longitude_ayanamsha(app: &AppState, q: &Params, jd: JdUt) -> Result<(Option<Ayanamsha>, Value), ApiError> {
    match q.ayanamshas()?.first().copied() {
        Some(aya) => Ok((Some(aya), json!({ "key": aya.key(), "value": app.eph.ayanamsha(jd, aya)? }))),
        None => Ok((None, Value::Null)),
    }
}

/// Whether a body can be seen from a perspective: not the body the observer sits on, and,
/// away from the Earth, not the ascendant or the Earth's lunar points.
pub(crate) fn seen_from(body: Body, ps: Perspective) -> bool {
    if ps.is_earth_based() { body != Body::Earth } else { Body::set_for(&[body], ps).contains(&body) }
}

/// Several perspectives returned together: the key that names them (`tg`, `hg`, `htg` or
/// `both`) and the perspectives in the order of their blocks.
pub(crate) struct Combined {
    pub(crate) key: &'static str,
    pub(crate) views: Vec<Perspective>,
}

impl Combined {
    /// Takes a combined `ps` out of the request, which is then resolved as its leading
    /// perspective: topocentric if that is one of them (so a place is required), geocentric
    /// otherwise.
    pub(crate) fn take(q: &mut Params) -> Result<Option<Self>, ApiError> {
        let Some((key, views)) = q.combined_views() else { return Ok(None) };
        let single_horizon = !q.all_systems() && q.coord_system()? == CoordSystem::Horizontal;
        if single_horizon && views.iter().any(|v| !v.is_earth_based()) {
            return Err(ApiError::bad(format!("cs=hor needs an observer on the Earth: it is not available with ps={key}")));
        }
        let lead = if views.contains(&Perspective::Topocentric) { Perspective::Topocentric } else { Perspective::Geocentric };
        q.ps = Some(perspective_key(lead).into());
        Ok(Some(Self { key, views }))
    }

    /// The bodies of the request: those of its leading perspective, then any that only
    /// another of the perspectives adds to a set (the Earth, seen from the Sun).
    pub(crate) fn bodies(&self, q: &Params, mut list: Vec<Body>, default: &[Body]) -> Result<Vec<Body>, ApiError> {
        for view in &self.views {
            for body in q.body_list(*view, default)? {
                if !list.contains(&body) {
                    list.push(body);
                }
            }
        }
        Ok(list)
    }

    /// One object from a block for each perspective, each under its short key (`helio`,
    /// `topo`, `geo`). A body that cannot be seen from a perspective has no block for it.
    pub(crate) fn nest(&self, mut into: Value, mut block: impl FnMut(usize, Perspective) -> Option<Value>) -> Value {
        for (i, view) in self.views.iter().enumerate() {
            if let Some(value) = block(i, *view) {
                into[perspective_key(*view)] = value;
            }
        }
        into
    }
}

/// The key of the perspective in a response: the full name, or the combined key.
pub(crate) fn ps_label(ps: Perspective, combined: &Option<Combined>) -> &'static str {
    combined.as_ref().map_or(ps_key(ps), |c| c.key)
}
