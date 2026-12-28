//! Eclipses of the Sun and the Moon, and bodies crossing the Sun as seen from the Earth,
//! the Moon or a planet.

use astro_calc_core::{Body, Contacts, Eclipse, EclipseChoice, EclipseSearch, Ephemeris, GeoPos, LocalMoment, LunarEclipse, SolarEclipse, SolarTransit, TransitSearch};
use axum::extract::State;
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::handlers::common::blocking;
use crate::handlers::{App, Q, Reply};
use crate::models::params::perspective_key;
use crate::reply::{Json, with_dates};

/// Events listed when neither a count nor an end is given.
const DEFAULT_EVENTS: u32 = 4;
/// Most events in one answer.
const MAX_EVENTS: u32 = 200;
/// Longest span of eclipses searched in one request, in days: a century.
const MAX_ECLIPSE_DAYS: f64 = 36_525.0;
/// Longest span of transits searched in one request, and how far ahead a search by number
/// looks, in days: five centuries. Transits of Venus come more than a century apart.
const MAX_TRANSIT_DAYS: f64 = 5.0 * 36_525.0;

fn moment_json(m: &LocalMoment) -> Value {
    json!({ "jd": m.jd, "alt": m.alt })
}

fn contacts_json(contacts: Contacts) -> Value {
    contacts.map_or(Value::Null, |(start, end)| json!({ "start_jd": start, "end_jd": end }))
}

fn solar_json(e: &SolarEclipse, eph: &Ephemeris, geo: Option<GeoPos>) -> Result<Value, ApiError> {
    let mut v = json!({
        "kind": "solar", "type": e.kind.key(), "central": e.central, "jd": e.greatest,
        "gamma": e.gamma, "magnitude": e.magnitude,
        "greatest_at": { "lat": e.place.lat, "lng": e.place.lng },
    });
    if let Some(geo) = geo {
        v["local"] = match e.seen_from(eph, geo)? {
            None => Value::Null,
            Some(local) => {
                let mut l = json!({
                    "type": local.kind.key(),
                    "magnitude": local.magnitude, "obscuration": local.obscuration,
                    "start": moment_json(&local.start), "greatest": moment_json(&local.greatest), "end": moment_json(&local.end),
                });
                if let Some((start, end)) = &local.central {
                    l["central_start"] = moment_json(start);
                    l["central_end"] = moment_json(end);
                }
                l
            }
        };
    }
    Ok(v)
}

fn lunar_json(e: &LunarEclipse, eph: &Ephemeris, geo: Option<GeoPos>) -> Result<Value, ApiError> {
    let mut v = json!({
        "kind": "lunar", "type": e.kind.key(), "jd": e.greatest,
        "gamma": e.gamma, "umbral_magnitude": e.umbral_magnitude, "penumbral_magnitude": e.penumbral_magnitude,
        "penumbral": contacts_json(e.penumbral), "partial": contacts_json(e.partial), "total": contacts_json(e.total),
    });
    if let Some(geo) = geo {
        let local = e.seen_from(eph, geo)?;
        v["local"] = json!({
            "visible": local.visible,
            "start": moment_json(&local.start), "greatest": moment_json(&local.greatest), "end": moment_json(&local.end),
        });
    }
    Ok(v)
}

/// `/eclipses`: the eclipses of the Sun and the Moon from a moment on.
///
/// `dt` or `jd` is where the search starts (now without either). It runs to `dt2`, `jd2` or
/// for `days` or `years`, or else until `num` eclipses are found (4 unless given; `next` is
/// the same), preceded by the last `before` (or `prev`) of them. `kind` is `solar`, `lunar`
/// or `all`, or `bodies` names the body eclipsed: `su`, `mo` or both. With a place (`loc`), each eclipse also says how it is
/// seen from there.
pub async fn eclipses(State(app): App, Q(q): Q) -> Reply {
    let jd = q.jd()?;
    let end = q.jd_end(jd)?;
    let geo = q.geo()?;
    let choice = match (q.kind.as_deref(), q.bodies.as_deref()) {
        (Some(kind), _) => EclipseChoice::parse(Some(kind)).map_err(ApiError::bad)?,
        (None, Some(_)) => eclipsed(&q.bodies(&[])?)?,
        (None, None) => EclipseChoice::All,
    };
    let before = usize::from(q.before.unwrap_or(0)).min(MAX_EVENTS as usize);
    let num = q.num.unwrap_or(DEFAULT_EVENTS).clamp(1, MAX_EVENTS) as usize;
    if let Some(end) = end
        && !(0.0..=MAX_ECLIPSE_DAYS).contains(&(end.value() - jd.value()))
    {
        return Err(ApiError::bad(format!("the search must end after it starts, and within {MAX_ECLIPSE_DAYS} days of it")));
    }
    let (start, stop) = (jd.value(), end.map(|e| e.value()));
    // A century holds some five hundred eclipses, each found by many positions.
    let list = blocking(move || -> Result<Vec<Value>, ApiError> {
        let search = EclipseSearch::new(&app.eph, choice);
        let mut found = search.previous(start, before)?;
        found.extend(match stop {
            Some(stop) => search.between(start, stop)?,
            None => search.next(start, num)?,
        });
        found.truncate(MAX_EVENTS as usize + before);
        found
            .iter()
            .map(|eclipse| match eclipse {
                Eclipse::Solar(e) => solar_json(e, &app.eph, geo),
                Eclipse::Lunar(e) => lunar_json(e, &app.eph, geo),
            })
            .collect()
    })
    .await??;
    let mut response = json!({ "kind": choice.key(), "count": list.len(), "eclipses": list });
    if let Some(geo) = geo {
        response["geo"] = json!({ "lat": geo.lat, "lng": geo.lng, "alt": geo.alt });
    }
    Ok(Json(with_dates(response, jd, start, stop)))
}

