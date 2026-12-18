//! What several handlers share: the ayanamsha in force, and answers that hold more than one
//! perspective.

use astro_calc_core::{Ayanamsha, Body, CoordSystem, JdUt, Perspective};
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
