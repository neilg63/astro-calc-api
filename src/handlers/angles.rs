//! The angles of a chart, its houses and the ayanamshas.

use astro_calc_core::{Ayanamsha, GauquelinSectors, HouseSystem};
use axum::extract::State;
use serde_json::{Value, json};

use crate::handlers::common::longitude_ayanamsha;
use crate::handlers::json::{angles_json, geo_json};
use crate::handlers::{App, Q, Reply};
use crate::models::params::HouseChoice;
use crate::reply::{Json, moment};

/// `/ascendant`: the chart angles of the moment and place as `points`, the ascendant first.
/// The separate `ascendant` field repeats `points.ascendant` and is deprecated: it is kept
/// for older clients.
pub async fn ascendant(Q(q): Q) -> Reply {
    let (jd, geo) = (q.jd()?, q.require_geo()?);
    let points = astro_calc_core::angles(jd, geo);
    Ok(Json(json!({ "date": moment(jd.value()), "geo": geo_json(geo), "ascendant": points.ascendant, "points": angles_json(&points) })))
}

/// `/angles`: ascendant, MC and the other chart angles.
pub async fn angles(Q(q): Q) -> Reply {
    let (jd, geo) = (q.jd()?, q.require_geo()?);
    Ok(Json(json!({ "date": moment(jd.value()), "geo": geo_json(geo), "angles": angles_json(&astro_calc_core::angles(jd, geo)) })))
}

/// `/houses`: angles and the cusps of each requested house system; `G` gives the 36 Gauquelin
/// sectors. Naming an ayanamsha in `aya` makes the cusps sidereal; the angles stay tropical,
/// as everywhere else.
pub async fn houses(State(app): App, Q(q): Q) -> Reply {
    let (jd, geo, choices) = (q.jd()?, q.require_geo()?, q.house_choices()?);
    let (aya, ayanamsha) = longitude_ayanamsha(&app, &q, jd)?;
    let offset = ayanamsha["value"].as_f64();
    let points = astro_calc_core::angles(jd, geo);
    let code = |s: HouseSystem| s.code().to_string();
    let sets: Vec<Value> = choices
        .iter()
        .map(|&choice| {
            // Whole-sign houses are signs of the zodiac itself: they follow it when it is sidereal.
            let (system, mut cusps, fallback, by_sign) = match choice {
                HouseChoice::System(system) => {
                    let h = astro_calc_core::houses(jd, geo, system);
                    (code(system), h.cusps.to_vec(), h.fallback, system == HouseSystem::WholeSign)
                }
                HouseChoice::Gauquelin => {
                    let g = astro_calc_core::gauquelin_sectors(jd, geo);
                    (GauquelinSectors::CODE.to_string(), g.cusps.to_vec(), g.fallback, false)
                }
            };
            if let Some(offset) = offset {
                sidereal_cusps(&mut cusps, by_sign, points.ascendant, offset);
            }
            json!({ "system": system, "cusps": cusps, "fallback": fallback.map(code) })
        })
        .collect();
    Ok(Json(json!({
        "date": moment(jd.value()), "geo": geo_json(geo), "sidereal": aya.is_some(), "ayanamsha": ayanamsha,
        "angles": angles_json(&points), "sets": sets,
    })))
}

/// Moves tropical cusps into the sidereal zodiac of an ayanamsha of `offset` degrees. Systems
/// that divide the sky only move back by the offset. Houses that are signs (`by_sign`) start
/// at the sidereal sign the ascendant is in.
fn sidereal_cusps(cusps: &mut [f64], by_sign: bool, ascendant: f64, offset: f64) {
    let first = ((ascendant - offset).rem_euclid(360.0) / 30.0).floor() * 30.0;
    for (i, cusp) in cusps.iter_mut().enumerate() {
        *cusp = if by_sign { (first + 30.0 * i as f64).rem_euclid(360.0) } else { (*cusp - offset).rem_euclid(360.0) };
    }
}

/// `/ayanamsha`: the requested ayanamshas (all by default).
pub async fn ayanamsha(State(app): App, Q(q): Q) -> Reply {
    let jd = q.jd()?;
    let mut ayas = q.ayanamshas()?;
    if ayas.is_empty() {
        ayas = Ayanamsha::ALL.into_iter().filter(|a| a.key().is_some()).collect();
    }
    let values = app.eph.ayanamshas(jd, &ayas)?;
    let list: Vec<Value> = ayas.iter().zip(values).map(|(a, v)| json!({ "key": a.key(), "value": v })).collect();
    Ok(Json(json!({ "date": moment(jd.value()), "ayanamshas": list })))
}