/// Which eclipses `bodies` asks for: the Sun's, the Moon's or both.
fn eclipsed(bodies: &[Body]) -> Result<EclipseChoice, ApiError> {
    if let Some(other) = bodies.iter().find(|b| !matches!(b, Body::Sun | Body::Moon)) {
        return Err(ApiError::bad(format!("only the Sun (su) and the Moon (mo) are eclipsed: for {other} crossing the Sun, see /solar-transits")));
    }
    Ok(match (bodies.contains(&Body::Sun), bodies.contains(&Body::Moon)) {
        (true, false) => EclipseChoice::Solar,
        (false, true) => EclipseChoice::Lunar,
        _ => EclipseChoice::All,
    })
}

fn transit_json(t: &SolarTransit) -> Value {
    json!({
        "key": t.body.to_string(), "kind": t.kind_key(), "type": t.type_key(), "jd": t.greatest,
        "separation": t.separation, "sun_radius": t.sun_radius, "body_radius": t.body_radius,
        "magnitude": t.magnitude(), "obscuration": t.obscuration(),
        "start_jd": t.outer.map(|c| c.0), "end_jd": t.outer.map(|c| c.1),
        "inner": contacts_json(t.inner),
    })
}

/// `/solar-transits`: bodies crossing the Sun's disc as seen from the centre of the Earth,
/// the Moon or a planet.
///
/// `ps` is where they are seen from: `geo` (the default), `seleno`, `hermeo`, `cythero`,
/// `areo`, `jovi` or `crono`. `bodies` are those looked for, of Mercury, Venus, the Earth,
/// the Moon, Mars, Jupiter and Saturn: without it, every planet that can come between that
/// place and the Sun. The search starts at `dt` or `jd` (now without either) and runs to
/// `dt2`, `jd2` or for `days` or `years`, or else until `num` are found (4 unless given).
///
/// A body that looks smaller than the Sun makes a `transit`, `full` or `grazing`; one that
/// looks larger, as the Earth does from the Moon, an `eclipse`, `total` or `partial`.
pub async fn solar_transits(State(app): App, Q(q): Q) -> Reply {
    let jd = q.jd()?;
    let end = q.jd_end(jd)?;
    let ps = q.perspective()?;
    let num = q.num.unwrap_or(DEFAULT_EVENTS).clamp(1, MAX_EVENTS) as usize;
    if let Some(end) = end
        && !(0.0..=MAX_TRANSIT_DAYS).contains(&(end.value() - jd.value()))
    {
        return Err(ApiError::bad(format!("the search must end after it starts, and within {MAX_TRANSIT_DAYS} days of it")));
    }
    let bodies = q.bodies(&[])?;
    let before = usize::from(q.before.unwrap_or(0)).min(MAX_EVENTS as usize);
    let (start, stop) = (jd.value(), end.map(|e| e.value()));
    let (bodies, list) = blocking(move || -> Result<(Vec<Body>, Vec<Value>), ApiError> {
        let search = TransitSearch::new(&app.eph, ps)
            .ok_or_else(|| ApiError::bad("transits are seen from the centre of the Earth, the Moon or a planet: ps=geo, seleno, hermeo, cythero, areo, jovi or crono"))?;
        // Unless named, the planets: the Earth and the Moon cross the Sun from Mars and beyond, but are asked for by name.
        let bodies = if bodies.is_empty() { search.bodies().into_iter().filter(|b| !matches!(b, Body::Earth | Body::Moon)).collect() } else { bodies };
        if let Some(body) = bodies.iter().find(|b| !search.can_cross(**b)) {
            let able = search.bodies().iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
            let able = if able.is_empty() { "nothing does".to_string() } else { format!("these can: {able}") };
            return Err(ApiError::bad(format!("{body} does not come between the Sun and this vantage point ({able})")));
        }
        let mut found = search.previous(&bodies, start, before, start - MAX_TRANSIT_DAYS)?;
        found.extend(match stop {
            Some(stop) => search.between(&bodies, start, stop)?,
            None => search.next(&bodies, start, num, start + MAX_TRANSIT_DAYS)?,
        });
        found.truncate(MAX_EVENTS as usize + before);
        Ok((bodies, found.iter().map(transit_json).collect()))
    })
    .await??;
    let response = json!({
        "ps": perspective_key(ps),
        "bodies": bodies.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "count": list.len(), "transits": list,
    });
    Ok(Json(with_dates(response, jd, start, stop)))
}
