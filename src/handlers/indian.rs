//! Nakshatras, dashas, the Indian day and the points derived from it.

use astro_calc_core::{Ayanamsha, Body, JdUt, Perspective, to_sidereal};
use axum::extract::State;
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::handlers::common::blocking;
use crate::handlers::json::{geo_json, rise_set_json};
use crate::handlers::{App, Q, Reply};
use crate::models::nakshatra::Nakshatra;
use crate::models::params::perspective_key;
use crate::reply::{Json, moment, with_dates};

/// How far either side of a date a body's entry into its nakshatra and its exit are looked
/// for, in days: forty years, longer than Pluto ever spends in one.
const STAY_SEARCH_DAYS: f64 = 14_610.0;

/// The most nakshatras `/nakshatras` lists for one body.
const MAX_NAKSHATRAS: usize = 2_000;

/// `/nakshatras`: the nakshatras a body passes through, each with the moment it enters,
/// `start_jd`. The Moon unless `bodies` names others. Each list opens with the nakshatra in
/// force at the date and runs for `num` of them (default 27, once round for the Moon), or up
/// to an end date. Geocentric; the ayanamsha is the first in `aya`, True Citra if none is given.
pub async fn nakshatras(State(app): App, Q(q): Q) -> Reply {
    let jd = q.jd()?;
    let bodies = q.body_list(Perspective::Geocentric, &[Body::Moon])?;
    if bodies.contains(&Body::Ascendant) {
        return Err(ApiError::bad("the ascendant has no listing: it passes through every nakshatra each day"));
    }
    let aya = q.ayanamshas()?.first().copied().unwrap_or(Ayanamsha::TrueCitra);
    let end = q.jd_end(jd)?;
    if end.is_some_and(|e| e.value() < jd.value()) {
        return Err(ApiError::bad("the end date is before the start"));
    }
    // After the one in force: `num - 1` more within the search span, or all up to the end date.
    let (more, max_days) = match end {
        Some(e) => (MAX_NAKSHATRAS - 1, e.value() - jd.value()),
        None => (q.num.unwrap_or(27).clamp(1, MAX_NAKSHATRAS as u32) as usize - 1, STAY_SEARCH_DAYS),
    };
    let span = crate::models::nakshatra::SPAN;
    // A slow planet's passage is a search over years: keep it off the async threads.
    let worker = app.clone();
    let list = blocking(move || -> Result<Vec<Value>, ApiError> {
        let mut list = Vec::with_capacity(bodies.len());
        for body in bodies {
            let stay = worker.eph.longitude_stay(body, jd, span, Some(aya), STAY_SEARCH_DAYS)?;
            let item = |index: u32, start: Option<f64>, direct: Option<bool>| {
                let mut v = Nakshatra::from_index(index).summary_json();
                v["start_jd"] = json!(start);
                v["direct"] = json!(direct);
                v
            };
            let mut items = vec![item(stay.division, stay.entered.map(|c| c.jd.value()), stay.entered.map(|c| c.direct))];
            let crossings = worker.eph.next_longitude_crossings(body, jd, more, span, Some(aya), max_days)?;
            items.extend(crossings.iter().map(|c| item(c.into, Some(c.jd.value()), Some(c.direct))));
            list.push(json!({ "key": body.to_string(), "items": items }));
        }
        Ok(list)
    })
    .await??;
    let response = json!({
        "ps": "geocentric",
        "ayanamsha": { "key": aya.key(), "value": app.eph.ayanamsha(jd, aya)? },
        "span": span, "bodies": list,
    });
    Ok(Json(with_dates(response, jd, jd.value(), end.map(JdUt::value))))
}

