//! Risings, settings and meridian transits, and points held from another moment.

use astro_calc_core::{Body, CoordSystem, GeoPos, JdUt, Perspective, RiseSetOptions, TransitEvent};
use axum::extract::State;
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::handlers::common::{SolarRef, blocking, longitude_ayanamsha};
use crate::handlers::json::{angles_json, ext_json, geo_json, ps_key, rise_set_json};
use crate::handlers::{App, Q, Reply};
use crate::models::params::Params;
use crate::state::AppState;
use crate::reply::{Json, moment, opt_moment, with_dates};

/// `/rise-set`: rise, set and meridian transits of each body for the local day.
pub async fn rise_set(State(app): App, Q(q): Q) -> Reply {
    let (jd, geo, opts) = (q.jd()?, q.require_geo()?, q.rise_set_options()?);
    let bodies = q.bodies(&[Body::Sun, Body::Moon])?;
    let mut list = Vec::with_capacity(bodies.len());
    for body in bodies {
        let d = app.eph.day_transits(body, jd, geo, opts)?;
        list.push(json!({
            "key": body.to_string(), "day_start": moment(d.day_start.value()),
            "prev_set": opt_moment(d.prev_set), "rise": opt_moment(d.rise), "mc": opt_moment(d.mc),
            "set": opt_moment(d.set), "ic": opt_moment(d.ic), "next_rise": opt_moment(d.next_rise),
            "min_alt": d.min_alt, "max_alt": d.max_alt,
        }));
    }
    Ok(Json(json!({ "date": moment(jd.value()), "geo": geo_json(geo), "options": rise_set_json(&opts), "bodies": list })))
}

/// `/solar-time`: time by the real Sun at a place, with the local day's rise, set and
/// meridian transits of the Sun and the Moon.
///
/// `solar_noon` is the Sun's upper meridian transit of the local mean day, whether or not it
/// is above the horizon then. `equation_of_time` is in minutes: apparent solar time less
/// mean solar time. `apparent_solar_time` and `mean_solar_time` are hours from 0 up to 24 at
/// the moment asked about; the first is 12 at solar noon. `bodies` has the Sun and the Moon,
/// each with the fields of `/rise-set`.
pub async fn solar_time(State(app): App, Q(q): Q) -> Reply {
    let (jd, geo, opts) = (q.jd()?, q.require_geo()?, q.rise_set_options()?);
    let day = app.eph.sun_moon_transits(jd, geo, opts)?;
    let transits = |d: astro_calc_core::DayTransits| {
        json!({
            "key": d.body.to_string(),
            "prev_set": opt_moment(d.prev_set), "rise": opt_moment(d.rise), "mc": opt_moment(d.mc),
            "set": opt_moment(d.set), "ic": opt_moment(d.ic), "next_rise": opt_moment(d.next_rise),
            "min_alt": d.min_alt, "max_alt": d.max_alt,
        })
    };
    Ok(Json(json!({
        "date": moment(jd.value()), "geo": geo_json(geo), "options": rise_set_json(&opts),
        "day_start": moment(day.day_start().value()),
        "solar_noon": moment(app.eph.solar_noon(jd, geo)?.value.value()),
        "equation_of_time": app.eph.equation_of_time(jd)?.value,
        "apparent_solar_time": app.eph.apparent_solar_time(jd, geo)?.value,
        "mean_solar_time": (jd.value() + 0.5 + geo.lng / 360.0).rem_euclid(1.0) * 24.0,
        "is_day_time": day.is_day_time(jd),
        "bodies": [transits(day.sun), transits(day.moon)],
    })))
}

/// `/delta-t`: ΔT at a moment, and the moment in both time scales.
///
/// `delta_t` is how many seconds Terrestrial Time is ahead of Universal Time. `date` is the
/// moment in Universal Time and `jd_tt` its Julian Day in Terrestrial Time, whichever of
/// the two `scale` says the request was written in. `basis` says what the value rests on:
/// `historical` (a model fitted to old records), `observed`, `forecast` (up to a century
/// past the last observed value, whose moment is `observed_until`) or `extrapolated`
/// (outside the supported range, `range_start` to `range_end`). A date given with
/// `scale=tt` must lie within that range.
pub async fn delta_t(State(app): App, Q(q): Q) -> Reply {
    let jd = q.jd()?;
    let model = app.eph.delta_t_model();
    Ok(Json(json!({
        "date": moment(jd.value()),
        "scale": q.time_scale()?.key(),
        "jd_tt": app.eph.terrestrial_time(jd).value(),
        "delta_t": app.eph.delta_t(jd),
        "basis": model.basis(jd).key(),
        "observed_until": moment(model.observed_until().value()),
        "range_start": moment(model.range().0.value()),
        "range_end": moment(model.range().1.value()),
    })))
}

