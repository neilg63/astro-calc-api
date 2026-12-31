//! Positions, longitudes, phenomena and aspects at one moment.

use astro_calc_core::{Body, CoordSystem, GeoPos, JdUt, Perspective, to_sidereal};
use axum::extract::State;
use serde_json::{Value, json};

use crate::harmonic::AspectHarmonic;
use crate::error::ApiError;
use crate::handlers::common::{Combined, ayanamsha_values, longitude_ayanamsha, ps_label, seen_from};
use crate::handlers::json::{angles_json, body_json, cs_key, ext_json, geo_json, keyless, pheno_json, ps_key};
use crate::handlers::{App, Q, Reply};
use crate::models::params::Params;
use crate::reply::{Json, moment};
use crate::state::AppState;

/// Positions in every coordinate system the perspective allows. An observer on the Earth
/// gets all three. From any other centre there is no horizon, so the ecliptic and
/// equatorial angles are given and `azi`, `alt` and their speeds are null. With `pheno`
/// each body seen from the Earth that has phenomena carries them too.
fn ext_list(app: &AppState, bodies: &[Body], jd: JdUt, geo: GeoPos, ps: Perspective, sidereal: Option<f64>, pheno: bool) -> Result<Vec<Value>, ApiError> {
    if ps.is_earth_based() {
        let list = if pheno { app.eph.calc_positions_ext_pheno(bodies, jd, geo, ps)? } else { app.eph.calc_positions_ext(bodies, jd, geo, ps)? };
        return Ok(list.iter().map(|p| ext_json(p, sidereal)).collect());
    }
    let ecliptic = app.eph.calc_positions(bodies, jd, geo, CoordSystem::Ecliptic, ps)?;
    let equatorial = app.eph.calc_positions(bodies, jd, geo, CoordSystem::Equatorial, ps)?;
    let none = Value::Null;
    Ok(ecliptic
        .iter()
        .zip(&equatorial)
        .map(|(ecl, equ)| {
            json!({
                "key": ecl.body.to_string(),
                "lng": sidereal.map_or(ecl.lng, |aya| to_sidereal(ecl.lng, aya)), "lat": ecl.lat,
                "ras": equ.lng, "dcl": equ.lat, "azi": none, "alt": none,
                "lng_speed": ecl.lng_speed, "lat_speed": ecl.lat_speed, "ras_speed": equ.lng_speed, "dcl_speed": equ.lat_speed,
                "azi_speed": none, "alt_speed": none,
                "dist": ecl.dist, "dist_speed": ecl.dist_speed,
            })
        })
        .collect())
}

/// The label for the coordinate system in a response.
fn cs_label(q: &Params, cs: CoordSystem, ps: Perspective) -> &'static str {
    if q.all_systems() { "all" } else { cs_key(cs, ps) }
}

/// In topocentric mode (an observer at a place on the Earth: `topo` or `local`), adds
/// `points`: the ascendant, MC and the other chart angles of the moment and place. They are
/// tropical longitudes, whatever `sid` says.
fn add_points(v: &mut Value, jd: JdUt, geo: GeoPos, ps: Perspective) {
    if ps.needs_location() {
        v["points"] = angles_json(&astro_calc_core::angles(jd, geo));
    }
}

/// What a position request asks for, apart from the perspective.
struct PositionQuery<'a> {
    app: &'a AppState,
    q: &'a Params,
    bodies: &'a [Body],
    jd: JdUt,
    geo: GeoPos,
    cs: CoordSystem,
    sid: Option<f64>,
}

impl PositionQuery<'_> {
    /// Bodies as JSON from one perspective, in one coordinate system or in all three.
    fn seen(&self, bodies: &[Body], ps: Perspective) -> Result<Vec<Value>, ApiError> {
        if self.q.all_systems() {
            ext_list(self.app, bodies, self.jd, self.geo, ps, self.sid, self.q.pheno == Some(true))
        } else {
            Ok(self.app.eph.calc_positions(bodies, self.jd, self.geo, self.cs, ps)?.iter().map(|p| body_json(p, self.cs, ps, self.sid)).collect())
        }
    }

    /// The bodies as JSON. With several perspectives each body holds one block for each,
    /// with the same fields, under the perspective's short key.
    fn list(&self, ps: Perspective, combined: &Option<Combined>) -> Result<Vec<Value>, ApiError> {
        let Some(combined) = combined else { return self.seen(self.bodies, ps) };
        let mut blocks = Vec::with_capacity(combined.views.len());
        for view in &combined.views {
            let visible: Vec<Body> = self.bodies.iter().copied().filter(|b| seen_from(*b, *view)).collect();
            blocks.push(self.seen(&visible, *view)?.into_iter());
        }
        Ok(self
            .bodies
            .iter()
            .map(|body| {
                let item = json!({ "key": body.to_string() });
                combined.nest(item, |i, view| if seen_from(*body, view) { blocks[i].next().map(keyless) } else { None })
            })
            .collect())
    }
}