/// `/nakshatra`: the lunar mansion of the Moon (the birth star, at a birth), or of each body
/// in `bodies`: one of 27 divisions of 13°20′ of the sidereal zodiac, with its pada and lord.
/// Geocentric. The ayanamsha is the first one in `aya`, True Citra if none is given. The
/// ascendant (`as`) may be listed when a place is given. Each body but the ascendant also
/// has the moments it came into the nakshatra and leaves it, `start_jd` and `end_jd`.
pub async fn nakshatra(State(app): App, Q(q): Q) -> Reply {
    let jd = q.jd()?;
    let place = q.geo()?;
    let bodies = q.body_list(Perspective::Geocentric, &[Body::Moon])?;
    let aya = q.ayanamshas()?.first().copied().unwrap_or(Ayanamsha::TrueCitra);
    let list = app.eph.calc_longitudes(&bodies, jd, place.unwrap_or_default(), Perspective::Geocentric, Some(aya))?;
    // A slow planet's stay is a search over years: keep it off the async threads.
    let worker = app.clone();
    let items = blocking(move || -> Result<Vec<Value>, ApiError> {
        let mut items = Vec::with_capacity(list.len());
        for l in &list {
            let mut v = json!({ "key": l.body.to_string(), "lng": l.lng });
            for (field, value) in Nakshatra::from_sidereal(l.lng).json().as_object().into_iter().flatten() {
                v[field] = value.clone();
            }
            // The ascendant goes round the whole zodiac in a day: it has no stay worth timing.
            if l.body != Body::Ascendant {
                let stay = worker.eph.longitude_stay(l.body, jd, crate::models::nakshatra::SPAN, Some(aya), STAY_SEARCH_DAYS)?;
                v["start_jd"] = json!(stay.entered.map(|c| c.jd.value()));
                v["end_jd"] = json!(stay.left.map(|c| c.jd.value()));
            }
            items.push(v);
        }
        Ok(items)
    })
    .await??;
    Ok(Json(json!({
        "date": moment(jd.value()), "geo": place.map(geo_json), "ps": "geocentric",
        "ayanamsha": { "key": aya.key(), "value": app.eph.ayanamsha(jd, aya)? },
        "span": crate::models::nakshatra::SPAN, "bodies": items,
    })))
}

/// `/dasha`: the planetary periods counted from a seed point's nakshatra. `seed` is a body key
/// (the Moon unless given; the ascendant needs a place), `system` one of those `/dasha/systems`
/// lists (Vimshottari unless given). `years` rescales the cycle from the system's own span,
/// `year_length` sets the days in a year, and `depth` (1 to 3) is how many levels come back:
/// the system's lords and years are in the response, so a client can divide further itself.
/// `at` adds the period in force on each level at that moment. Geocentric and sidereal: the
/// ayanamsha is the first one in `aya`, True Citra if none is given.
pub async fn dasha(State(app): App, Q(q): Q) -> Reply {
    use crate::models::dasha::{Cycle, LEVELS, MAX_DEPTH, System, YEAR_LENGTH, YEARS_RANGE};
    let jd = q.jd()?;
    let place = q.geo()?;
    let seed_key = q.seed.as_deref().map(str::trim).filter(|t| !t.is_empty()).unwrap_or("mo");
    let body = *astro_calc_core::parse_body_list(seed_key).map_err(|e| ApiError::bad(e.to_string()))?.first().ok_or_else(|| ApiError::bad("no seed"))?;
    if body == Body::Ascendant && place.is_none() {
        return Err(ApiError::bad("the ascendant needs a location: loc=lat,lng or lat and lng"));
    }
    let system_key = q.system.as_deref().map(str::trim).filter(|t| !t.is_empty()).unwrap_or("vimshottari");
    let system = System::find(system_key).ok_or_else(|| ApiError::bad(format!("unknown dasha system: {system_key}")))?;
    let years = q.years.unwrap_or_else(|| system.base_years());
    if !(YEARS_RANGE.0..=YEARS_RANGE.1).contains(&years) {
        return Err(ApiError::bad(format!("years must be from {} to {}", YEARS_RANGE.0, YEARS_RANGE.1)));
    }
    let year_length = q.year_length.unwrap_or(YEAR_LENGTH);
    if !(300.0..=400.0).contains(&year_length) {
        return Err(ApiError::bad("year_length must be from 300 to 400 days"));
    }
    let depth = q.depth.unwrap_or(1);
    if !(1..=MAX_DEPTH).contains(&depth) {
        return Err(ApiError::bad(format!("depth must be from 1 to {MAX_DEPTH}")));
    }
    let at = q.at_jd()?;
    let aya = q.ayanamshas()?.first().copied().unwrap_or(Ayanamsha::TrueCitra);
    let lng = app
        .eph
        .calc_longitudes(&[body], jd, place.unwrap_or_default(), Perspective::Geocentric, Some(aya))?
        .first()
        .map(|l| l.lng)
        .ok_or_else(|| ApiError::bad(format!("no longitude for {seed_key}")))?;
    let seed = system.seed(lng);
    let cycle = Cycle::new(system, seed, jd.value(), years, year_length);
    let periods = cycle.periods();
    let key = body.to_string();
    let mut definition = system.json();
    definition["years"] = json!(years);
    definition["scale"] = json!(years / system.base_years());
    definition["year_length"] = json!(year_length);
    let mut response = json!({
        "date": moment(jd.value()), "geo": place.map(geo_json), "ps": "geocentric",
        "ayanamsha": { "key": aya.key(), "value": app.eph.ayanamsha(jd, aya)? },
        "seed": {
            "key": key,
            "lng": lng, "nakshatra": seed.nakshatra, "scheme": system.scheme(), "fraction": seed.fraction,
        },
        "system": definition,
        "balance_years": (periods[0].end - jd.value()) / year_length,
        "start_jd": cycle.start(), "end_jd": cycle.end(),
        "periods": periods.iter().map(|p| cycle.period_json(*p, depth)).collect::<Vec<_>>(),
    });
    if let Some(at) = at {
        response["at"] = moment(at.value());
        response["active"] = cycle
            .active(at.value())
            .iter()
            .zip(1..=LEVELS)
            .map(|(p, level)| json!({ "level": level, "key": cycle.key(*p), "start_jd": p.start, "end_jd": p.end }))
            .collect();
    }
    Ok(Json(response))
}