/// The most steps to a day `/rise-set-events` may be asked for.
const MAX_DAY_STEPS: u32 = 1_440;

/// How far either side of the local day `/rise-set-events` reaches, in days.
const EVENTS_MARGIN: f64 = 0.5;

/// `/rise-set-events`: each body's path over the place as a run of events, from about 12
/// hours before the local day of the date to about 12 hours after it: 48 hours or so.
///
/// The events are the body's risings, settings and meridian transits (`rise`, `set`, `mc`,
/// `ic`). The run opens with the last of them at or before the start of that span and
/// closes with the first at or after its end, so every period between two events is whole.
/// Between them come steps, `num` to a day (default 120, one every 12 minutes), shared
/// among the periods by their lengths so that an event falls exactly on each of its times.
/// Where a body neither rises nor sets there are only `mc` and `ic`.
///
/// `interval` spaces the steps another way. `ghati` cuts each day from one rising to the
/// next into sixtieths, and `muhurta` cuts the time from rising to setting into fifteenths
/// and the time from setting to rising likewise; `num` (default 60 and 30) must then be a
/// multiple of that count, to cut each finer. The steps count from the rising (and the
/// setting), and the other events keep their places among them, each with how far through
/// that period it falls as its `progress`. A body that does not rise has neither: its
/// steps are `even`, as its own `interval` says.
///
/// Each item has the
/// time, `type` (the event, or `<event>_progress` for a step after it), `progress` (how far
/// through the period, 0 at the event), `alt` (the geometric altitude) and `azi` (the
/// azimuth from north through east), both as seen from the place, and `lng` and `lat`, the
/// geocentric ecliptic position: tropical, or sidereal when an ayanamsha is named in `aya`.
/// When the Sun and the Moon are both asked for, the Moon's items also have `phase` (1 from
/// the new moon to 4 from the last quarter) and `phase_minutes`, the minutes since that
/// phase began.
pub async fn rise_set_events(State(app): App, Q(q): Q) -> Reply {
    use crate::models::transit_events::{Interval, Kind, path};
    let (geo, opts) = (q.require_geo()?, q.rise_set_options()?);
    let (jd, solar_ref) = SolarRef::resolve(&app, &q, q.jd()?)?;
    let bodies = q.bodies(&[Body::Sun, Body::Moon])?;
    let interval = Interval::parse(q.interval.as_deref()).ok_or_else(|| ApiError::bad("unknown interval (use even, ghati or muhurta)"))?;
    let num = q.num.unwrap_or(interval.default_steps());
    if !(2..=MAX_DAY_STEPS).contains(&num) {
        return Err(ApiError::bad(format!("num must be from 2 to {MAX_DAY_STEPS}")));
    }
    if interval != Interval::Even && num % interval.default_steps() != 0 {
        return Err(ApiError::bad(format!("with interval={} num must be a multiple of {}", interval.key(), interval.default_steps())));
    }
    // The day is the local mean day, or with `ref` the one from that solar noon or midnight.
    let day_start = if solar_ref.is_some() { jd.value() } else { astro_calc_core::local_day_start(jd.value(), geo.lng) };
    let (from, to) = (day_start - EVENTS_MARGIN, day_start + 1.0 + EVENTS_MARGIN);
    let (aya, ayanamsha) = longitude_ayanamsha(&app, &q, jd)?;
    // The Moon's phases, from the one in force before any step to the end: only with the Sun.
    let phases = if bodies.contains(&Body::Sun) && bodies.contains(&Body::Moon) { app.eph.moon_phases(from - 10.0, to + 1.5)? } else { Vec::new() };
    let worker = app.clone();
    let list = blocking(move || -> Result<Vec<Value>, ApiError> {
        let mut list = Vec::with_capacity(bodies.len());
        for body in bodies {
            // Every event from well before the span to well after it: far enough to hold
            // the rising before the span and the one after it.
            let (first, last) = (from - 1.25, to + 1.25);
            let mut found = Vec::new();
            for (kind, event) in [(Kind::Mc, TransitEvent::Mc), (Kind::Set, TransitEvent::Set), (Kind::Ic, TransitEvent::Ic), (Kind::Rise, TransitEvent::Rise)] {
                let mut after = first;
                while let Some(at) = worker.eph.next_transit(body, after, geo, event, opts, last - after)?.value.map(JdUt::value) {
                    if at > last {
                        break;
                    }
                    found.push((kind, at));
                    // The same event is not due again for hours.
                    after = at + 0.05;
                }
            }
            found.sort_by(|a, b| a.1.total_cmp(&b.1));
            // A body that does not rise here has no ghatis or muhurtas: its steps are even.
            let (mut used, mut steps) = (interval, path(&found, interval, from, to, num as usize));
            if steps.is_empty() && interval != Interval::Even {
                (used, steps) = (Interval::Even, path(&found, Interval::Even, from, to, Interval::Even.default_steps() as usize));
            }
            let mut events = Vec::with_capacity(steps.len());
            for step in steps {
                let pos = worker.eph.calc_positions(&[body], step.jd, geo, CoordSystem::Horizontal, Perspective::Topocentric)?;
                let pos = pos.first().ok_or_else(|| ApiError::bad(format!("{body} has no place in the sky from here")))?;
                let zodiac = worker.eph.calc_positions(&[body], step.jd, GeoPos::default(), CoordSystem::Ecliptic, Perspective::Geocentric)?;
                let lat = zodiac.first().map(|p| p.lat);
                let lng = worker.eph.calc_longitude(body, step.jd, GeoPos::default(), Perspective::Geocentric, aya)?.value;
                let mut item = json!({
                    "jd": step.jd, "type": if step.event { step.kind.key() } else { step.kind.step_key() }, "progress": step.progress,
                    // The core counts azimuth from the south westwards.
                    "alt": pos.lat, "azi": (pos.lng + 180.0).rem_euclid(360.0), "lng": lng, "lat": lat,
                });
                if body == Body::Moon {
                    if let Some(latest) = phases.iter().rfind(|p| p.jd.value() <= step.jd) {
                        item["phase"] = json!(latest.phase.num());
                        item["phase_minutes"] = json!(((step.jd - latest.jd.value()) * 1440.0 * 100.0).round() / 100.0);
                    }
                }
                events.push(item);
            }
            list.push(json!({ "key": body.to_string(), "interval": used.key(), "events": events }));
        }
        Ok(list)
    })
    .await??;
    let mut response = json!({
        "geo": geo_json(geo), "options": rise_set_json(&opts), "sidereal": aya.is_some(), "ayanamsha": ayanamsha,
        "day_start": moment(day_start), "interval": interval.key(), "num": num, "bodies": list,
    });
    if let Some(solar_ref) = &solar_ref {
        solar_ref.describe(&mut response);
    }
    Ok(Json(with_dates(response, jd, from, Some(to))))
}

