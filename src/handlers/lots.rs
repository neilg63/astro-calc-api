//! The Greek lots.

use astro_calc_core::{Body, Perspective, to_sidereal};
use axum::extract::State;
use serde_json::json;

use crate::error::ApiError;
use crate::handlers::common::longitude_ayanamsha;
use crate::handlers::json::{geo_json, ps_key, rise_set_json};
use crate::handlers::{App, Q, Reply};
use crate::reply::{Json, moment};

/// `/greek-lots`: the Greek lots of a moment at a place: Fortune, Spirit and the lots built on
/// them. Tropical longitudes, or sidereal ones when an ayanamsha is named in `aya`. A chart
/// counts as a day chart from sunrise to sunset, as the rise/set options define them.
pub async fn greek_lots(State(app): App, Q(q): Q) -> Reply {
    use crate::models::greek_lots::{Sources, lots};
    let (jd, geo, opts) = (q.jd()?, q.require_geo()?, q.rise_set_options()?);
    let ps = q.perspective()?;
    if !matches!(ps, Perspective::Geocentric | Perspective::Topocentric) {
        return Err(ApiError::bad("lots need an observer on the Earth: ps=geo or ps=topo"));
    }
    let eph = &app.eph;
    let (aya, ayanamsha) = longitude_ayanamsha(&app, &q, jd)?;
    let is_day = eph.indian_day(jd, geo, opts)?.is_day_time();
    let bodies = [Body::Sun, Body::Moon, Body::Mercury, Body::Venus, Body::Mars, Body::Jupiter, Body::Saturn];
    let lngs = eph.calc_longitudes(&bodies, jd, geo, ps, aya)?;
    let [sun, moon, mercury, venus, mars, jupiter, saturn] = [0, 1, 2, 3, 4, 5, 6].map(|i| lngs[i].lng);
    let tropical_ascendant = astro_calc_core::ascendant(jd.value(), geo);
    let ascendant = match aya {
        Some(aya) => to_sidereal(tropical_ascendant, eph.ayanamsha(jd.value(), aya)?),
        None => tropical_ascendant,
    };
    let list = lots(&Sources { ascendant, sun, moon, mercury, venus, mars, jupiter, saturn, is_day });
    Ok(Json(json!({
        "date": moment(jd.value()), "geo": geo_json(geo), "ps": ps_key(ps), "options": rise_set_json(&opts),
        "sidereal": aya.is_some(), "ayanamsha": ayanamsha,
        "is_day_time": is_day, "ascendant": ascendant,
        "lots": list.iter().map(|l| json!({ "key": l.key, "lng": l.lng })).collect::<Vec<_>>(),
    })))
}