/// `/dasha/systems`: the dasha systems, each with its lords and years in order, and the
/// points a cycle may be counted from.
pub async fn dasha_systems() -> Reply {
    use crate::models::dasha::{SEEDS, SYSTEMS, System};
    Ok(Json(json!({
        "systems": SYSTEMS.iter().map(System::json).collect::<Vec<_>>(),
        "seeds": SEEDS,
    })))
}

/// `/indian-day`: the sunrise-to-sunrise day containing the date, and its time units.
pub async fn indian_day(State(app): App, Q(q): Q) -> Reply {
    let (jd, geo, opts) = (q.jd()?, q.require_geo()?, q.rise_set_options()?);
    let d = app.eph.indian_day(jd, geo, opts)?;
    Ok(Json(json!({
        "date": moment(jd.value()), "geo": geo_json(geo), "options": rise_set_json(&opts),
        "rise": moment(d.rise_jd), "set": moment(d.set_jd), "next_rise": moment(d.next_rise_jd),
        "kind": format!("{:?}", d.kind), "is_day_time": d.is_day_time(),
        "day_length": d.day_length(), "daylight_length": d.daylight_length(), "night_length": d.night_length(),
        "progress": d.progress(), "muhurta": d.muhurta(), "ghati": d.ghati(), "vighati": d.vighati(), "lipta": d.lipta(),
        "half_day_muhurta": d.half_day_muhurta(), "weekday": crate::models::sphuta::weekday(d.rise_jd, geo.solar_offset_secs()).value(),
        "display": d.to_ghati_string(),
    })))
}