/// Most local days (bodies × days) one `/rise-sets` request may ask for.
const MAX_DAYS: f64 = 20_000.0;

/// `/rise-sets`: rise, upper transit, set and lower transit of each body, with its lowest
/// and highest altitude, for each local day from `pdays` days before the date (default 1) up
/// to `days` days after it (default 8, exclusive): nine days by default. Times are Julian
/// Days (UT); altitudes are degrees.
///
/// With `ref=mc` or `ref=ic` the days are solar days: each runs from one solar noon or
/// midnight at the place to the next, counted from the last one at or before the date.
pub async fn rise_sets(State(app): App, Q(q): Q) -> Reply {
    let (geo, opts) = (q.require_geo()?, q.rise_set_options()?);
    let (jd, solar_ref) = SolarRef::resolve(&app, &q, q.jd()?)?;
    let bodies = q.bodies(&[Body::Sun, Body::Moon, Body::Mercury, Body::Venus, Body::Mars, Body::Jupiter, Body::Saturn])?;
    let whole = |name: &str, v: Option<f64>, default: f64| match v.unwrap_or(default) {
        n if n.is_finite() && n >= 0.0 && n.fract() == 0.0 => Ok(n),
        n => Err(ApiError::bad(format!("{name} must be a whole number of days, not {n}"))),
    };
    let (days, pdays) = (whole("days", q.days, 8.0)?, whole("pdays", q.pdays, 1.0)?);
    if days + pdays == 0.0 {
        return Err(ApiError::bad("days and pdays are both 0: there are no days to show"));
    }
    if (days + pdays) * bodies.len() as f64 > MAX_DAYS {
        return Err(ApiError::bad(format!("too many days; the limit is {MAX_DAYS} (bodies × days) per request")));
    }
    let (first, n) = (-pdays as i64, (days + pdays) as i64);
    // With `ref`, each day runs from one solar noon or midnight to the next.
    let solar_days = solar_ref.as_ref().map(|r| r.day_bounds(&app, pdays as usize, n as usize).map(|bounds| (bounds, r.is_noon()))).transpose()?;
    let span = match &solar_days {
        Some((bounds, _)) => (bounds[0], bounds[bounds.len() - 1]),
        None => (jd.value() - pdays, jd.value() + days),
    };
    // Each day is several root searches: keep a long span off the async threads.
    let worker = app.clone();
    let list = blocking(move || -> Result<Vec<Value>, ApiError> {
        let mut list = Vec::with_capacity(bodies.len());
        for body in bodies {
            let mut items = Vec::with_capacity(n as usize);
            match &solar_days {
                Some((bounds, noon)) => {
                    for start in &bounds[..n as usize] {
                        items.push(solar_day_json(&worker, body, *start, *noon, geo, opts)?);
                    }
                }
                None => {
                    for i in first..first + n {
                        let d = worker.eph.day_transits(body, jd.add_days(i as f64), geo, opts)?;
                        let t = |e: Option<JdUt>| e.map(JdUt::value);
                        items.push(json!({
                            "day_start": d.day_start.value(), "rise": t(d.rise), "mc": t(d.mc), "set": t(d.set), "ic": t(d.ic),
                            "alt_min": d.min_alt, "alt_max": d.max_alt,
                        }));
                    }
                }
            }
            list.push(json!({ "key": body.to_string(), "days": items }));
        }
        Ok(list)
    })
    .await??;
    let mut response = json!({ "geo": geo_json(geo), "days": days, "pdays": pdays, "options": rise_set_json(&opts), "bodies": list });
    if let Some(solar_ref) = &solar_ref {
        solar_ref.describe(&mut response);
    }
    Ok(Json(with_dates(response, jd, span.0, Some(span.1))))
}

