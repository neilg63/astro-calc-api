//! Stations, phases of the Moon and lunar days.

use astro_calc_core::{Body, GeoPos, JdUt, Karana, Perspective, Tithi};
use axum::extract::State;
use serde_json::{Value, json};

use crate::handlers::common::longitude_ayanamsha;
use crate::handlers::json::station_json;
use crate::handlers::{App, Q, Reply};
use crate::reply::{Json, moment, with_dates};

/// `/stations`: each body's current speed and its stations: the next `num` (default 4), or
/// all those up to an end date, preceded by the last `before`.
pub async fn stations(State(app): App, Q(q): Q) -> Reply {
    let jd = q.jd()?;
    let bodies = q.bodies(&[Body::Mercury, Body::Venus, Body::Mars, Body::Jupiter, Body::Saturn, Body::Uranus, Body::Neptune, Body::Pluto])?;
    let (end, before, num) = (q.jd_end(jd)?, q.before.unwrap_or(0), q.num.unwrap_or(4).min(1_000) as usize);
    let mut list = Vec::with_capacity(bodies.len());
    for body in bodies {
        let set = match (end, &app.stations) {
            (Some(end), _) => app.eph.planetary_stations(body, jd, end.value() - jd.value(), before)?,
            (None, Some(table)) => table.station_set(&app.eph, body, jd, num, before)?,
            (None, None) => app.eph.next_stations(body, jd, num, before)?,
        };
        list.push(json!({
            "key": body.to_string(), "speed": set.speed, "retrograde": set.is_retrograde(),
            "stations": set.stations.iter().map(station_json).collect::<Vec<_>>(),
        }));
    }
    Ok(Json(with_dates(json!({ "bodies": list }), jd, jd.value(), end.map(JdUt::value))))
}

/// `/moon-phases`: the next `num` principal phases (default 4), or all those up to an end
/// date. Topocentric if the perspective is on the Earth's surface; geocentric otherwise.
///
/// Each has its time, `phase` (1 new moon, 2 first quarter, 3 full moon, 4 last quarter)
/// and `lng`, the Moon's ecliptic longitude at that moment from the same
/// perspective: tropical, or sidereal when an ayanamsha is named in `aya`.
pub async fn moon_phases(State(app): App, Q(q): Q) -> Reply {
    let jd = q.jd()?;
    let num = q.num.unwrap_or(4).clamp(1, 1_000) as usize;
    // Phases are about 7.4 days apart: this span always holds `num` of them.
    let end = q.jd_end(jd)?.unwrap_or_else(|| jd.add_days(num as f64 * 7.5 + 8.0));
    let topo = q.perspective()?.needs_location();
    let (ps, geo) = if topo { (Perspective::Topocentric, q.require_geo()?) } else { (Perspective::Geocentric, GeoPos::default()) };
    let mut phases = if topo { app.eph.moon_phases_topocentric(jd, end, geo)? } else { app.eph.moon_phases(jd, end)? };
    if q.jd_end(jd)?.is_none() {
        phases.truncate(num);
    }
    let (aya, ayanamsha) = longitude_ayanamsha(&app, &q, jd)?;
    let (elongation, speed) = app.eph.moon_elongation(jd)?.value;
    let mut list = Vec::with_capacity(phases.len());
    for p in &phases {
        let mut v = json!({ "jd": p.jd.value(), "phase": p.phase.num() });
        v["lng"] = json!(app.eph.calc_longitude(Body::Moon, p.jd, geo, ps, aya)?.value);
        list.push(v);
    }
    let response = json!({
        "ps": if topo { "topocentric" } else { "geocentric" },
        "sidereal": aya.is_some(), "ayanamsha": ayanamsha,
        "elongation": elongation, "elongation_speed": speed, "waxing": elongation < 180.0, "phases": list,
    });
    Ok(Json(with_dates(response, jd, jd.value(), q.jd_end(jd)?.map(JdUt::value))))
}

/// The number of the Moon phase in force at an elongation: 1 from the new moon, 2 from the
/// first quarter, 3 from the full moon, 4 from the last quarter.
fn phase_in_force(elongation: f64) -> u8 {
    (elongation.rem_euclid(360.0) / 90.0) as u8 + 1
}

/// How far into that phase an elongation is, in karanas (6° steps): 0 at the phase itself,
/// up to 14.
fn phase_offset(elongation: f64) -> u8 {
    ((elongation.rem_euclid(360.0) / Karana::SPAN).round() as u32 % 15) as u8
}

