//! Positions over a series of times.

use astro_calc_core::{Body, Perspective};
use axum::extract::State;
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::handlers::common::{Combined, SolarRef, ayanamsha_values, blocking, ps_label, seen_from};
use crate::handlers::json::{angles_json, body_json, cs_key, geo_json, keyless};
use crate::handlers::{App, Q, Reply};
use crate::models::motion::{self, Motion, PhenoTrack};
use crate::reply::{Json, with_dates};

/// Most samples (bodies × times) one timeline request may ask for.
const MAX_SAMPLES: f64 = 200_000.0;

/// `/timeline`: several bodies over a series of times from the date.
///
/// Positions are sampled `pd` times a day over the span, which is given in `days` or in
/// `years`, which is shorthand for that many years of 365.24219 days rounded up to a whole
/// day. Every sample has the same fields whichever is used.
///
/// With `ref=mc` or `ref=ic` the series counts from the last solar noon or solar midnight at
/// or before the date, at the place given, and that moment is the `date` of the answer. The
/// answer is then the same for every moment of one solar day; `next_ref_date` is when it
/// changes.
pub async fn timeline(State(app): App, Q(mut q): Q) -> Reply {
    let combined = Combined::take(&mut q)?;
    let (jd, solar_ref) = SolarRef::resolve(&app, &q, q.jd()?)?;
    let (cs, ps, geo) = q.view()?;
    let mut bodies = q.body_list(ps, &Body::DEFAULT_BODIES)?;
    if let Some(combined) = &combined {
        bodies = combined.bodies(&q, bodies, &Body::DEFAULT_BODIES)?;
    }
    let views = combined.as_ref().map_or(vec![ps], |c| c.views.clone());
    if q.all_systems() {
        return Err(ApiError::bad("cs=all is not available for /timeline; ask for one coordinate system"));
    }
    let per = q.pd.unwrap_or(1.0);
    if !(per.is_finite() && per > 0.0) {
        return Err(ApiError::bad("pd must be positive"));
    }
    let span = q.span_days()?.ok_or_else(|| ApiError::bad("days or years is required"))?;
    // Stations and phenomena are those seen from the Earth, and go with that view's samples.
    let (with_stations, with_pheno) = (q.stations == Some(true), q.pheno == Some(true));
    let host = views.iter().copied().find(|v| v.is_earth_based());
    if (with_stations || with_pheno) && host.is_none() {
        return Err(ApiError::bad("stations and pheno need a view from the Earth (ps=geo or ps=topo)"));
    }
    let pheno_per = q.pheno_pd.unwrap_or(0.0);
    if q.pheno_pd.is_some() && !(pheno_per.is_finite() && pheno_per > 0.0) {
        return Err(ApiError::bad("pheno_pd must be positive"));
    }
    // The phenomena are worked out no more often than the samples are taken.
    let pheno_step = |body: Body| (if pheno_per > 0.0 { 1.0 / pheno_per } else { motion::pheno_step(body) }).max(1.0 / per);
    let pheno_samples: usize = if with_pheno { bodies.iter().map(|b| motion::pheno_nodes(span, pheno_step(*b))).sum() } else { 0 };
    if (span * per).ceil().max(1.0) * (bodies.len() * views.len()) as f64 + pheno_samples as f64 > MAX_SAMPLES {
        return Err(ApiError::bad(format!("too many samples; the limit is {MAX_SAMPLES} positions per request")));
    }
    let interval = 1.0 / per;
    let (ayanamshas, sid) = ayanamsha_values(&app, &q, jd, cs)?;
    // A long series is CPU work: keep it off the async threads. One run for each perspective,
    // over the bodies that can be seen from it.
    let (worker, wanted) = (app.clone(), bodies.clone());
    let steps: Vec<f64> = bodies.iter().map(|b| pheno_step(*b)).collect();
    let (runs, extras) = blocking(move || {
        let runs = views
            .iter()
            .map(|view| {
                let visible: Vec<Body> = wanted.iter().copied().filter(|b| seen_from(*b, *view)).collect();
                worker.eph.calc_progress_positions(&visible, jd, span, interval, geo, cs, *view).map(|sets| (*view, sets))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let (start, end) = (jd.value(), jd.value() + span);
        let extras = wanted
            .iter()
            .zip(&steps)
            .map(|(body, step)| {
                let seen = *body != Body::Earth;
                // A body with no stations to find, or none found, is left as it is.
                let stations = if with_stations && seen && motion::has_stations(*body) { Some(Motion::find(&worker, *body, start, end)?).filter(|m| !m.is_empty()) } else { None };
                let pheno = if with_pheno && seen { PhenoTrack::find(&worker, *body, start, end, *step)? } else { None };
                Ok((stations, pheno))
            })
            .collect::<Result<Vec<_>, astro_calc_core::CalcError>>()?;
        Ok::<_, astro_calc_core::CalcError>((runs, extras))
    })
    .await??;
    let block = |item: &astro_calc_core::BodyJdPos, view: Perspective| keyless(body_json(&item.pos, cs, view, sid));
    // The stations and phenomena of a body at a sample, added to its block for the Earth.
    let extend = |n: usize, at: f64, into: &mut Value| {
        let (stations, pheno) = &extras[n];
        if let Some(motion) = stations {
            if let Some(retrograde) = motion.retrograde(at) {
                into["retrograde"] = json!(retrograde);
            }
            into["station"] = motion.state(at);
        }
        if let Some(track) = pheno {
            into["pheno"] = track.at(at);
        }
    };
    let listed = |n: usize, mut body: Value| {
        if let Some(motion) = &extras[n].0 {
            body["stations"] = json!(motion.list(sid));
        }
        body
    };
    let index = |body: Body| bodies.iter().position(|b| *b == body).unwrap_or_default();
    let series: Vec<Value> = match &combined {
        // One perspective: each item is the position itself, with its Julian Day.
        None => runs[0]
            .1
            .iter()
            .map(|set| {
                let items: Vec<Value> = set
                    .items
                    .iter()
                    .map(|item| {
                        let mut v = block(item, ps);
                        v["jd"] = json!(item.jd.value());
                        extend(index(set.body), item.jd.value(), &mut v);
                        v
                    })
                    .collect();
                listed(index(set.body), json!({ "key": set.body.to_string(), "items": items }))
            })
            .collect(),
        // Several: each item has the Julian Day and one block for each perspective.
        Some(combined) => bodies
            .iter()
            .map(|body| {
                let sets: Vec<Option<&astro_calc_core::BodyPosSet>> = runs.iter().map(|(_, sets)| sets.iter().find(|s| s.body == *body)).collect();
                let times = sets.iter().flatten().next().map_or(&[][..], |s| &s.items[..]);
                let items: Vec<Value> = times
                    .iter()
                    .enumerate()
                    .map(|(n, at)| {
                        combined.nest(json!({ "jd": at.jd.value() }), |i, view| {
                            sets[i].map(|s| {
                                let mut v = block(&s.items[n], view);
                                if Some(view) == host {
                                    extend(index(*body), at.jd.value(), &mut v);
                                }
                                v
                            })
                        })
                    })
                    .collect();
                listed(index(*body), json!({ "key": body.to_string(), "items": items }))
            })
            .collect(),
    };
    let mut response = json!({
        "geo": geo_json(geo), "cs": cs_key(cs, ps), "ps": ps_label(ps, &combined), "span": span, "unit": "days", "per_unit": per,
        "sidereal": sid.is_some(), "ayanamshas": ayanamshas, "bodies": series,
    });
    if let Some(solar_ref) = &solar_ref {
        solar_ref.describe(&mut response);
    }
    Ok(Json(with_dates(response, jd, jd.value(), Some(jd.value() + span))))
}

/// `/ascendant-timeline`: the ascendant at even steps, from `pdays` days before the moment
/// (default 1) to `days` days after it (default 8), `pd` samples per day (default 24). The
/// moment itself is a sample whenever `pdays × pd` is a whole number. `points` are the chart
/// angles of the moment. `ref` moves the moment to a solar noon or midnight, as in `/timeline`.
pub async fn ascendant_timeline(State(app): App, Q(q): Q) -> Reply {
    let geo = q.require_geo()?;
    let (jd, solar_ref) = SolarRef::resolve(&app, &q, q.jd()?)?;
    let span = |name: &str, value: Option<f64>, default: f64| match value.unwrap_or(default) {
        d if d.is_finite() && d >= 0.0 => Ok(d),
        _ => Err(ApiError::bad(format!("{name} must not be negative"))),
    };
    let (days, pdays, per) = (span("days", q.days, 8.0)?, span("pdays", q.pdays, 1.0)?, q.pd.unwrap_or(24.0));
    if !(per.is_finite() && per > 0.0) {
        return Err(ApiError::bad("pd must be positive: the number of samples per day"));
    }
    // The small allowance keeps the last sample when the count is whole but for rounding.
    let steps = ((days + pdays) * per + 1e-9).floor();
    if steps + 1.0 > MAX_SAMPLES {
        return Err(ApiError::bad(format!("too many samples; the limit is {MAX_SAMPLES} per request")));
    }
    let start = jd.value() - pdays;
    let ascendants: Vec<Value> = (0..=steps as u64)
        .map(|i| {
            let at = start + i as f64 / per;
            json!({ "jd": at, "lng": astro_calc_core::ascendant(at, geo) })
        })
        .collect();
    let mut response = json!({
        "geo": geo_json(geo), "days": days, "pdays": pdays, "pd": per,
        "points": angles_json(&astro_calc_core::angles(jd, geo)), "ascendants": ascendants,
    });
    if let Some(solar_ref) = &solar_ref {
        solar_ref.describe(&mut response);
    }
    Ok(Json(with_dates(response, jd, start, Some(jd.value() + days))))
}