/// One day of `/rise-sets` that begins at a solar noon or midnight, not at local mean
/// midnight: the first of each event after `start`. For the Sun, the event the day begins
/// at is `start` itself.
fn solar_day_json(app: &AppState, body: Body, start: f64, noon: bool, geo: GeoPos, opts: RiseSetOptions) -> Result<Value, ApiError> {
    let next = |event: TransitEvent| -> Result<Option<f64>, ApiError> {
        let at_start = body == Body::Sun && event == if noon { TransitEvent::Mc } else { TransitEvent::Ic };
        if at_start {
            return Ok(Some(start));
        }
        Ok(app.eph.next_transit(body, start, geo, event, opts, 2.0)?.value.map(JdUt::value))
    };
    let (rise, mc, set, ic) = (next(TransitEvent::Rise)?, next(TransitEvent::Mc)?, next(TransitEvent::Set)?, next(TransitEvent::Ic)?);
    let alt = |at: Option<f64>| at.map(|t| app.eph.altitude(body, t, geo).map(|a| a.value)).transpose();
    Ok(json!({ "day_start": start, "rise": rise, "mc": mc, "set": set, "ic": ic, "alt_min": alt(ic)?, "alt_max": alt(mc)? }))
}

/// The bodies transposed by default: the Sun, the Moon and the five classical planets.
const TRANSPOSED_BODIES: [Body; 7] = [Body::Sun, Body::Moon, Body::Mercury, Body::Venus, Body::Mars, Body::Jupiter, Body::Saturn];

/// What the two transposed endpoints share: the target moment and place, the historic
/// moment and how it is seen, and the opening fields of the response.
struct Transposed {
    jd: JdUt,
    geo: GeoPos,
    h_jd: JdUt,
    h_geo: Option<GeoPos>,
    ps: Perspective,
    bodies: Vec<Body>,
}

impl Transposed {
    fn new(q: &Params) -> Result<Self, ApiError> {
        let (ps, h_geo) = q.historic_view()?;
        Ok(Self { jd: q.jd()?, geo: q.require_geo()?, h_jd: q.historic_jd()?, h_geo, ps, bodies: q.bodies(&TRANSPOSED_BODIES)? })
    }

    /// `date`, `geo`, `historic_date`, `historic_geo` and `ps`, and in topocentric mode the
    /// chart angles of both moments as `points` and `historic_points`.
    fn head(&self) -> Value {
        let mut v = json!({
            "date": moment(self.jd.value()), "geo": geo_json(self.geo),
            "historic_date": moment(self.h_jd.value()), "historic_geo": self.h_geo.map(geo_json), "ps": ps_key(self.ps),
        });
        if let Some(h_geo) = self.h_geo {
            v["points"] = angles_json(&astro_calc_core::angles(self.jd, self.geo));
            v["historic_points"] = angles_json(&astro_calc_core::angles(self.h_jd, h_geo));
        }
        v
    }
}

