//! What `/timeline` adds to a body's samples on request: its stations, with the shadows of
//! each retrograde (`stations=1`), and its phenomena (`pheno=1`).
//!
//! Stations are found once for the span and each sample is then placed among them. The
//! phenomena are worked out at a coarse step and carried to the samples by interpolation.
//! What is interpolated is smooth: the distances of the body and the Sun, the body's
//! latitude and its longitude from the Sun. The angles are taken from those, not
//! interpolated themselves, so they turn cleanly through a conjunction.

use astro_calc_core::{Body, BodyKind, CalcError, CoordSystem, GeoPos, Perspective, Station, StationKind, to_sidereal};
use serde_json::{Value, json};

use crate::state::AppState;
use crate::reply::moment;

/// Stations fetched either side of the span, so that every retrograde touching it is whole.
const AROUND: usize = 8;

/// Whether a body has stations to look for: the planets and the minor bodies. The Sun and
/// Moon never turn back, and the lunar points do so too often or always.
pub fn has_stations(body: Body) -> bool {
    body != Body::Earth && matches!(body.kind(), BodyKind::Planet | BodyKind::MinorBody)
}

/// A signed difference of two longitudes, −180° to 180°.
fn diff(a: f64, b: f64) -> f64 {
    (a - b + 180.0).rem_euclid(360.0) - 180.0
}

/// One event of a body's motion: a station, or an end of a retrograde's shadow.
#[derive(Debug, Clone, Copy)]
struct Event {
    jd: f64,
    kind: &'static str,
    /// Geocentric tropical longitude and its speed at the event.
    lng: f64,
    speed: f64,
    /// A station proper, not an end of a shadow.
    station: bool,
}

/// One retrograde: the stations that open and close it and the ends of its shadow, where
/// they could be found.
#[derive(Debug, Clone, Copy)]
struct Retrograde {
    shadow_start: Option<f64>,
    start: f64,
    end: f64,
    shadow_end: Option<f64>,
}

impl Retrograde {
    fn from(&self) -> f64 {
        self.shadow_start.unwrap_or(self.start)
    }

    fn to(&self) -> f64 {
        self.shadow_end.unwrap_or(self.end)
    }
}

/// A body's stations and shadows around a span of time.
pub struct Motion {
    events: Vec<Event>,
    retrogrades: Vec<Retrograde>,
    span: (f64, f64),
}

impl Motion {
    /// The stations of `body` from before `start` to after `end`, with the shadows of
    /// each retrograde among them.
    pub fn find(app: &AppState, body: Body, start: f64, end: f64) -> Result<Self, CalcError> {
        let stations = stations_around(app, body, start, end)?;
        let place = |jd: f64| app.eph.calc_position(body, jd, GeoPos::default(), CoordSystem::Ecliptic, Perspective::Geocentric);
        let lng = |jd: f64| place(jd).map(|p| p.lng);
        let turns = |kind: StationKind| stations.iter().filter(move |s| s.kind() == kind).map(Station::jd);

        let mut retrogrades = Vec::new();
        for s in turns(StationKind::RetroStart) {
            let Some(e) = turns(StationKind::RetroEnd).find(|e| *e > s) else { continue };
            if turns(StationKind::RetroStart).any(|other| other > s && other < e) {
                continue;
            }
            // The planet first passes the degree it will turn direct at on its way to the
            // retrograde station, and regains the degree it turned back at after the direct one.
            let (turned_back, turned_direct) = (lng(s)?, lng(e)?);
            let step = (e - s) / 12.0;
            let earliest = turns(StationKind::RetroEnd).rfind(|x| *x < s).unwrap_or(s - 60.0 * step);
            let latest = turns(StationKind::RetroStart).find(|x| *x > e).unwrap_or(e + 60.0 * step);
            let shadow_start = crossing(&lng, turned_direct, s, -step, earliest)?;
            let shadow_end = crossing(&lng, turned_back, e, step, latest)?;
            retrogrades.push(Retrograde { shadow_start, start: s, end: e, shadow_end });
        }

        let mut events = Vec::with_capacity(stations.len() + 2 * retrogrades.len());
        for s in &stations {
            events.push(Event { jd: s.jd(), kind: s.kind().key(), lng: lng(s.jd())?, speed: s.speed(), station: true });
        }
        for r in &retrogrades {
            for (jd, kind) in [(r.shadow_start, "shadow-start"), (r.shadow_end, "shadow-end")] {
                if let Some(jd) = jd {
                    let p = place(jd)?;
                    events.push(Event { jd, kind, lng: p.lng, speed: p.lng_speed, station: false });
                }
            }
        }
        events.sort_by(|a, b| a.jd.total_cmp(&b.jd));
        Ok(Self { events, retrogrades, span: (start, end) })
    }