fn tithi_json(t: Tithi) -> Value {
    json!({
        "num": t.num(), "paksha": t.paksha().name().to_ascii_lowercase(), "day": t.day(),
        "phase": phase_in_force(t.start_angle()), "phase_offset": phase_offset(t.start_angle()),
    })
}

fn karana_json(k: Karana) -> Value {
    json!({
        "num": k.num(), "key": k.name().name().to_ascii_lowercase(), "tithi": k.tithi().num(), "half": if k.is_first_half() { 1 } else { 2 },
        "phase": phase_in_force(k.start_angle()), "phase_offset": phase_offset(k.start_angle()),
    })
}

/// A moment with the fields of what begins then.
fn begins(jd: JdUt, what: Value) -> Value {
    let mut v = moment(jd.value());
    for (key, value) in what.as_object().into_iter().flatten() {
        v[key] = value.clone();
    }
    v
}

/// `/tithis`: the lunar days of the Indian calendar, each with the moment it begins. The
/// list opens with the tithi in force at the date and runs for `num` tithis (default 30, a
/// lunar month), or up to an end date. With `karanas=1` it lists the sixty half tithis
/// instead. Always geocentric, so the times are the same everywhere. Each has `lng`, the
/// Moon's ecliptic longitude at the moment it begins: tropical, or sidereal when an
/// ayanamsha is named in `aya`, which changes nothing else; `phase`, the number of the Moon
/// phase in force as it begins (1 new moon to 4 last quarter); and `phase_offset`, how many
/// karanas into that phase it begins, 0 where it begins at the phase itself. `phases` lists the
/// phases within the span that fall at no boundary of the list, the quarters among tithis,
/// each with its time, `phase` and `lng`.
pub async fn tithis(State(app): App, Q(q): Q) -> Reply {
    let jd = q.jd()?;
    let halves = q.karanas == Some(true);
    let num = q.num.unwrap_or(30).clamp(1, 1_000) as usize;
    // The longest tithi is under 27 hours and the longest karana half that: the search opens
    // far enough back to catch the one in force, and by default runs far enough to hold `num`.
    let longest = if halves { 0.57 } else { 1.14 };
    let end = q.jd_end(jd)?;
    let (from, to) = (jd.add_days(-longest), end.unwrap_or_else(|| jd.add_days(num as f64 * longest)));
    let mut list: Vec<(f64, Value)> = if halves {
        app.eph.karanas(from, to)?.iter().map(|e| (e.jd.value(), begins(e.jd, karana_json(e.karana)))).collect()
    } else {
        app.eph.tithis(from, to)?.iter().map(|e| (e.jd.value(), begins(e.jd, tithi_json(e.tithi)))).collect()
    };
    let first = list.iter().rposition(|(start, _)| *start <= jd.value()).unwrap_or(0);
    list.drain(..first);
    // The listing runs to the end date, or to the end of the last tithi or karana listed.
    let mut until = to.value();
    if end.is_none() && list.len() > num {
        until = list[num].0;
        list.truncate(num);
    }
    let (aya, ayanamsha) = longitude_ayanamsha(&app, &q, jd)?;
    let moon = |at: f64| app.eph.calc_longitude(Body::Moon, at, GeoPos::default(), Perspective::Geocentric, aya).map(|lng| lng.value);
    for (start, item) in &mut list {
        item["lng"] = json!(moon(*start)?);
    }
    // The phases that no item of the list begins at.
    let mut between = Vec::new();
    if let Some((opens, _)) = list.first() {
        for p in app.eph.moon_phases(*opens, until)? {
            let at = p.jd.value();
            if list.iter().all(|(start, _)| (start - at).abs() > 1e-3) {
                between.push(json!({ "jd": at, "phase": p.phase.num(), "lng": moon(at)? }));
            }
        }
    }
    let (elongation, speed) = app.eph.moon_elongation(jd)?.value;
    let mut v = json!({
        "ps": "geocentric", "sidereal": aya.is_some(), "ayanamsha": ayanamsha,
        "elongation": elongation, "elongation_speed": speed,
        "tithi": tithi_json(Tithi::from_elongation(elongation)), "karana": karana_json(Karana::from_elongation(elongation)),
    });
    v[if halves { "karanas" } else { "tithis" }] = list.into_iter().map(|(_, item)| item).collect();
    v["phases"] = Value::Array(between);
    Ok(Json(with_dates(v, jd, jd.value(), end.map(JdUt::value))))
}
