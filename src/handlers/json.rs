//! How the pieces that many answers share are written as JSON.

use astro_calc_core::{BodyPos, BodyPosExt, CoordSystem, GeoPos, Perspective, Phenomena, Station, to_sidereal};
use serde_json::{Value, json};

use crate::reply::moment;

pub(crate) fn geo_json(geo: GeoPos) -> Value {
    json!({ "lat": geo.lat, "lng": geo.lng, "alt": geo.alt })
}

/// The coordinate system of the result. Local Space is always on the horizon.
pub(crate) fn cs_key(cs: CoordSystem, ps: Perspective) -> &'static str {
    if ps == Perspective::LocalSpaceHorizon {
        return "horizontal";
    }
    match cs {
        CoordSystem::Ecliptic => "ecliptic",
        CoordSystem::Equatorial => "equatorial",
        CoordSystem::Horizontal => "horizontal",
    }
}

pub(crate) fn ps_key(ps: Perspective) -> &'static str {
    ps.name()
}

/// A position with its two angles named after the coordinate system: `lng`/`lat`,
/// `ras`/`dcl` or `azi`/`alt`. Local Space is always on the horizon.
pub(crate) fn body_json(p: &BodyPos, cs: CoordSystem, ps: Perspective, sidereal: Option<f64>) -> Value {
    let cs = if ps == Perspective::LocalSpaceHorizon { CoordSystem::Horizontal } else { cs };
    let (first, second) = match cs {
        CoordSystem::Ecliptic => ("lng", "lat"),
        CoordSystem::Equatorial => ("ras", "dcl"),
        CoordSystem::Horizontal => ("azi", "alt"),
    };
    let mut v = json!({ "key": p.body.to_string(), "dist": p.dist, "dist_speed": p.dist_speed });
    v[first] = json!(sidereal.map_or(p.lng, |aya| to_sidereal(p.lng, aya)));
    v[second] = json!(p.lat);
    v[format!("{first}_speed")] = json!(p.lng_speed);
    v[format!("{second}_speed")] = json!(p.lat_speed);
    v
}

/// The phenomena of a body, without its key.
pub(crate) fn pheno_json(p: &Phenomena) -> Value {
    let mut v = json!({
        "phase_angle": p.phase_angle, "illuminated": p.illuminated, "elongation": p.elongation,
        "diameter": p.diameter, "magnitude": if p.magnitude.is_nan() { Value::Null } else { json!(p.magnitude) },
    });
    if let Some(tilt) = p.tilt {
        v["tilt"] = json!(tilt);
    }
    v
}

/// A position in all three coordinate systems, with the body's phenomena under `pheno`
/// where the position carries them.
pub(crate) fn ext_json(p: &BodyPosExt, sidereal: Option<f64>) -> Value {
    let mut v = json!({
        "key": p.body.to_string(),
        "lng": sidereal.map_or(p.lng, |aya| to_sidereal(p.lng, aya)), "lat": p.lat,
        "ras": p.ras, "dcl": p.dcl, "azi": p.azi, "alt": p.alt,
        "lng_speed": p.lng_speed, "lat_speed": p.lat_speed, "ras_speed": p.ras_speed, "dcl_speed": p.dcl_speed,
        "azi_speed": p.azi_speed, "alt_speed": p.alt_speed,
        "dist": p.dist, "dist_speed": p.dist_speed,
    });
    if let Some(pheno) = &p.pheno {
        v["pheno"] = pheno_json(pheno);
    }
    v
}

pub(crate) fn station_json(s: &Station) -> Value {
    let mut v = moment(s.jd());
    v["type"] = json!(s.kind().key());
    v["speed"] = json!(s.speed());
    v
}

pub(crate) fn angles_json(a: &astro_calc_core::Angles) -> Value {
    json!({
        "ascendant": a.ascendant, "descendant": a.descendant(), "mc": a.mc, "ic": a.ic(), "armc": a.armc,
        "nonagesimal": nonagesimal(a),
        "vertex": a.vertex, "equasc": a.equasc, "coasc1": a.coasc1, "coasc2": a.coasc2, "polasc": a.polasc,
    })
}

/// The nonagesimal: the highest point of the ecliptic, 90° before the ascendant. It serves as
/// the midheaven of the equal house systems.
pub fn nonagesimal(a: &astro_calc_core::Angles) -> f64 {
    (a.ascendant - 90.0).rem_euclid(360.0)
}

/// The rise/set options in force, so a client can see what its parameters resolved to.
pub(crate) fn rise_set_json(o: &astro_calc_core::RiseSetOptions) -> Value {
    use astro_calc_core::{DiscAlignment, Horizon, Refraction};
    let (horizon, twilight) = match o.horizon {
        Horizon::Level => (json!(0.0), Value::Null),
        Horizon::Altitude(a) => (json!(a), Value::Null),
        Horizon::CivilTwilight => (json!(-6.0), json!("civil")),
        Horizon::NauticalTwilight => (json!(-12.0), json!("nautical")),
        Horizon::AstronomicalTwilight => (json!(-18.0), json!("astronomical")),
    };
    let (refraction, pressure, temp) = match o.refraction {
        Refraction::Off => (false, Value::Null, Value::Null),
        Refraction::Standard => (true, Value::Null, Value::Null),
        Refraction::Atmosphere { pressure, temperature } => (true, json!(pressure), json!(temperature)),
    };
    let disc = match o.disc {
        DiscAlignment::UpperLimb => "upper",
        DiscAlignment::Center => "center",
        DiscAlignment::LowerLimb => "lower",
    };
    json!({
        "disc": disc, "refraction": refraction, "pressure": pressure, "temp": temp, "fixed": o.fixed_disc,
        "horizon": horizon, "twilight": twilight, "dip": o.dip, "geocentric": o.geocentric, "ignore_latitude": o.ignore_latitude,
    })
}

/// A position block without its body key, for nesting under a perspective.
pub(crate) fn keyless(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.shift_remove("key");
    }
    v
}