    /// The events to list: those within the span, and the whole of every retrograde whose
    /// shadow touches it, so some may fall outside. Longitudes are sidereal if `sidereal`
    /// gives an ayanamsha value.
    pub fn list(&self, sidereal: Option<f64>) -> Vec<Value> {
        let (start, end) = self.span;
        let touching: Vec<&Retrograde> = self.retrogrades.iter().filter(|r| r.to() >= start && r.from() <= end).collect();
        self.events
            .iter()
            .filter(|e| (e.jd >= start && e.jd <= end) || touching.iter().any(|r| e.jd >= r.from() && e.jd <= r.to()))
            .map(|e| {
                let mut v = moment(e.jd);
                v["type"] = json!(e.kind);
                v["speed"] = json!(e.speed);
                v["lng"] = json!(sidereal.map_or(e.lng, |aya| to_sidereal(e.lng, aya)));
                v
            })
            .collect()
    }

    /// Whether the body is retrograde at `jd`, by the turning points either side of it.
    /// `None` if there is none to go by.
    pub fn retrograde(&self, jd: f64) -> Option<bool> {
        let turning = |e: &&Event| matches!(e.kind, "retro-start" | "retro-end");
        let last = self.events.iter().filter(turning).take_while(|e| e.jd <= jd).last();
        let next = self.events.iter().filter(turning).find(|e| e.jd > jd);
        last.map(|e| e.kind == "retro-start").or(next.map(|e| e.kind == "retro-end"))
    }

    /// Where `jd` falls among the stations: the last one and the days since, the next one
    /// and the days until, and the shadow it lies in: `pre` before a retrograde, `post`
    /// after one, or `none`. A side with no station found is left out.
    pub fn state(&self, jd: f64) -> Value {
        let last = self.events.iter().filter(|e| e.station).take_while(|e| e.jd <= jd).last();
        let next = self.events.iter().filter(|e| e.station).find(|e| e.jd > jd);
        let shadow = self.retrogrades.iter().find_map(|r| {
            if r.shadow_start.is_some_and(|from| jd >= from) && jd < r.start {
                Some("pre")
            } else if r.shadow_end.is_some_and(|to| jd <= to) && jd > r.end {
                Some("post")
            } else {
                None
            }
        });
        let mut v = json!({});
        if let Some(e) = last {
            v["last"] = json!(e.kind);
            v["days_ago"] = json!(jd - e.jd);
        }
        if let Some(e) = next {
            v["next"] = json!(e.kind);
            v["days_until"] = json!(e.jd - jd);
        }
        v["shadow"] = json!(shadow.unwrap_or("none"));
        v
    }