/// `/transposed-positions`: where each body stood at the historic moment (`h_dt` or `h_jd`,
/// seen from `h_loc` if given, else from the centre of the Earth), held at that ecliptic
/// longitude and latitude and placed in the sky of the date and place asked about, in all
/// three coordinate systems. Each body is keyed `tp:` and its source, as `tp:su`.
pub async fn transposed_positions(State(app): App, Q(q): Q) -> Reply {
    let t = Transposed::new(&q)?;
    let list: Vec<Value> = app
        .eph
        .calc_transposed_positions(&t.bodies, t.jd, t.h_jd, t.geo, t.h_geo.unwrap_or_default(), t.ps)?
        .iter()
        .map(|p| {
            let mut v = ext_json(p, None);
            v["source"] = json!(p.body.source().map(|source| source.to_string()));
            v
        })
        .collect();
    let mut v = t.head();
    v["bodies"] = json!(list);
    Ok(Json(v))
}

/// `/transposed-transits`: the same fixed points as `/transposed-positions`, with the rise,
/// upper transit, set and lower transit of each and its lowest and highest altitude, for
/// each local day as in `/rise-sets`. `days` defaults to 1 and `pdays` to 0.
///
/// A fixed point has no disc and no parallax, so of the rise/set options only the horizon,
/// refraction, dip and `nolat` apply. `ref` makes the days solar days, as in `/rise-sets`.
pub async fn transposed_transits(State(app): App, Q(q): Q) -> Reply {
    let (mut t, opts) = (Transposed::new(&q)?, q.rise_set_options()?);
    let solar_ref = SolarRef::find(&app, &q, t.jd)?;
    if let Some(solar_ref) = &solar_ref {
        t.jd = solar_ref.jd;
    }
    let whole = |name: &str, v: Option<f64>, default: f64| match v.unwrap_or(default) {
        n if n.is_finite() && n >= 0.0 && n.fract() == 0.0 => Ok(n),
        n => Err(ApiError::bad(format!("{name} must be a whole number of days, not {n}"))),
    };
    let (days, pdays) = (whole("days", q.days, 1.0)?, whole("pdays", q.pdays, 0.0)?);
    if days + pdays == 0.0 {
        return Err(ApiError::bad("days and pdays are both 0: there are no days to show"));
    }
    if (days + pdays) * t.bodies.len() as f64 > MAX_DAYS {
        return Err(ApiError::bad(format!("too many days; the limit is {MAX_DAYS} (bodies × days) per request")));
    }
    let positions = app.eph.transposed_sources(&t.bodies, t.h_jd, t.h_geo)?;
    let horizon = opts.point_altitude(t.geo.alt);
    // Where each day begins: local mean midnight, or with `ref` a solar noon or midnight.
    let starts: Vec<f64> = match &solar_ref {
        Some(solar_ref) => solar_ref.day_bounds(&app, pdays as usize, (days + pdays) as usize)?[..(days + pdays) as usize].to_vec(),
        None => {
            let first = astro_calc_core::local_day_start(t.jd.value(), t.geo.lng) - pdays;
            (0..(days + pdays) as u32).map(|day| first + f64::from(day)).collect()
        }
    };
    let list: Vec<Value> = positions
        .iter()
        .map(|pos| {
            let pos = astro_calc_core::BodyPos { lat: if opts.ignore_latitude { 0.0 } else { pos.lat }, ..*pos };
            let items: Vec<Value> = starts
                .iter()
                .map(|start| astro_calc_core::transposed_point_transits(&pos, *start, t.geo, horizon))
                .collect::<Vec<_>>()
                .iter()
                .map(|d| {
                    let time = |e: Option<JdUt>| e.map(JdUt::value);
                    json!({
                        "day_start": d.start.value(), "rise": time(d.rise), "mc": d.mc.value(), "set": time(d.set), "ic": d.ic.value(),
                        "alt_min": d.min_alt, "alt_max": d.max_alt,
                    })
                })
                .collect();
            json!({ "key": Body::transposed(pos.body).to_string(), "source": pos.body.to_string(), "lng": pos.lng, "lat": pos.lat, "days": items })
        })
        .collect();
    let mut v = t.head();
    v["days"] = json!(days);
    v["pdays"] = json!(pdays);
    v["horizon_alt"] = json!(horizon);
    v["bodies"] = json!(list);
    if let Some(solar_ref) = &solar_ref {
        solar_ref.describe(&mut v);
    }
    Ok(Json(v))
}