/// `/sphutas`: the upagrahas, special lagnas and sphuṭas of a moment at a place, as
/// sidereal longitudes.
pub async fn sphutas(State(app): App, Q(q): Q) -> Reply {
    use crate::models::sphuta::{AstroPoint, Sources, UPAGRAHAS, part_lords};
    use astro_calc_core::Yoga;
    let (jd, geo, opts) = (q.jd()?, q.require_geo()?, q.rise_set_options()?);
    let aya = q.ayanamshas()?.first().copied().unwrap_or(Ayanamsha::TrueCitra);
    let ps = q.perspective()?;
    if !matches!(ps, Perspective::Geocentric | Perspective::Topocentric) {
        return Err(ApiError::bad("sphutas need an observer on the Earth: ps=geo or ps=topo"));
    }
    let eph = &app.eph;
    let day = eph.indian_day(jd, geo, opts)?;
    let is_day = day.is_day_time();
    let weekday = crate::models::sphuta::weekday(day.rise_jd, geo.solar_offset_secs());
    // The eighths divide the daylight or the night, whichever the moment falls in.
    let (start, length) = if is_day { (day.rise_jd, day.daylight_length()) } else { (day.set_jd, day.night_length()) };
    let sidereal_ascendant = |t: f64| -> Result<f64, ApiError> { Ok(to_sidereal(astro_calc_core::ascendant(t, geo), eph.ayanamsha(t, aya)?)) };
    let mut upagrahas = Vec::with_capacity(UPAGRAHAS.len());
    let mut gulika = 0.0;
    for u in UPAGRAHAS {
        let t = start + u.fraction(weekday, is_day) * length;
        let lng = sidereal_ascendant(t)?;
        if u.key == "gulika" {
            gulika = lng;
        }
        upagrahas.push(json!({ "key": u.key, "lord": u.lord, "part": u.part(weekday, is_day) + 1, "date": moment(t), "lng": lng }));
    }
    let bodies = [Body::Sun, Body::Moon, Body::Mars, Body::Venus, Body::Jupiter, Body::TrueNode];
    let lngs = eph.calc_longitudes(&bodies, jd, geo, ps, Some(aya))?;
    let [sun, moon, mars, venus, jupiter, rahu] = [0, 1, 2, 3, 4, 5].map(|i| lngs[i].lng);
    let sun_at_sunrise = eph.calc_longitude(Body::Sun, day.rise_jd, geo, ps, Some(aya))?.value;
    // The core library's yoga is geocentric; seen from the place, the sum is made here.
    let yoga_sum = if ps == Perspective::Geocentric { eph.yoga_sum(jd, aya)?.value.0 } else { (sun + moon).rem_euclid(360.0) };
    let ascendant = sidereal_ascendant(jd.value())?;
    let sources = Sources { ascendant, sun, moon, mars, venus, jupiter, rahu, gulika, yoga_sum, sun_at_sunrise, progress: day.progress() };
    let list = |points: Vec<AstroPoint>| -> Vec<Value> {
        points
            .into_iter()
            .map(|p| {
                let mut v = json!({ "key": p.key, "lng": p.lng });
                if let Some(lord) = p.lord {
                    let nakshatra = Nakshatra::from_sidereal(p.lng);
                    v["nakshatra"] = nakshatra.summary_json();
                    v["lord"] = json!(lord);
                }
                v
            })
            .collect()
    };
    Ok(Json(json!({
        "date": moment(jd.value()), "geo": geo_json(geo), "ps": perspective_key(ps), "options": rise_set_json(&opts),
        "ayanamsha": { "key": aya.key(), "value": eph.ayanamsha(jd, aya)? },
        "day": {
            "rise": moment(day.rise_jd), "set": moment(day.set_jd), "next_rise": moment(day.next_rise_jd),
            "kind": format!("{:?}", day.kind), "is_day_time": is_day, "weekday": weekday.value(), "progress": day.progress(),
            "part_length": length / 8.0, "part_lords": part_lords(weekday, is_day),
        },
        "sources": {
            "as": ascendant, "su": sun, "mo": moon, "ma": mars, "ve": venus, "ju": jupiter, "ra": rahu,
            "sun_at_sunrise": sun_at_sunrise,
        },
        "yoga": { "num": Yoga::from_sum(yoga_sum).num(), "sum": yoga_sum, "fraction": Yoga::fraction(yoga_sum) },
        "upagrahas": upagrahas, "lagnas": list(sources.lagnas()), "sphutas": list(sources.sphutas()),
        "santana_tithi": sources.santana_tithi(),
    })))
}