    /// Whether no station was found at all, so that there is nothing to say of the body.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

/// The last [`AROUND`] stations before `start`, those up to `end` and the next [`AROUND`]
/// after it: from the station table where it covers the span, otherwise by searching.
fn stations_around(app: &AppState, body: Body, start: f64, end: f64) -> Result<Vec<Station>, CalcError> {
    let table = app.stations.as_ref();
    if let Some((from, after)) = table.and_then(|t| t.around(body, start, AROUND, usize::MAX / 2).zip(t.around(body, end, 0, AROUND))) {
        let last = after.last().map_or(end, Station::jd);
        return Ok(from.iter().copied().take_while(|s| s.jd() <= last).collect());
    }
    let mut stations = app.eph.planetary_stations(body, start, end - start, AROUND as u8)?.stations;
    stations.extend(app.eph.next_stations(body, end, AROUND, 0)?.stations.into_iter().filter(|s| s.jd() > end));
    Ok(stations)
}

/// When a body moving forward is at `target`, walking from `from` in steps of `step` days
/// (backwards if negative) no further than `limit`. The longitude runs one way between
/// stations, so the first step past the target brackets the one crossing.
fn crossing(lng: &impl Fn(f64) -> Result<f64, CalcError>, target: f64, from: f64, step: f64, limit: f64) -> Result<Option<f64>, CalcError> {
    // Walking back the body starts ahead of the target; walking on, behind it.
    let passed = |jd: f64| lng(jd).map(|l| if step < 0.0 { diff(l, target) <= 0.0 } else { diff(l, target) >= 0.0 });
    let mut near = from;
    for _ in 0..60 {
        let far = if step < 0.0 { (near + step).max(limit) } else { (near + step).min(limit) };
        if far == near {
            break;
        }
        if passed(far)? {
            let (mut inside, mut outside) = (near, far);
            while (outside - inside).abs() > 1e-6 {
                let mid = 0.5 * (inside + outside);
                if passed(mid)? { outside = mid } else { inside = mid }
            }
            return Ok(Some(0.5 * (inside + outside)));
        }
        near = far;
    }
    Ok(None)
}

/// The step in days at which a body's phenomena are worked out before interpolation. The
/// Moon moves fast, and Mercury's magnitude changes steeply near inferior conjunction.
pub fn pheno_step(body: Body) -> f64 {
    match body {
        Body::Moon => 0.125,
        Body::Mercury => 0.25,
        _ => 1.0,
    }
}

/// How many times a body's phenomena are worked out for a span at a step.
pub fn pheno_nodes(span: f64, step: f64) -> usize {
    (span / step).ceil() as usize + 3
}

/// What is kept of the body at one step.
#[derive(Debug, Clone, Copy)]
struct Node {
    /// Distance from the Earth of the body, and of the Sun (AU).
    geo: f64,
    sun: f64,
    /// The body's latitude, and its longitude less the Sun's, unwrapped from one step to
    /// the next (degrees).
    lat: f64,
    ahead: f64,
    /// The magnitude less the part that distance alone accounts for.
    magnitude: f64,
}

/// The Sun–Earth–body triangle at a moment.
struct Triangle {
    /// The angle at the Earth, between the Sun and the body (degrees).
    elongation: f64,
    /// The angle at the body, between the Sun and the Earth (radians).
    phase: f64,
    /// Distance of the body from the Sun (AU).
    helio: f64,
}

impl Triangle {
    /// From the two distances from the Earth, the body's latitude and how far its
    /// longitude is ahead of the Sun's, which lies on the ecliptic.
    fn new(geo: f64, sun: f64, lat: f64, ahead: f64) -> Self {
        let (lat, ahead) = (lat.to_radians(), ahead.to_radians());
        let half = ((lat / 2.0).sin().powi(2) + lat.cos() * (ahead / 2.0).sin().powi(2)).sqrt().clamp(0.0, 1.0);
        let elongation = 2.0 * half.asin();
        let (along, across) = (geo - sun * elongation.cos(), sun * elongation.sin());
        Self { elongation: elongation.to_degrees(), phase: across.atan2(along), helio: along.hypot(across) }
    }
}

/// A body's phenomena over a span of time, held at a coarse step.
pub struct PhenoTrack {
    body: Body,
    start: f64,
    step: f64,
    nodes: Vec<Node>,
    /// The body's radius in AU, from its apparent diameter and distance.
    radius: f64,
}

impl PhenoTrack {
    /// The phenomena of `body` from `start` to `end` at `step` days, with a step to spare at
    /// each end. `None` for a body that has none.
    pub fn find(app: &AppState, body: Body, start: f64, end: f64, step: f64) -> Result<Option<Self>, CalcError> {
        let count = pheno_nodes(end - start, step);
        let start = start - step;
        let Ok(first) = app.eph.phenomena(body, start) else { return Ok(None) };
        let at = |b: Body, jd: f64| app.eph.calc_position(b, jd, GeoPos::default(), CoordSystem::Ecliptic, Perspective::Geocentric);
        let mut nodes: Vec<Node> = Vec::with_capacity(count);
        let mut radius = 0.0;
        for i in 0..count {
            let jd = start + i as f64 * step;
            let seen = at(body, jd)?;
            let pheno = if i == 0 { first } else { app.eph.phenomena(body, jd)? };
            if i == 0 {
                radius = (pheno.diameter.to_radians() / 2.0).sin() * seen.dist;
            }
            if body == Body::Sun {
                nodes.push(Node { geo: seen.dist, sun: seen.dist, lat: 0.0, ahead: 0.0, magnitude: pheno.magnitude - 5.0 * seen.dist.log10() });
                continue;
            }
            let sun = at(Body::Sun, jd)?;
            let ahead = diff(seen.lng, sun.lng);
            let ahead = nodes.last().map_or(ahead, |prev| prev.ahead + diff(ahead, prev.ahead));
            let helio = Triangle::new(seen.dist, sun.dist, seen.lat, ahead).helio;
            nodes.push(Node { geo: seen.dist, sun: sun.dist, lat: seen.lat, ahead, magnitude: pheno.magnitude - 5.0 * (helio * seen.dist).log10() });
        }
        Ok(Some(Self { body, start, step, nodes, radius }))
    }