/// `/position`: one body.
pub async fn position(State(app): App, Q(mut q): Q) -> Reply {
    let combined = Combined::take(&mut q)?;
    let jd = q.jd()?;
    let (cs, ps, geo) = q.view_topo()?;
    let body = *q.body_list(ps, &[])?.first().ok_or_else(|| ApiError::bad("a body is required: body=key"))?;
    let (ayanamshas, sid) = ayanamsha_values(&app, &q, jd, cs)?;
    let item = PositionQuery { app: &app, q: &q, bodies: &[body], jd, geo, cs, sid }.list(ps, &combined)?.remove(0);
    let mut v = json!({
        "date": moment(jd.value()), "geo": geo_json(geo), "cs": cs_label(&q, cs, ps), "ps": ps_label(ps, &combined),
        "sidereal": sid.is_some(), "ayanamshas": ayanamshas, "body": item,
    });
    add_points(&mut v, jd, geo, ps);
    Ok(Json(v))
}

/// `/positions`: several bodies at one moment.
pub async fn positions(State(app): App, Q(mut q): Q) -> Reply {
    let combined = Combined::take(&mut q)?;
    let jd = q.jd()?;
    let (cs, ps, geo) = q.view_topo()?;
    let mut bodies = q.body_list(ps, &Body::DEFAULT_BODIES)?;
    if let Some(combined) = &combined {
        bodies = combined.bodies(&q, bodies, &Body::DEFAULT_BODIES)?;
    }
    let (ayanamshas, sid) = ayanamsha_values(&app, &q, jd, cs)?;
    let list = PositionQuery { app: &app, q: &q, bodies: &bodies, jd, geo, cs, sid }.list(ps, &combined)?;
    let mut v = json!({
        "date": moment(jd.value()), "geo": geo_json(geo), "cs": cs_label(&q, cs, ps), "ps": ps_label(ps, &combined),
        "sidereal": sid.is_some(), "ayanamshas": ayanamshas,
        "bodies": list,
    });
    add_points(&mut v, jd, geo, ps);
    Ok(Json(v))
}

/// `/longitude`: the ecliptic longitude of one body, and nothing else. With `aya` the
/// longitude is sidereal. Topocentric when a place is given.
pub async fn longitude(State(app): App, Q(q): Q) -> Reply {
    let jd = q.jd()?;
    let ps = q.perspective_or_topo()?;
    let geo = if ps.needs_location() { q.require_geo()? } else { q.geo()?.unwrap_or_default() };
    let body = *q.body_list(ps, &[])?.first().ok_or_else(|| ApiError::bad("a body is required: body=key"))?;
    let (aya, ayanamsha) = longitude_ayanamsha(&app, &q, jd)?;
    let lng = app.eph.calc_longitude(body, jd, geo, ps, aya)?;
    Ok(Json(json!({
        "date": moment(jd.value()), "geo": geo_json(geo), "ps": ps_key(ps),
        "sidereal": aya.is_some(), "ayanamsha": ayanamsha, "key": body.to_string(), "lng": lng.value,
        "engine": lng.engine.key(),
    })))
}

/// `/longitudes`: the ecliptic longitudes of several bodies, the ascendant (`as`) among
/// them when a place is given. Defaults to the `default` set.
pub async fn longitudes(State(app): App, Q(q): Q) -> Reply {
    let jd = q.jd()?;
    let ps = q.perspective_or_topo()?;
    let geo = if ps.needs_location() { q.require_geo()? } else { q.geo()?.unwrap_or_default() };
    let bodies = q.body_list(ps, &Body::DEFAULT_BODIES)?;
    let (aya, ayanamsha) = longitude_ayanamsha(&app, &q, jd)?;
    let list = app.eph.calc_longitudes(&bodies, jd, geo, ps, aya)?;
    Ok(Json(json!({
        "date": moment(jd.value()), "geo": geo_json(geo), "ps": ps_key(ps),
        "sidereal": aya.is_some(), "ayanamsha": ayanamsha,
        "longitudes": list.iter().map(|l| json!({ "key": l.body.to_string(), "lng": l.lng })).collect::<Vec<_>>(),
    })))
}

/// `/extended-position`: one body in all three coordinate systems at once (ecliptic,
/// equatorial and horizontal), whatever `cs` says. An observer on the Earth needs a place;
/// from any other centre the horizontal angles are null. With several perspectives
/// (`ps=tg`, `hg` or `htg`) the body holds a block for each, with every field.
pub async fn extended_position(app: App, Q(mut q): Q) -> Reply {
    q.cs = Some("all".into());
    position(app, Q(q)).await
}

/// `/extended-positions`: several bodies in all three coordinate systems at once.
pub async fn extended_positions(app: App, Q(mut q): Q) -> Reply {
    q.cs = Some("all".into());
    positions(app, Q(q)).await
}

/// `/extended-pheno`: `/extended-positions` with each body's phenomena under `pheno`,
/// as `pheno=1` gives there. Bodies with no phenomena, and bodies seen from anywhere but
/// the Earth, have no `pheno`.
pub async fn extended_pheno(app: App, Q(mut q): Q) -> Reply {
    q.pheno = Some(true);
    extended_positions(app, Q(q)).await
}

/// `/pheno`: phase, elongation, apparent diameter, magnitude and axial tilt of each body.
pub async fn pheno(State(app): App, Q(q): Q) -> Reply {
    let jd = q.jd()?;
    let bodies = q.bodies(&[Body::Sun, Body::Moon, Body::Mercury, Body::Venus, Body::Mars, Body::Jupiter, Body::Saturn, Body::Uranus, Body::Neptune, Body::Pluto])?;
    let list: Vec<Value> = app
        .eph
        .phenomena_set(&bodies, jd)?
        .iter()
        .map(|p| {
            let mut v = json!({ "key": p.body.to_string() });
            v.as_object_mut().expect("an object").extend(pheno_json(p).as_object().cloned().unwrap_or_default());
            v
        })
        .collect();
    Ok(Json(json!({ "date": moment(jd.value()), "bodies": list })))
}

/// `/aspects`: every aspect between the bodies at one moment, by ecliptic longitude. With
/// `aya` the longitudes are sidereal: that moves no aspect, but it does move where each
/// body stands in a harmonic.
pub async fn aspects(State(app): App, Q(q): Q, harmonic: AspectHarmonic) -> Reply {
    let (jd, ps) = (q.jd()?, q.perspective()?);
    // Aspects are measured along the ecliptic, so Local Space falls back to topocentric.
    let ps = if ps == Perspective::LocalSpaceHorizon { Perspective::Topocentric } else { ps };
    let geo = if ps.needs_location() { q.require_geo()? } else { q.geo()?.unwrap_or_default() };
    let bodies = q.body_list(ps, &Body::DEFAULT_BODIES)?;
    let targets = q.aspect_orbs()?;
    let mut list = app.eph.calc_positions(&bodies, jd, geo, CoordSystem::Ecliptic, ps)?;
    let (aya, ayanamsha) = longitude_ayanamsha(&app, &q, jd)?;
    if let Some(offset) = ayanamsha.get("value").and_then(|v| v.as_f64()) {
        for p in &mut list {
            p.lng = to_sidereal(p.lng, offset);
        }
    }
    // In a harmonic the aspects are those of the longitudes multiplied by it round the circle.
    let rings: Vec<astro_calc_core::Ring360> = list.iter().map(|p| astro_calc_core::harmonic_ring(p.lng, harmonic.multiplier())).collect();
    let lngs: Vec<f64> = if harmonic.is_first() { list.iter().map(|p| p.lng).collect() } else { rings.iter().map(|r| r.degrees()).collect() };
    let mut found = Vec::new();
    for (i, a) in list.iter().enumerate() {
        for (b, &lng_b) in list.iter().zip(&lngs).skip(i + 1) {
            let separation = astro_calc_core::separation(lngs[i], lng_b);
            for m in astro_calc_core::match_aspects(lngs[i], lng_b, &targets) {
                found.push(json!({
                    "a": a.body.to_string(), "b": b.body.to_string(),
                    "aspect": m.target(), "orb": m.orb(), "divergence": separation - m.target(),
                    "separation": separation,
                }));
            }
        }
    }
    let mut reply = json!({
        "date": moment(jd.value()), "ps": ps_key(ps),
        "targets": targets.iter().map(|t| json!({ "angle": t.target(), "orb": t.orb() })).collect::<Vec<_>>(),
        "bodies": list.iter().map(|p| json!({ "key": p.body.to_string(), "lng": p.lng })).collect::<Vec<_>>(),
        "aspects": found,
    });
    if aya.is_some() {
        reply["sidereal"] = json!(true);
        reply["ayanamsha"] = ayanamsha;
    }
    // Given only when it changes the answer, with each body's longitude in the harmonic and,
    // if asked for, the whole product and the turns of the circle within it.
    if !harmonic.is_first() {
        reply["harmonic"] = json!(harmonic.multiplier());
        for (body, ring) in reply["bodies"].as_array_mut().into_iter().flatten().zip(&rings) {
            body["harmonic_lng"] = json!(ring.degrees());
            if harmonic.shows_rotations() {
                body["multiplied"] = json!(ring.value());
                body["rotations"] = json!(ring.rotations());
            }
        }
    }
    Ok(Json(reply))
}