    /// The phenomena at `jd`: the illuminated fraction, the elongation (positive east of
    /// the Sun, where the body follows it across the sky; negative west), the apparent
    /// diameter and the magnitude.
    pub fn at(&self, jd: f64) -> Value {
        let x = (jd - self.start) / self.step;
        let i = (x.floor() as usize).clamp(1, self.nodes.len() - 3);
        let u = x - i as f64;
        // A cubic through the four steps round the moment.
        let weights = [-u * (u - 1.0) * (u - 2.0) / 6.0, (u + 1.0) * (u - 1.0) * (u - 2.0) / 2.0, -(u + 1.0) * u * (u - 2.0) / 2.0, (u + 1.0) * u * (u - 1.0) / 6.0];
        let cubic = |value: fn(&Node) -> f64| weights.iter().zip(&self.nodes[i - 1..i + 3]).map(|(w, n)| w * value(n)).sum::<f64>();
        let (geo, sun, ahead) = (cubic(|n| n.geo), cubic(|n| n.sun), cubic(|n| n.ahead));
        let diameter = 2.0 * (self.radius / geo).clamp(-1.0, 1.0).asin().to_degrees();
        let number = |value: f64| if value.is_finite() { json!(value) } else { Value::Null };
        if self.body == Body::Sun {
            return json!({ "illuminated": 0.0, "elongation": 0.0, "diameter": diameter, "magnitude": number(cubic(|n| n.magnitude) + 5.0 * geo.log10()) });
        }
        let triangle = Triangle::new(geo, sun, cubic(|n| n.lat), ahead);
        let east = diff(ahead, 0.0) >= 0.0;
        json!({
            "illuminated": (1.0 + triangle.phase.cos()) / 2.0,
            "elongation": if east { triangle.elongation } else { -triangle.elongation },
            "diameter": diameter,
            "magnitude": number(cubic(|n| n.magnitude) + 5.0 * (triangle.helio * geo).log10()),
        })
    }
}
