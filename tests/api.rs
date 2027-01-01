//! Endpoint tests against the router, without a network socket.
//! They need a planetary ephemeris file in `../astro-calc-core/data` (any astro-calc-build
//! tier) and are skipped otherwise.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use astro_calc_api::{AppState, router};
use astro_calc_core::*;
use axum::body::Body as HttpBody;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

fn state() -> Option<Arc<AppState>> {
    static STATE: OnceLock<Option<Arc<AppState>>> = OnceLock::new();
    STATE
        .get_or_init(|| {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../astro-calc-core/data");
            let planetary = scan_dir(&dir).is_ok_and(|files| files.iter().any(|f| f.is_planetary()));
            planetary.then(|| Arc::new(AppState::load(dir).unwrap()))
        })
        .clone()
}

async fn get(state: &Arc<AppState>, path: &str) -> (StatusCode, Value) {
    let response = router(state.clone()).oneshot(Request::get(path).body(HttpBody::empty()).unwrap()).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn ok(state: &Arc<AppState>, path: &str) -> Value {
    let (status, body) = get(state, path).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    body
}

/// Equal but for the last bit or two: serde_json may parse a float one unit off.
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 4.0 * f64::EPSILON * a.abs().max(b.abs()).max(1.0)
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

const JD: f64 = 2_450_094.975_694_444_5; // 1996-01-12T11:25:00 UTC

#[tokio::test]
async fn dates_offsets_and_locations() {
    let Some(s) = state() else { return };
    let utc = ok(&s, "/positions?dt=1996-01-12T11:25:00&bodies=su&df=all").await;
    assert!((f(&utc["date"]["jd"]) - JD).abs() < 1e-8);
    assert_eq!(utc["date"]["utc"], "1996-01-12T11:25:00Z");
    assert_eq!(utc["date"]["unix"], 821_445_900);
    // The date that heads an answer has all three forms, whatever `df` says.
    for df in ["", "&df=jd", "&df=iso", "&df=unix"] {
        assert_eq!(ok(&s, &format!("/positions?dt=1996-01-12T11:25:00&bodies=su{df}")).await["date"], utc["date"], "{df}");
    }
    assert_eq!(get(&s, "/positions?dt=1996-01-12T11:25:00&bodies=su&df=nope").await.0, StatusCode::BAD_REQUEST);
    // In a listing each time has one form: a Julian Day unless `df` asks for another.
    let listed = |df: &'static str| {
        let s = s.clone();
        async move { ok(&s, &format!("/rise-set?dt=1996-01-12T11:25:00&loc=56.1,-3.6&bodies=su{df}")).await["bodies"][0]["rise"].clone() }
    };
    assert_eq!(listed("").await.as_object().unwrap().keys().collect::<Vec<_>>(), ["jd"]);
    assert_eq!(listed("&df=iso").await.as_object().unwrap().keys().collect::<Vec<_>>(), ["utc"]);
    assert_eq!(listed("&df=unix").await.as_object().unwrap().keys().collect::<Vec<_>>(), ["unix"]);
    assert_eq!(listed("&df=all").await.as_object().unwrap().keys().collect::<Vec<_>>(), ["jd", "utc", "unix"]);
    // The same moment given as local time one hour east of Greenwich, three ways, and as a JD.
    for query in ["dt=1996-01-12T12:25:00&tzoh=1", "dt=1996-01-12T12:25:00&tzom=60", "dt=1996-01-12T12:25:00&tzos=3600", "jd=2450094.9756944445&tzoh=5"] {
        let v = ok(&s, &format!("/positions?{query}&bodies=su")).await;
        assert!((f(&v["date"]["jd"]) - JD).abs() < 1e-8, "{query}");
        assert_eq!(v["bodies"][0]["lng"], utc["bodies"][0]["lng"], "{query}");
    }
    let half = ok(&s, "/positions?dt=1996-01-12T17:25&tzoh=5.5&bodies=su").await;
    assert!((f(&half["date"]["jd"]) - (JD + 0.5 / 24.0)).abs() < 1e-8);
    // Partial date-times fill in from the left.
    assert_eq!(ok(&s, "/ayanamsha?dt=1990-08-23T12&aya=lh&df=iso").await["date"]["utc"], "1990-08-23T12:00:00Z");
    assert_eq!(ok(&s, "/ayanamsha?dt=1990-08-23&aya=lh&df=iso").await["date"]["utc"], "1990-08-23T00:00:00Z");
    // No date at all means now.
    let now = ok(&s, "/ayanamsha?aya=lh").await;
    assert!(f(&now["date"]["jd"]) > 2_460_000.0);

    // lat, lng and alt each override their part of loc.
    let v = ok(&s, "/angles?dt=1996-01-12T11:25:00&loc=56.1,-3.6,120&lat=48.5&alt=30").await;
    assert_eq!((f(&v["geo"]["lat"]), f(&v["geo"]["lng"]), f(&v["geo"]["alt"])), (48.5, -3.6, 30.0));
    let v = ok(&s, "/angles?dt=1996-01-12T11:25:00&lat=10&lng=20").await;
    assert_eq!((f(&v["geo"]["lat"]), f(&v["geo"]["lng"]), f(&v["geo"]["alt"])), (10.0, 20.0, 0.0));
}

#[tokio::test]
async fn positions_match_the_core_library() {
    let Some(s) = state() else { return };
    let geo = GeoPos::new(56.1, -3.6, 0.0).unwrap();
    for (cs_key, cs) in [("ecl", CoordSystem::Ecliptic), ("equatorial", CoordSystem::Equatorial), ("hor", CoordSystem::Horizontal)] {
        for (ps_key, ps) in [("geo", Perspective::Geocentric), ("topocentric", Perspective::Topocentric)] {
            let v = ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&bodies=su,mo,ma,ra,ml,kr,hip:65474&cs={cs_key}&ps={ps_key}")).await;
            let bodies = parse_body_list("su,mo,ma,ra,ml,kr,hip:65474").unwrap();
            let expected = s.eph.calc_positions(&bodies, JD, geo, cs, ps).unwrap();
            assert_eq!(v["bodies"].as_array().unwrap().len(), expected.len());
            for (got, want) in v["bodies"].as_array().unwrap().iter().zip(&expected) {
                assert_eq!(got["key"], want.body.to_string());
                // JSON text round-trips a float to within its last digit.
                // The two angles are named after the coordinate system.
                let (first, second) = match cs {
                    CoordSystem::Ecliptic => ("lng", "lat"),
                    CoordSystem::Equatorial => ("ras", "dcl"),
                    CoordSystem::Horizontal => ("azi", "alt"),
                };
                let speed = format!("{first}_speed");
                assert_eq!(got.as_object().unwrap().len(), 7, "{got}");
                for (key, value) in [(first, want.lng), (second, want.lat), (speed.as_str(), want.lng_speed), ("dist", want.dist)] {
                    assert!((f(&got[key]) - value).abs() <= 1e-12 * value.abs().max(1.0), "{} {key}", want.body);
                }
            }
        }
    }
    // Defaults: the default set, ecliptic. With a place the view is topocentric and the set
    // starts with the ascendant; without one it is geocentric and has no ascendant.
    let keys = |v: &Value, field: &str| v[field].as_array().unwrap().iter().map(|b| b["key"].as_str().unwrap().to_string()).collect::<Vec<_>>().join(",");
    let v = ok(&s, &format!("/positions?jd={JD}")).await;
    assert_eq!((v["cs"].as_str(), v["ps"].as_str()), (Some("ecliptic"), Some("geocentric")));
    assert_eq!(keys(&v, "bodies"), "su,mo,me,ve,ma,ju,sa,ur,ne,pl,ke,ra");
    let v = ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6")).await;
    assert_eq!(v["ps"], "topocentric");
    assert_eq!(keys(&v, "bodies"), "as,su,mo,me,ve,ma,ju,sa,ur,ne,pl,ke,ra");
    assert!((f(&v["bodies"][0]["lng"]) - ascendant(JD, geo)).abs() < 1e-6);
    assert!(((f(&v["bodies"][11]["lng"]) - f(&v["bodies"][12]["lng"])).abs() - 180.0).abs() < 1e-9, "Ketu opposite Rahu");
    assert_eq!(ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&ps=geo")).await["ps"], "geocentric");
    assert_eq!(ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&topo=0")).await["ps"], "geocentric");
    // The set names, alone or with other keys, adapted to the perspective.
    assert_eq!(keys(&ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&bodies=basic")).await, "bodies"), "as,su,mo,me,ve,ma,ju,sa,ke,ra");
    assert_eq!(keys(&ok(&s, &format!("/positions?jd={JD}&bodies=basic,kr")).await, "bodies"), "su,mo,me,ve,ma,ju,sa,ke,ra,kr");
    assert_eq!(keys(&ok(&s, &format!("/positions?jd={JD}&ps=helio&bodies=default")).await, "bodies"), "mo,me,ve,ea,ma,ju,sa,ur,ne,pl");
    // `core`, the former name of the default set, still works.
    assert_eq!(keys(&ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&bodies=core")).await, "bodies"), "as,su,mo,me,ve,ma,ju,sa,ur,ne,pl,ke,ra");
    assert_eq!(keys(&ok(&s, &format!("/longitudes?jd={JD}&loc=56.1,-3.6&bodies=default,ch")).await, "longitudes"), "as,su,mo,me,ve,ma,ju,sa,ur,ne,pl,ke,ra,ch");
    assert_eq!(keys(&ok(&s, &format!("/positions?jd={JD}&ps=areo&bodies=basic")).await, "bodies"), "su,mo,me,ve,ea,ju,sa");

    // Longitudes only: the same values as full positions, sidereal when an ayanamsha is named.
    let v = ok(&s, &format!("/longitudes?jd={JD}&loc=56.1,-3.6")).await;
    assert_eq!((v["ps"].as_str(), v["sidereal"].as_bool(), v["ayanamsha"].is_null()), (Some("topocentric"), Some(false), true));
    assert_eq!(keys(&v, "longitudes"), "as,su,mo,me,ve,ma,ju,sa,ur,ne,pl,ke,ra");
    let want = s.eph.calc_longitudes(&Body::DEFAULT_BODIES, JD, geo, Perspective::Topocentric, None).unwrap();
    for (got, want) in v["longitudes"].as_array().unwrap().iter().zip(&want) {
        assert_eq!(got.as_object().unwrap().len(), 2);
        assert!((f(&got["lng"]) - want.lng).abs() < 1e-9, "{}", want.body);
    }
    let sid = ok(&s, &format!("/longitudes?jd={JD}&loc=56.1,-3.6&bodies=basic&aya=lh")).await;
    let aya = s.eph.ayanamsha(JD, Ayanamsha::Lahiri).unwrap();
    assert_eq!((sid["sidereal"].as_bool(), sid["ayanamsha"]["key"].as_str(), f(&sid["ayanamsha"]["value"])), (Some(true), Some("lh"), aya));
    assert_eq!(keys(&sid, "longitudes"), "as,su,mo,me,ve,ma,ju,sa,ke,ra");
    for (i, got) in sid["longitudes"].as_array().unwrap().iter().enumerate() {
        let tropical = f(&v["longitudes"][if i < 8 { i } else { i + 3 }]["lng"]);
        assert!(math::diff_deg(tropical - aya, f(&got["lng"])).abs() < 1e-9, "{}", got["key"]);
    }
    let no_place = ok(&s, &format!("/longitudes?jd={JD}")).await;
    assert_eq!((no_place["ps"].as_str(), keys(&no_place, "longitudes").as_str()), (Some("geocentric"), "su,mo,me,ve,ma,ju,sa,ur,ne,pl,ke,ra"));
    assert_eq!(keys(&ok(&s, &format!("/longitudes?jd={JD}&ps=jovi")).await, "longitudes"), "su,mo,me,ve,ea,ma,sa,ur,ne,pl");
    let one = ok(&s, &format!("/longitude?jd={JD}&loc=56.1,-3.6&body=mo&aya=tc")).await;
    let want = s.eph.calc_longitude(Body::Moon, JD, geo, Perspective::Topocentric, Some(Ayanamsha::TrueCitra)).unwrap();
    assert_eq!((one["key"].as_str(), one["ps"].as_str(), one["ayanamsha"]["key"].as_str()), (Some("mo"), Some("topocentric"), Some("tc")));
    assert!((f(&one["lng"]) - *want).abs() < 1e-9);
    assert!((f(&ok(&s, &format!("/longitude?jd={JD}&loc=56.1,-3.6&body=as")).await["lng"]) - ascendant(JD, geo)).abs() < 1e-6);

    // Legacy aliases still work.
    let v = ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&topo=1&eq=1&bodies=mo")).await;
    assert_eq!((v["cs"].as_str(), v["ps"].as_str()), (Some("equatorial"), Some("topocentric")));
    // Every perspective by key and by name; other centres swap the Earth in by default.
    for ps in Perspective::ALL {
        for key in [ps.key(), ps.name()] {
            let v = ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&ps={key}")).await;
            assert_eq!(v["ps"], ps.name(), "{key}");
            let keys: Vec<&str> = v["bodies"].as_array().unwrap().iter().map(|b| b["key"].as_str().unwrap()).collect();
            assert_eq!(keys.contains(&"ea"), !ps.is_earth_based(), "{key}: {keys:?}");
            assert!(keys.len() >= 8, "{key}: {keys:?}");
            let own = ps.center().filter(|_| !ps.is_earth_based()).map(|b| b.to_string());
            assert!(own.is_none_or(|k| !keys.contains(&k.as_str())), "{key}: {keys:?}");
        }
    }
    let helio = ok(&s, &format!("/positions?jd={JD}&ps=helio&bodies=ea,ma")).await;
    let expected = s.eph.calc_position(Body::Earth, JD, GeoPos::default(), CoordSystem::Ecliptic, Perspective::Heliocentric).unwrap();
    assert!((f(&helio["bodies"][0]["lng"]) - expected.lng).abs() < 1e-9);
    let local = ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&ps=local&bodies=su")).await;
    let expected = s.eph.calc_position(Body::Sun, JD, geo, CoordSystem::Ecliptic, Perspective::LocalSpaceHorizon).unwrap();
    assert_eq!(local["cs"], "horizontal");
    assert!((f(&local["bodies"][0]["azi"]) - expected.lng).abs() < 1e-9 && (f(&local["bodies"][0]["alt"]) - expected.lat).abs() < 1e-9);

    // All three systems in one response, from one calculation.
    let all = ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&ps=topo&cs=all&bodies=su,mo")).await;
    assert_eq!(all["cs"], "all");
    let want = s.eph.calc_positions_ext(&[Body::Sun, Body::Moon], JD, geo, Perspective::Topocentric).unwrap();
    for (got, want) in all["bodies"].as_array().unwrap().iter().zip(&want) {
        assert_eq!(got.as_object().unwrap().len(), 15, "{got}");
        for (key, value) in [
            ("lng", want.lng), ("lat", want.lat), ("ras", want.ras), ("dcl", want.dcl), ("azi", want.azi), ("alt", want.alt),
            ("lng_speed", want.lng_speed), ("lat_speed", want.lat_speed), ("ras_speed", want.ras_speed), ("dcl_speed", want.dcl_speed),
            ("azi_speed", want.azi_speed), ("alt_speed", want.alt_speed), ("dist", want.dist), ("dist_speed", want.dist_speed),
        ] {
            assert!((f(&got[key]) - value).abs() <= 1e-12 * value.abs().max(1.0), "{} {key}", want.body);
        }
    }
    // Topocentric results carry the chart angles of the moment and place; others do not.
    for path in ["/positions", "/extended-positions"] {
        let topo = ok(&s, &format!("{path}?jd={JD}&loc=56.1,-3.6&ps=topo&bodies=su,mo")).await;
        let want = angles(JD, geo);
        for (key, value) in [("ascendant", want.ascendant), ("descendant", want.descendant()), ("mc", want.mc), ("ic", want.ic()), ("vertex", want.vertex)] {
            assert!(close(f(&topo["points"][key]), value), "{path} {key}");
        }
        assert!(ok(&s, &format!("{path}?jd={JD}&loc=56.1,-3.6&ps=geo&bodies=su,mo")).await.get("points").is_none());
        // A place alone makes these endpoints topocentric.
        assert_eq!(ok(&s, &format!("{path}?jd={JD}&loc=56.1,-3.6&bodies=su,mo")).await["points"], topo["points"]);
    }
    for path in ["/position", "/extended-position"] {
        let one = ok(&s, &format!("{path}?jd={JD}&loc=56.1,-3.6&ps=topo&body=mo")).await;
        assert!(close(f(&one["points"]["ascendant"]), ascendant(JD, geo)) && one["points"]["mc"].is_number());
    }
    assert!(ok(&s, &format!("/positions?jd={JD}&bodies=su,mo")).await.get("points").is_none());
    assert!(ok(&s, &format!("/extended-positions?jd={JD}&ps=helio&bodies=ea,ma")).await.get("points").is_none());

    // The dedicated endpoints give the same combined result, whatever `cs` says.
    let q = format!("jd={JD}&loc=56.1,-3.6&ps=topo&bodies=su,mo");
    assert_eq!(ok(&s, &format!("/extended-positions?{q}")).await["bodies"], all["bodies"]);
    assert_eq!(ok(&s, &format!("/extended-positions?{q}&cs=equ")).await["bodies"], all["bodies"]);
    let single = ok(&s, &format!("/extended-position?jd={JD}&loc=56.1,-3.6&ps=topo&body=mo")).await;
    assert_eq!((&single["body"], &single["cs"]), (&all["bodies"][1], &all["cs"]));
    assert_eq!(single["body"].as_object().unwrap().len(), 15);
    let defaults = ok(&s, &format!("/extended-positions?jd={JD}&loc=56.1,-3.6")).await;
    assert_eq!((defaults["ps"].as_str(), defaults["bodies"].as_array().unwrap().len()), (Some("topocentric"), Body::DEFAULT_BODIES.len()));

    // Away from the Earth there is no horizon: ecliptic and equatorial only, no place needed.
    let helio = ok(&s, &format!("/extended-positions?jd={JD}&ps=helio&bodies=ea,ma")).await;
    let ecl = ok(&s, &format!("/positions?jd={JD}&ps=helio&bodies=ea,ma")).await;
    let equ = ok(&s, &format!("/positions?jd={JD}&ps=helio&bodies=ea,ma&cs=equ")).await;
    assert_eq!((helio["cs"].as_str(), helio["ps"].as_str()), (Some("all"), Some("heliocentric")));
    for (i, body) in helio["bodies"].as_array().unwrap().iter().enumerate() {
        assert_eq!(body.as_object().unwrap().len(), 15);
        for key in ["lng", "lat", "lng_speed", "lat_speed", "dist", "dist_speed"] {
            assert_eq!(body[key], ecl["bodies"][i][key], "{key}");
        }
        for key in ["ras", "dcl", "ras_speed", "dcl_speed"] {
            assert_eq!(body[key], equ["bodies"][i][key], "{key}");
        }
        for key in ["azi", "alt", "azi_speed", "alt_speed"] {
            assert!(body[key].is_null(), "{key}");
        }
    }
    let jovi = ok(&s, &format!("/extended-position?jd={JD}&ps=jovi&body=sa")).await;
    assert!(jovi["body"]["ras"].is_number() && jovi["body"]["azi"].is_null());

    let one = ok(&s, &format!("/position?jd={JD}&loc=56.1,-3.6&cs=all&body=ve&aya=lh&sid=1")).await;
    let venus = s.eph.calc_position_ext(Body::Venus, JD, geo, Perspective::Topocentric).unwrap();
    assert!((f(&one["body"]["ras"]) - venus.ras).abs() < 1e-9);
    assert!((venus.lng - f(&one["ayanamshas"][0]["value"]) - f(&one["body"]["lng"])).rem_euclid(360.0) < 1e-9);
    assert!(!ok(&s, &format!("/aspects?jd={JD}&ps=helio")).await["aspects"].as_array().unwrap().is_empty());

    // One body, and sidereal longitudes.
    let one = ok(&s, &format!("/position?jd={JD}&body=ve")).await;
    let sid = ok(&s, &format!("/position?jd={JD}&body=ve&aya=lh&sid=1")).await;
    let aya = f(&sid["ayanamshas"][0]["value"]);
    assert!((f(&one["body"]["lng"]) - aya - f(&sid["body"]["lng"])).rem_euclid(360.0) < 1e-9);
    assert_eq!(sid["sidereal"], true);

    // On/off parameters: 1, true and on are on; 0, false and off are off; anything else is ignored.
    for (value, on) in [("1", true), ("true", true), ("TRUE", true), ("0", false), ("false", false), ("FALSE", false), ("on", true), ("Off", false), ("xyz", false), ("2", false), ("", false)] {
        let v = ok(&s, &format!("/position?jd={JD}&body=ve&aya=lh&sid={value}")).await;
        assert_eq!(v["sidereal"], on, "sid={value}");
    }
    // An unreadable value leaves the default in place: topocentric when a place is given.
    for (value, ps) in [("0", "geocentric"), ("false", "geocentric"), ("true", "topocentric"), ("xyz", "topocentric")] {
        assert_eq!(ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&topo={value}")).await["ps"], ps, "topo={value}");
    }
    assert_eq!(ok(&s, &format!("/rise-set?jd={JD}&loc=10,10&dip=2")).await["options"]["dip"], false);

    // Coordinate systems by name or number, under `cs` or its older name `eq`.
    for (name, keys) in [("ecliptic", ["0", "ecl", "ecliptic"]), ("equatorial", ["1", "equ", "Equatorial"]), ("horizontal", ["2", "hor", "horizontal"])] {
        let want = ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&bodies=mo&cs={name}")).await;
        for key in keys {
            for param in ["cs", "eq"] {
                let got = ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&bodies=mo&{param}={key}")).await;
                assert_eq!(got["bodies"], want["bodies"], "{param}={key}");
            }
        }
    }
    let both = ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&bodies=mo&cs=hor&eq=1")).await;
    assert!(both["bodies"][0]["azi"].is_number(), "cs takes precedence over eq");
}

#[tokio::test]
async fn combined_perspectives_nest_one_block_for_each() {
    let Some(s) = state() else { return };
    let keys = |v: &Value, field: &str| v[field].as_array().unwrap().iter().map(|b| b["key"].as_str().unwrap().to_string()).collect::<Vec<_>>().join(",");
    let base = format!("jd={JD}&loc=56.1,-3.6&bodies=su,mo,ma&aya=lh&sid=1");
    // `tg` and its older name `both`: every body from the place and from the Earth's centre.
    for (combined, order) in [("both", ["key", "geo", "topo"]), ("tg", ["key", "topo", "geo"])] {
        let pair = ok(&s, &format!("/extended-positions?{base}&ps={combined}")).await;
        assert_eq!((pair["ps"].as_str(), pair["cs"].as_str()), (Some(combined), Some("all")));
        assert!(pair["points"]["ascendant"].is_number());
        for ps in ["geo", "topo"] {
            let single = ok(&s, &format!("/extended-positions?{base}&ps={ps}")).await;
            for (nested, one) in pair["bodies"].as_array().unwrap().iter().zip(single["bodies"].as_array().unwrap()) {
                assert_eq!(nested.as_object().unwrap().keys().collect::<Vec<_>>(), order);
                assert_eq!(nested["key"], one["key"]);
                let mut want = one.clone();
                want.as_object_mut().unwrap().shift_remove("key");
                assert_eq!(nested[ps], want, "{combined} {ps}");
            }
        }
    }
    // One coordinate system, and one body.
    let ecl = ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&bodies=mo&ps=tg")).await;
    let moon = &ecl["bodies"][0];
    assert!((f(&moon["geo"]["lng"]) - f(&moon["topo"]["lng"])).abs() > 0.05);
    assert!(moon["geo"]["ras"].is_null());
    let one = ok(&s, &format!("/extended-position?jd={JD}&loc=56.1,-3.6&body=mo&ps=both")).await;
    assert!(one["body"]["topo"]["alt"].is_number());

    // `htg` adds the view from the Sun. A body that cannot be seen from a perspective has
    // no block for it: the Sun from the Sun, the Earth and the lunar nodes from the Earth or Sun.
    let all = ok(&s, &format!("/extended-positions?jd={JD}&loc=56.1,-3.6&bodies=su,ea,ma,ra&ps=htg")).await;
    assert_eq!((all["ps"].as_str(), keys(&all, "bodies").as_str()), (Some("htg"), "su,ea,ma,ra"));
    let helio = ok(&s, &format!("/extended-positions?jd={JD}&bodies=ea,ma&ps=helio")).await;
    let (sun, earth, mars, rahu) = (&all["bodies"][0], &all["bodies"][1], &all["bodies"][2], &all["bodies"][3]);
    assert_eq!(mars.as_object().unwrap().keys().collect::<Vec<_>>(), ["key", "helio", "topo", "geo"]);
    assert!(sun.get("helio").is_none() && sun["geo"]["lng"].is_number() && sun["topo"]["azi"].is_number());
    assert_eq!(earth.as_object().unwrap().keys().collect::<Vec<_>>(), ["key", "helio"]);
    assert!(rahu.get("helio").is_none() && rahu["geo"]["lng"].is_number());
    assert_eq!((f(&earth["helio"]["lng"]), f(&mars["helio"]["ras"])), (f(&helio["bodies"][0]["lng"]), f(&helio["bodies"][1]["ras"])));
    assert!(mars["helio"]["azi"].is_null() && mars["topo"]["azi"].is_number());
    // The Sun from the Earth is opposite the Earth from the Sun.
    assert!(((f(&sun["geo"]["lng"]) - f(&earth["helio"]["lng"])).rem_euclid(360.0) - 180.0).abs() < 0.01);
    // `hg` needs no place; a set gains the Earth for the view from the Sun.
    let hg = ok(&s, &format!("/positions?jd={JD}&ps=hg&bodies=basic")).await;
    assert_eq!((hg["ps"].as_str(), keys(&hg, "bodies").as_str()), (Some("hg"), "su,mo,me,ve,ma,ju,sa,ke,ra,ea"));
    assert!(hg.get("points").is_none() && hg["bodies"][9]["helio"]["lng"].is_number() && hg["bodies"][9].get("geo").is_none());

    // `/timeline` nests the same blocks in every item, beside its Julian Day.
    let series = ok(&s, &format!("/timeline?jd={JD}&loc=56.1,-3.6&bodies=su,ea,ma&days=3&ps=htg")).await;
    assert_eq!((series["ps"].as_str(), keys(&series, "bodies").as_str()), (Some("htg"), "su,ea,ma"));
    let single = ok(&s, &format!("/timeline?jd={JD}&bodies=ma&days=3&ps=helio")).await;
    let (sun, mars) = (series["bodies"][0]["items"].as_array().unwrap(), series["bodies"][2]["items"].as_array().unwrap());
    assert_eq!((sun.len(), mars.len()), (3, 3));
    assert_eq!(mars[1].as_object().unwrap().keys().collect::<Vec<_>>(), ["jd", "helio", "topo", "geo"]);
    assert!((f(&mars[1]["jd"]) - JD - 1.0).abs() < 1e-9 && sun[1].get("helio").is_none() && sun[1]["geo"]["lng"].is_number());
    let mut want = single["bodies"][0]["items"][1].clone();
    want.as_object_mut().unwrap().shift_remove("jd");
    assert_eq!(mars[1]["helio"], want);
    assert!(mars[1]["helio"].get("jd").is_none() && (f(&mars[1]["geo"]["lng"]) - f(&mars[1]["topo"]["lng"])).abs() < 0.01);

    // The short keys, and the older ones, name the same perspectives.
    for (key, name) in [("local", "local-space-horizon"), ("geoc", "geocentric"), ("geo", "geocentric"), ("bary", "barycentric")] {
        assert_eq!(ok(&s, &format!("/positions?jd={JD}&loc=56.1,-3.6&bodies=ma&ps={key}")).await["ps"], name, "{key}");
    }
    // A topocentric block needs a place, a horizon needs the Earth, and only the position
    // endpoints and /timeline take several perspectives.
    for path in [
        format!("/extended-positions?jd={JD}&ps=both"),
        format!("/timeline?jd={JD}&days=2&ps=htg"),
        format!("/positions?jd={JD}&loc=56.1,-3.6&cs=hor&ps=hg"),
        "/moon-phases?ps=tg".into(),
        "/longitudes?ps=hg&loc=56.1,-3.6".into(),
    ] {
        assert_eq!(get(&s, &path).await.0, StatusCode::BAD_REQUEST, "{path}");
    }
}

#[tokio::test]
async fn chart_endpoints() {
    let Some(s) = state() else { return };
    let geo = GeoPos::new(56.1, -3.6, 0.0).unwrap();
    let q = format!("jd={JD}&loc=56.1,-3.6");
    let a = angles(JD, geo);
    let v = ok(&s, &format!("/ascendant?{q}")).await;
    assert!(close(f(&v["ascendant"]), a.ascendant) && close(f(&v["points"]["ascendant"]), a.ascendant));
    assert!(close(f(&v["points"]["mc"]), a.mc) && close(f(&v["points"]["descendant"]), a.descendant()) && close(f(&v["points"]["vertex"]), a.vertex));
    let v = ok(&s, &format!("/angles?{q}")).await;
    assert_eq!((f(&v["angles"]["mc"]), f(&v["angles"]["vertex"])), (a.mc, a.vertex));
    assert!(close(f(&v["angles"]["nonagesimal"]), (a.ascendant - 90.0).rem_euclid(360.0)));
    // Hourly by default, from one day before the moment to eight days after it.
    let v = ok(&s, &format!("/ascendant-timeline?{q}")).await;
    let list = v["ascendants"].as_array().unwrap();
    assert_eq!(list.len(), 9 * 24 + 1);
    assert!(close(f(&list[0]["jd"]), JD - 1.0) && close(f(&list[216]["jd"]), JD + 8.0));
    assert!(close(f(&list[24]["jd"]), JD) && close(f(&list[24]["lng"]), a.ascendant) && close(f(&v["points"]["mc"]), a.mc));
    let v = ok(&s, &format!("/ascendant-timeline?{q}&days=2&pdays=0&pd=4")).await;
    let list = v["ascendants"].as_array().unwrap();
    assert_eq!(list.len(), 9);
    assert!(close(f(&list[3]["lng"]), ascendant(JD + 0.75, geo)));
    for bad in ["pd=0", "days=-1", "days=1000000&pd=1000"] {
        assert_eq!(get(&s, &format!("/ascendant-timeline?{q}&{bad}")).await.0, StatusCode::BAD_REQUEST, "{bad}");
    }
    let v = ok(&s, &format!("/houses?{q}&hsys=P,U,w")).await;
    let sets = v["sets"].as_array().unwrap();
    assert_eq!(sets.iter().map(|x| x["system"].as_str().unwrap()).collect::<Vec<_>>(), ["P", "U", "W"]);
    assert!(close(f(&sets[0]["cusps"][1]), houses(JD, geo, HouseSystem::Placidus).cusps[1]));
    // `all` is every twelve-house system and then the Gauquelin sectors.
    let all = ok(&s, &format!("/houses?{q}&hsys=all")).await;
    let all = all["sets"].as_array().unwrap();
    assert_eq!(all.len(), HouseSystem::ALL.len() + 1);
    assert_eq!(all.last().unwrap()["system"], "G");
    // The 36 sectors run clockwise from the ascendant; every third cusp is a Placidus cusp.
    let v = ok(&s, &format!("/houses?{q}&hsys=g,P")).await;
    let (sectors, placidus) = (v["sets"][0]["cusps"].as_array().unwrap(), v["sets"][1]["cusps"].as_array().unwrap());
    assert_eq!((v["sets"][0]["system"].as_str(), v["sets"][0].get("name")), (Some("G"), None));
    assert_eq!((sectors.len(), placidus.len()), (36, 12));
    let core = gauquelin_sectors(JD, geo);
    for i in 0..36 {
        assert!(close(f(&sectors[i]), core.cusps[i]), "sector cusp {i}");
    }
    assert!(close(f(&sectors[0]), f(&v["angles"]["ascendant"])) && close(f(&sectors[9]), f(&v["angles"]["mc"])));
    assert!(close(f(&sectors[3]), f(&placidus[11])) && close(f(&sectors[33]), f(&placidus[1])));
    assert_eq!(ok(&s, &format!("/houses?{q}")).await["sets"][0]["system"], "W");
    // An ayanamsha moves the cusps back, and whole-sign houses to the sidereal sign of the ascendant.
    let tropical = ok(&s, &format!("/houses?{q}&hsys=P,W")).await;
    assert_eq!(tropical["sidereal"], false);
    assert!(tropical["ayanamsha"].is_null());
    let sidereal = ok(&s, &format!("/houses?{q}&hsys=P,W&aya=lh")).await;
    assert_eq!(sidereal["sidereal"], true);
    assert_eq!(sidereal["ayanamsha"]["key"], "lh");
    let offset = f(&sidereal["ayanamsha"]["value"]);
    assert!(close(f(&sidereal["angles"]["ascendant"]), f(&tropical["angles"]["ascendant"])));
    for i in 0..12 {
        let moved = (f(&tropical["sets"][0]["cusps"][i]) - offset).rem_euclid(360.0);
        assert!(close(f(&sidereal["sets"][0]["cusps"][i]), moved), "cusp {i}");
    }
    let first = ((f(&tropical["angles"]["ascendant"]) - offset).rem_euclid(360.0) / 30.0).floor() * 30.0;
    assert!(close(f(&sidereal["sets"][1]["cusps"][0]), first));
    assert!(close(f(&sidereal["sets"][1]["cusps"][3]), (first + 90.0).rem_euclid(360.0)));
    // The sectors move back with the rest.
    let (g0, g1) = (ok(&s, &format!("/houses?{q}&hsys=G")).await, ok(&s, &format!("/houses?{q}&hsys=G&aya=lh")).await);
    for i in [0, 9, 20, 35] {
        assert!(close(f(&g1["sets"][0]["cusps"][i]), (f(&g0["sets"][0]["cusps"][i]) - offset).rem_euclid(360.0)), "sector cusp {i}");
    }
    assert_eq!(get(&s, &format!("/houses?{q}&aya=nope")).await.0, StatusCode::BAD_REQUEST);

    let v = ok(&s, &format!("/ayanamsha?jd={JD}&aya=lh,tc")).await;
    assert!(close(f(&v["ayanamshas"][0]["value"]), s.eph.ayanamsha(JD, Ayanamsha::Lahiri).unwrap()));
    assert_eq!(v["ayanamshas"][1]["key"], "tc");
    assert!(ok(&s, &format!("/ayanamsha?jd={JD}")).await["ayanamshas"].as_array().unwrap().len() >= 17);

    let v = ok(&s, &format!("/rise-set?{q}&bodies=su,mo,hip:65474")).await;
    let sun = s.eph.day_transits(Body::Sun, JD, geo, RiseSetOptions::default()).unwrap();
    assert!(close(f(&v["bodies"][0]["rise"]["jd"]), sun.rise.unwrap().value()));
    assert_eq!(v["bodies"].as_array().unwrap().len(), 3);
    let upper = ok(&s, &format!("/rise-set?{q}&bodies=su&mode=0")).await;
    assert!(f(&upper["bodies"][0]["rise"]["jd"]) != sun.rise.unwrap().value());

    // Explicit rise/set options, on their own or on top of a mode.
    let geo_alt = GeoPos::new(56.1, -3.6, 100.0).unwrap();
    for (extra, opts, place) in [
        ("disc=upper", RiseSetOptions::upper_limb(), geo),
        ("disc=upper&refraction=0", RiseSetOptions::upper_limb().with_refraction(Refraction::Off), geo),
        ("mode=0&disc=lower&fixed=1", RiseSetOptions::default().with_disc(DiscAlignment::LowerLimb).with_fixed_disc(true), geo),
        ("twilight=civil", RiseSetOptions::twilight(Horizon::CivilTwilight), geo),
        ("twilight=nautical", RiseSetOptions::twilight(Horizon::NauticalTwilight), geo),
        ("twilight=astro", RiseSetOptions::twilight(Horizon::AstronomicalTwilight), geo),
        ("horizon=1.5", RiseSetOptions::default().with_horizon(Horizon::Altitude(1.5)), geo),
        ("pressure=900&temp=25", RiseSetOptions::default().with_refraction(Refraction::Atmosphere { pressure: 900.0, temperature: 25.0 }), geo),
        ("alt=100&dip=1", RiseSetOptions::default().with_dip(true), geo_alt),
        ("geoc=1&nolat=1", RiseSetOptions::default().with_geocentric(true).with_ignore_latitude(true), geo),
        ("hindu=1", RiseSetOptions::hindu_rising(), geo),
    ] {
        let expected = s.eph.day_transits(Body::Sun, JD, place, opts).unwrap().rise.unwrap().value();
        let v = ok(&s, &format!("/rise-set?{q}&bodies=su&{extra}")).await;
        assert!(close(f(&v["bodies"][0]["rise"]["jd"]), expected), "{extra}");
    }
    let v = ok(&s, &format!("/rise-set?{q}&bodies=su&twilight=civil&disc=upper")).await;
    assert_eq!((v["options"]["twilight"].as_str(), f(&v["options"]["horizon"]), v["options"]["disc"].as_str()), (Some("civil"), -6.0, Some("upper")));
    assert_eq!(ok(&s, &format!("/indian-day?{q}&hindu=1")).await["options"]["ignore_latitude"], true);

    let v = ok(&s, &format!("/indian-day?{q}")).await;
    let day = s.eph.indian_day(JD, geo, RiseSetOptions::default()).unwrap();
    assert_eq!((f(&v["rise"]["jd"]), v["ghati"].as_u64(), v["display"].as_str()), (day.rise_jd, Some(day.ghati() as u64), Some(day.to_ghati_string().as_str())));

    // Day by day: by default the day before the date and the 8 after it start.
    // The path over the place as events, from 12 hours before the local day to 12 hours
    // after it: 120 steps to a day, an event on each rising, setting and transit.
    let v = ok(&s, &format!("/rise-set-events?{q}&bodies=su,mo")).await;
    let day = ok(&s, &format!("/rise-set?{q}&bodies=su,mo")).await;
    let (from, to) = (f(&v["start_date"]["jd"]), f(&v["end_date"]["jd"]));
    assert!(v["num"] == 120 && close(to - from, 2.0) && close(f(&v["day_start"]["jd"]) - from, 0.5));
    for (body, plain) in v["bodies"].as_array().unwrap().iter().zip(day["bodies"].as_array().unwrap()) {
        let events = body["events"].as_array().unwrap();
        assert!(events.windows(2).all(|w| f(&w[1]["jd"]) > f(&w[0]["jd"])));
        let moon = body["key"] == "mo";
        let keys = if moon { vec!["jd", "type", "progress", "alt", "azi", "lng", "lat", "phase", "phase_minutes"] } else { vec!["jd", "type", "progress", "alt", "azi", "lng", "lat"] };
        assert!(events.iter().all(|e| e.as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>() == keys), "{}", body["key"]);
        // Each has its geocentric place in the zodiac.
        let target = if moon { Body::Moon } else { Body::Sun };
        let there = s.eph.calc_positions(&[target], f(&events[5]["jd"]), GeoPos::default(), astro_calc_core::CoordSystem::Ecliptic, Perspective::Geocentric).unwrap();
        assert!((f(&events[5]["lng"]) - there[0].lng).abs() < 1e-6 && (f(&events[5]["lat"]) - there[0].lat).abs() < 1e-6);
        let named: Vec<&Value> = events.iter().filter(|e| !e["type"].as_str().unwrap().ends_with("_progress")).collect();
        // It opens and closes on an event, just outside the span; no other event is outside it.
        let (first, last) = (events.first().unwrap(), events.last().unwrap());
        assert!(named[0] == first && named[named.len() - 1] == last, "{}", body["key"]);
        assert!(f(&first["jd"]) <= from && f(&last["jd"]) >= to);
        assert!(f(&named[1]["jd"]) > from && f(&named[named.len() - 2]["jd"]) < to);
        // Two days hold about eight events, in the order of the sky.
        assert!((8..=11).contains(&named.len()), "{}: {}", body["key"], named.len());
        for pair in named.windows(2) {
            let order = ["mc", "set", "ic", "rise"];
            let at = |e: &Value| order.iter().position(|k| e["type"] == *k).unwrap();
            assert_eq!(at(pair[1]), (at(pair[0]) + 1) % 4, "{}", body["key"]);
        }
        // The day's own events are among them, each where it belongs in the sky.
        for (name, check) in [("mc", 0), ("set", 1), ("rise", 2), ("ic", 3)] {
            let event = named.iter().find(|e| e["type"] == name && (f(&e["jd"]) - f(&plain[name]["jd"])).abs() < 1e-6);
            let event = event.unwrap_or_else(|| panic!("{} has no {name}", body["key"]));
            let (alt, azi) = (f(&event["alt"]), f(&event["azi"]));
            match check {
                0 => assert!((azi - 180.0).abs() < 0.5 && (alt - f(&plain["max_alt"])).abs() < 0.3, "{event}"),
                1 => assert!(alt.abs() < 1.5 && (180.0..360.0).contains(&azi), "{event}"),
                2 => assert!(alt.abs() < 1.5 && (0.0..180.0).contains(&azi), "{event}"),
                _ => assert!(azi.min(360.0 - azi) < 0.5, "{event}"),
            }
        }
        // Steps count up within a period, from the event that opened it.
        assert!(events.iter().all(|e| (e["progress"] == 0.0) == !e["type"].as_str().unwrap().ends_with("_progress")));
        assert!(f(&events[1]["progress"]) > 0.0 && f(&events[1]["progress"]) < f(&events[2]["progress"]));
        assert_eq!(events[1]["type"].as_str().unwrap(), format!("{}_progress", first["type"].as_str().unwrap()));
        // The steps are close to even: about twelve minutes each.
        assert!(events.windows(2).all(|w| (0.006..0.011).contains(&(f(&w[1]["jd"]) - f(&w[0]["jd"])))));
    }
    // With the Sun, the Moon has the phase in force and the minutes since it began.
    let (sun, moon) = (v["bodies"][0]["events"].as_array().unwrap(), v["bodies"][1]["events"].as_array().unwrap());
    for item in moon.iter().step_by(40) {
        let at = f(&item["jd"]);
        let apart = |body| s.eph.calc_longitude(body, at, GeoPos::default(), Perspective::Geocentric, None).unwrap().value;
        let elongation = (apart(Body::Moon) - apart(Body::Sun)).rem_euclid(360.0);
        assert_eq!(item["phase"].as_u64().unwrap(), (elongation / 90.0) as u64 + 1, "{item}");
        // The Moon gains about 12.2° a day on the Sun, give or take its changing speed.
        let since = f(&item["phase_minutes"]) / 1440.0;
        assert!(since >= 0.0 && ((elongation % 90.0) / since - 12.2).abs() < 2.0, "{item}");
    }
    assert!(f(&moon[1]["phase_minutes"]) > f(&moon[0]["phase_minutes"]) || moon[1]["phase"] != moon[0]["phase"]);
    assert!(sun[0].get("phase").is_none());
    // Without the Sun the Moon has neither; `aya` makes the longitudes sidereal.
    let alone = ok(&s, &format!("/rise-set-events?{q}&bodies=mo&aya=true_citra")).await;
    let first = &alone["bodies"][0]["events"][0];
    assert!(first.get("phase").is_none() && first.get("phase_minutes").is_none() && alone["sidereal"] == true);
    let shift = (f(&moon[0]["lng"]) - f(&first["lng"])).rem_euclid(360.0);
    assert!((shift - f(&alone["ayanamsha"]["value"])).abs() < 2e-3 && v["sidereal"] == false, "{shift}");

    // A body that neither rises nor sets has only its transits; `num` and `df` apply.
    let polar = ok(&s, &format!("/rise-set-events?jd={JD}&loc=78.2,15.6&bodies=su&num=24&df=iso")).await;
    let events = polar["bodies"][0]["events"].as_array().unwrap();
    let named: Vec<&str> = events.iter().map(|e| e["type"].as_str().unwrap()).filter(|t| !t.ends_with("_progress")).collect();
    assert!(named.len() >= 5 && named.iter().all(|t| *t == "mc" || *t == "ic") && named.windows(2).all(|w| w[0] != w[1]), "{named:?}");
    assert!((48..=72).contains(&events.len()), "{}", events.len());
    assert!(events[0]["utc"].as_str().unwrap().ends_with('Z') && events[0].get("jd").is_none());
    assert!(polar["start_date"]["jd"].is_number() && polar["day_start"]["jd"].is_number());
    assert_eq!(get(&s, &format!("/rise-set-events?{q}&num=1")).await.0, StatusCode::BAD_REQUEST);
    // Ghatis: sixty even steps from each rising to the next, the other events among them.
    assert!(v["interval"] == "even" && v["bodies"][0]["interval"] == "even");
    let g = ok(&s, &format!("/rise-set-events?{q}&bodies=su&interval=ghati")).await;
    assert!(g["interval"] == "ghati" && g["num"] == 60 && g["bodies"][0]["interval"] == "ghati");
    let events = g["bodies"][0]["events"].as_array().unwrap();
    let of = |name: &str| events.iter().filter(|e| e["type"] == name).collect::<Vec<_>>();
    let (rises, steps) = (of("rise"), of("rise_progress"));
    assert!(rises.len() >= 3 && steps.len() == (rises.len() - 1) * 59, "{} risings, {} steps", rises.len(), steps.len());
    assert!(events.first().unwrap()["type"] == "rise" && events.last().unwrap()["type"] == "rise");
    assert!((f(&rises[1]["jd"]) - f(&day["bodies"][0]["rise"]["jd"])).abs() < 1e-6 || (f(&rises[0]["jd"]) - f(&day["bodies"][0]["rise"]["jd"])).abs() < 1e-6);
    let ghati = (f(&rises[1]["jd"]) - f(&rises[0]["jd"])) / 60.0;
    let first_day: Vec<f64> = events.iter().filter(|e| e["type"].as_str().unwrap().starts_with("rise")).map(|e| f(&e["jd"])).take(61).collect();
    assert!(first_day.windows(2).all(|w| (w[1] - w[0] - ghati).abs() < 1e-9) && (ghati - 1.0 / 60.0).abs() < 2e-5);
    // Setting and the transits are events between the steps, each with its place in the day.
    assert!(of("set_progress").is_empty() && of("mc_progress").is_empty());
    let set = of("set")[0];
    let since = events.iter().filter(|e| e["type"] == "rise" && f(&e["jd"]) < f(&set["jd"])).next_back().unwrap();
    assert!((f(&set["progress"]) - (f(&set["jd"]) - f(&since["jd"])) / (ghati * 60.0)).abs() < 1e-3 && f(&set["progress"]) > 0.0);
    assert!(events.windows(2).all(|w| f(&w[1]["jd"]) >= f(&w[0]["jd"])));
    // Muhurtas: fifteen to the day and fifteen to the night, of different lengths.
    let m = ok(&s, &format!("/rise-set-events?{q}&bodies=su&interval=muhurta")).await;
    let events = m["bodies"][0]["events"].as_array().unwrap();
    let dividers: Vec<&Value> = events.iter().filter(|e| e["type"] == "rise" || e["type"] == "set").collect();
    for pair in dividers.windows(2) {
        let between = events.iter().filter(|e| e["type"].as_str().unwrap().ends_with("_progress") && f(&e["jd"]) > f(&pair[0]["jd"]) && f(&e["jd"]) < f(&pair[1]["jd"]));
        let within: Vec<&Value> = between.collect();
        assert_eq!(within.len(), 14, "{}", pair[0]);
        assert!(within.iter().all(|e| e["type"].as_str().unwrap() == format!("{}_progress", pair[0]["type"].as_str().unwrap())));
        let muhurta = (f(&pair[1]["jd"]) - f(&pair[0]["jd"])) / 15.0;
        assert!((f(&within[0]["jd"]) - f(&pair[0]["jd"]) - muhurta).abs() < 1e-9);
    }
    assert!(dividers.len() >= 5 && dividers.windows(2).all(|w| w[0]["type"] != w[1]["type"]));
    // `num` cuts each finer, in whole multiples; a body that does not rise falls back to even steps.
    let fine = ok(&s, &format!("/rise-set-events?{q}&bodies=su&interval=ghati&num=120")).await;
    assert_eq!(fine["bodies"][0]["events"].as_array().unwrap().iter().filter(|e| e["type"] == "rise_progress").count(), (rises.len() - 1) * 119);
    assert_eq!(get(&s, &format!("/rise-set-events?{q}&interval=ghati&num=100")).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(get(&s, &format!("/rise-set-events?{q}&interval=nope")).await.0, StatusCode::BAD_REQUEST);
    let polar = ok(&s, &format!("/rise-set-events?jd={JD}&loc=78.2,15.6&bodies=su&interval=ghati")).await;
    assert!(polar["interval"] == "ghati" && polar["bodies"][0]["interval"] == "even");
    assert!(polar["bodies"][0]["events"].as_array().unwrap().len() > 200);

    let v = ok(&s, &format!("/rise-sets?{q}")).await;
    assert_eq!((f(&v["days"]), f(&v["pdays"])), (8.0, 1.0));
    let keys: Vec<_> = v["bodies"].as_array().unwrap().iter().map(|b| b["key"].as_str().unwrap()).collect();
    assert_eq!(keys, ["su", "mo", "me", "ve", "ma", "ju", "sa"]);
    for (i, day) in v["bodies"][1]["days"].as_array().unwrap().iter().enumerate() {
        let d = s.eph.day_transits(Body::Moon, JD + (i as f64 - 1.0), geo, RiseSetOptions::default()).unwrap();
        assert!(close(f(&day["day_start"]), d.day_start.value()));
        assert_eq!(day["rise"].as_f64(), d.rise.map(JdUt::value));
        assert_eq!(day["ic"].as_f64(), d.ic.map(JdUt::value));
        // serde_json may parse a float one unit off in its last bit.
        assert!((f(&day["alt_min"]) - d.min_alt.unwrap()).abs() < 1e-12 && (f(&day["alt_max"]) - d.max_alt.unwrap()).abs() < 1e-12);
    }
    assert_eq!(v["bodies"][1]["days"].as_array().unwrap().len(), 9);
    // Explicit span and options, applied to every day.
    let v = ok(&s, &format!("/rise-sets?{q}&bodies=su&days=3&pdays=0&disc=upper")).await;
    let days = v["bodies"][0]["days"].as_array().unwrap();
    assert_eq!(days.len(), 3);
    let last = s.eph.day_transits(Body::Sun, JD + 2.0, geo, RiseSetOptions::upper_limb()).unwrap();
    assert!(close(f(&days[2]["set"]), last.set.unwrap().value()));
    assert_eq!(f(&days[1]["day_start"]) - f(&days[0]["day_start"]), 1.0);
    // Near the pole the Sun neither rises nor sets in midwinter: the times are null.
    let v = ok(&s, &format!("/rise-sets?jd={JD}&loc=78.2,15.6&bodies=su&days=1&pdays=0")).await;
    let day = &v["bodies"][0]["days"][0];
    assert!(day["rise"].is_null() && day["set"].is_null() && day["mc"].is_number(), "{day}");

    // Transposed: a body's place at a historic moment, carried onto the sky of the date.
    let source = JD - 12_345.25;
    let h_geo = GeoPos::new(13.1, 80.3, 0.0).unwrap();
    let v = ok(&s, &format!("/transposed-transits?{q}&h_jd={source}&bodies=su,mo&days=2&refraction=off")).await;
    assert_eq!((f(&v["days"]), f(&v["pdays"]), f(&v["horizon_alt"]), v["ps"].as_str()), (2.0, 0.0, 0.0, Some("geocentric")));
    assert_eq!((f(&v["date"]["jd"]), f(&v["historic_date"]["jd"]), f(&v["geo"]["lat"])), (JD, source, geo.lat));
    // Geocentric: no historic place, and no chart angles.
    assert!(v["historic_geo"].is_null() && v.get("points").is_none() && v.get("historic_points").is_none());
    let natal = s.eph.calc_positions(&[Body::Sun, Body::Moon], source, GeoPos::default(), CoordSystem::Ecliptic, Perspective::Geocentric).unwrap();
    let start = local_day_start(JD, geo.lng);
    for (item, pos) in v["bodies"].as_array().unwrap().iter().zip(&natal) {
        assert_eq!((item["key"].as_str(), item["source"].as_str()), (Some(format!("tp:{}", pos.body).as_str()), Some(pos.body.to_string().as_str())));
        assert!(close(f(&item["lng"]), pos.lng) && close(f(&item["lat"]), pos.lat));
        let want = transposed_point_transit_days(pos, start, geo, 0.0, 2);
        for (day, d) in item["days"].as_array().unwrap().iter().zip(&want) {
            assert!(close(f(&day["day_start"]), d.start.value()) && close(f(&day["mc"]), d.mc.value()) && close(f(&day["ic"]), d.ic.value()));
            assert!(close(f(&day["rise"]), d.rise.unwrap().value()) && close(f(&day["set"]), d.set.unwrap().value()));
        }
    }
    // On the ecliptic and without refraction, the point rises as the ascendant.
    let v = ok(&s, &format!("/transposed-transits?{q}&h_jd={source}&bodies=mo&refraction=off&nolat=1")).await;
    let rise = f(&v["bodies"][0]["days"][0]["rise"]);
    assert!((ascendant(rise, geo) - natal[1].lng).abs() < 1e-6 && f(&v["bodies"][0]["lat"]) == 0.0);
    // A historic place makes it topocentric and adds the chart angles of both moments.
    let v = ok(&s, &format!("/transposed-transits?{q}&h_jd={source}&h_loc=13.1,80.3&bodies=mo")).await;
    assert_eq!((v["ps"].as_str(), f(&v["historic_geo"]["lng"])), (Some("topocentric"), 80.3));
    assert!(f(&v["horizon_alt"]) < -0.5 && (f(&v["bodies"][0]["lng"]) - natal[1].lng).abs() > 0.01);
    assert!(close(f(&v["points"]["ascendant"]), ascendant(JD, geo)) && close(f(&v["historic_points"]["ascendant"]), ascendant(source, h_geo)));
    assert!(v["historic_points"]["mc"].is_number() && v["points"]["vertex"].is_number());
    // The parts of the historic place can be given one by one, and ps=geo sets it aside.
    let parts = ok(&s, &format!("/transposed-transits?{q}&h_jd={source}&h_lat=13.1&h_lng=80.3&bodies=mo")).await;
    assert_eq!(parts["bodies"], v["bodies"]);
    let set_aside = ok(&s, &format!("/transposed-transits?{q}&h_jd={source}&h_loc=13.1,80.3&bodies=mo&ps=geo")).await;
    assert!(close(f(&set_aside["bodies"][0]["lng"]), natal[1].lng) && set_aside.get("points").is_none());

    // Positions: every coordinate system at once, as the core gives them.
    let v = ok(&s, &format!("/transposed-positions?{q}&h_jd={source}&h_loc=13.1,80.3&bodies=su,mo,ma")).await;
    let bodies = [Body::Sun, Body::Moon, Body::Mars];
    let want = s.eph.calc_transposed_positions(&bodies, JD, source, geo, h_geo, Perspective::Topocentric).unwrap();
    assert_eq!((v["ps"].as_str(), f(&v["historic_date"]["jd"]), f(&v["historic_geo"]["lat"])), (Some("topocentric"), source, 13.1));
    assert!(close(f(&v["points"]["ascendant"]), ascendant(JD, geo)) && close(f(&v["historic_points"]["ascendant"]), ascendant(source, h_geo)));
    for ((item, p), body) in v["bodies"].as_array().unwrap().iter().zip(&want).zip(bodies) {
        assert_eq!((item["key"].as_str(), item["source"].as_str()), (Some(format!("tp:{body}").as_str()), Some(body.to_string().as_str())));
        for (key, value) in [("lng", p.lng), ("lat", p.lat), ("ras", p.ras), ("dcl", p.dcl), ("azi", p.azi), ("alt", p.alt), ("azi_speed", p.azi_speed), ("alt_speed", p.alt_speed), ("dist", p.dist)] {
            assert!(close(f(&item[key]), value), "{body} {key}");
        }
        assert_eq!((f(&item["lng_speed"]), f(&item["ras_speed"]), f(&item["dist_speed"])), (0.0, 0.0, 0.0));
    }
    // The default bodies, seen from the centre of the Earth when no historic place is given.
    let v = ok(&s, &format!("/transposed-positions?{q}&h_dt=1962-03-28T05:25:00&df=iso")).await;
    let keys: Vec<_> = v["bodies"].as_array().unwrap().iter().map(|b| b["source"].as_str().unwrap()).collect();
    assert_eq!(keys, ["su", "mo", "me", "ve", "ma", "ju", "sa"]);
    assert!(v["ps"].as_str() == Some("geocentric") && v["historic_geo"].is_null() && v.get("points").is_none());
    assert!(v["historic_date"]["utc"].as_str().unwrap().starts_with("1962-03-28T05:25:00"));

    let v = ok(&s, &format!("/pheno?jd={JD}&bodies=ve,ce")).await;
    assert!(close(f(&v["bodies"][0]["magnitude"]), s.eph.phenomena(Body::Venus, JD).unwrap().magnitude));
    // Venus spins backwards; Ceres has no known rotation axis, so no tilt.
    assert!((f(&v["bodies"][0]["tilt"]) - 177.36).abs() < 0.02);
    assert!(v["bodies"][1].get("tilt").is_none());

    // Extended positions with phenomena: the same positions, with `pheno` where it applies.
    let q = format!("jd={JD}&loc=56.1,-3.6&ps=topo&bodies=su,mo,ma,ra");
    let plain = ok(&s, &format!("/extended-positions?{q}")).await;
    let with = ok(&s, &format!("/extended-pheno?{q}")).await;
    assert_eq!(ok(&s, &format!("/extended-positions?{q}&pheno=1")).await["bodies"], with["bodies"]);
    for (a, b) in plain["bodies"].as_array().unwrap().iter().zip(with["bodies"].as_array().unwrap()) {
        assert!(a.get("pheno").is_none());
        let mut stripped = b.clone();
        stripped.as_object_mut().unwrap().remove("pheno");
        assert_eq!(&stripped, a);
        assert_eq!(b.get("pheno").is_some(), b["key"] != "ra", "{}", b["key"]);
    }
    let mars = &with["bodies"][2]["pheno"];
    assert!(mars.get("key").is_none());
    assert!((f(&mars["tilt"]) - 25.19).abs() < 0.02);
    for field in ["phase_angle", "illuminated", "elongation", "diameter", "magnitude"] {
        assert!(mars[field].is_number(), "{field}");
    }
    // Seen from the Sun there are no phenomena; with two perspectives only the Earth's block has them.
    let helio = ok(&s, &format!("/extended-pheno?jd={JD}&ps=helio&bodies=ea,ma")).await;
    assert!(helio["bodies"].as_array().unwrap().iter().all(|b| b.get("pheno").is_none()));
}

#[tokio::test]
async fn solar_time() {
    let Some(s) = state() else { return };
    let geo = GeoPos::new(56.1, -3.6, 0.0).unwrap();
    let q = format!("jd={JD}&loc=56.1,-3.6");
    let v = ok(&s, &format!("/solar-time?{q}")).await;
    // The core's answers, as they are.
    let day = s.eph.sun_moon_transits(JD, geo, RiseSetOptions::default()).unwrap();
    let noon = s.eph.solar_noon(JD, geo).unwrap().value.value();
    assert!(close(f(&v["solar_noon"]["jd"]), noon) && close(f(&v["day_start"]["jd"]), day.day_start().value()));
    assert!(close(f(&v["equation_of_time"]), s.eph.equation_of_time(JD).unwrap().value));
    assert!(close(f(&v["apparent_solar_time"]), s.eph.apparent_solar_time(JD, geo).unwrap().value));
    // 11:25 UTC at 3.6° west on 12 January: 11:10:36 by the mean sun, and the real Sun is
    // eight minutes behind it, so not yet noon by either.
    assert!((f(&v["mean_solar_time"]) - (11.0 + 10.6 / 60.0)).abs() < 1e-6);
    assert!((f(&v["equation_of_time"]) + 8.2).abs() < 0.2, "{}", v["equation_of_time"]);
    assert!((f(&v["apparent_solar_time"]) - f(&v["mean_solar_time"]) - f(&v["equation_of_time"]) / 60.0).abs() < 1e-3);
    assert!(f(&v["solar_noon"]["jd"]) > JD && v["is_day_time"] == true);
    // The Sun and the Moon, each as `/rise-set` gives it.
    let alone = ok(&s, &format!("/rise-set?{q}&bodies=su,mo")).await;
    for (i, key) in ["su", "mo"].into_iter().enumerate() {
        assert_eq!(v["bodies"][i]["key"], key);
        for field in ["prev_set", "rise", "mc", "set", "ic", "next_rise", "min_alt", "max_alt"] {
            assert_eq!(v["bodies"][i][field], alone["bodies"][i][field], "{key} {field}");
        }
    }
    assert!(close(f(&v["bodies"][0]["mc"]["jd"]), day.sun.mc.unwrap().value()) && (f(&v["bodies"][0]["mc"]["jd"]) - noon).abs() < 1e-5);
    // The rise/set options apply, and listed times are written as `df` asks.
    let upper = ok(&s, &format!("/solar-time?{q}&disc=upper&df=iso")).await;
    assert_eq!(upper["options"]["disc"], "upper");
    // Mean noon 3.6° west is 12:14:24 UTC; the Sun is eight minutes late.
    assert_eq!(upper["solar_noon"]["utc"], "1996-01-12T12:22:30Z");
    assert_eq!(upper["bodies"][0]["rise"].as_object().unwrap().keys().collect::<Vec<_>>(), ["utc"]);
    // In the polar night there is still a noon, and it is not day.
    let polar = ok(&s, &format!("/solar-time?jd={JD}&loc=78.2,15.6")).await;
    assert!(polar["solar_noon"]["jd"].is_number() && polar["is_day_time"] == false && polar["bodies"][0]["rise"].is_null());
    assert!(f(&polar["bodies"][0]["max_alt"]) < 0.0);
    assert_eq!(get(&s, &format!("/solar-time?jd={JD}")).await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn timelines_from_solar_noon_and_midnight() {
    let Some(s) = state() else { return };
    let geo = GeoPos::new(56.1, -3.6, 0.0).unwrap();
    let noon = s.eph.last_solar_noon(JD, geo).unwrap().value.value();
    let next_noon = s.eph.next_solar_noon(JD, geo).unwrap().value.value();
    // 11:25 UTC is before that day's solar noon (12:22), so the noon in force is the day before's.
    assert!(noon < JD && JD - noon > 0.9 && (next_noon - noon - 1.0).abs() < 0.001);
    let at = |jd: f64, extra: &'static str| {
        let s = s.clone();
        async move { ok(&s, &format!("/timeline?jd={jd}&loc=56.1,-3.6&bodies=su,mo&days=2&pd=4{extra}")).await }
    };
    let v = at(JD, "&ref=mc").await;
    assert_eq!(v["ref"], "mc");
    assert!(close(f(&v["date"]["jd"]), noon) && close(f(&v["start_date"]["jd"]), noon) && close(f(&v["next_ref_date"]["jd"]), next_noon));
    assert!(close(f(&v["bodies"][0]["items"][0]["jd"]), noon) && close(f(&v["bodies"][0]["items"][4]["jd"]), noon + 1.0));
    assert!(v["date"]["utc"].as_str().unwrap().starts_with("1996-01-11T12:22"), "{}", v["date"]["utc"]);
    // The same answer, whole, from any moment of that solar day; a new one after the next noon.
    assert_eq!(at(noon + 0.001, "&ref=mc").await, v);
    assert_eq!(at(next_noon - 0.001, "&ref=mc").await, v);
    assert_eq!(at(JD, "&ref=noon").await, v);
    let after = at(next_noon + 0.001, "&ref=mc").await;
    assert!(close(f(&after["date"]["jd"]), next_noon) && after != v);
    // It is the series the plain request gives from that moment.
    let plain = at(noon, "").await;
    assert_eq!((&plain["bodies"], &plain["date"]), (&v["bodies"], &v["date"]));
    assert!(plain["ref"].is_null() && plain["next_ref_date"].is_null());
    // Solar midnight: the one that began this solar day, half a day before its noon.
    let midnight = s.eph.last_solar_midnight(JD, geo).unwrap().value.value();
    let m = at(JD, "&ref=ic").await;
    assert_eq!(m["ref"], "ic");
    assert!(close(f(&m["date"]["jd"]), midnight) && JD - midnight < 0.5 && close(f(&m["next_ref_date"]["jd"]), s.eph.next_solar_midnight(JD, geo).unwrap().value.value()));
    assert_eq!(at(JD + 0.3, "&ref=midnight").await, m);
    // The ascendant's timeline: its span and its points move with the moment.
    let asc = |jd: f64, extra: &'static str| {
        let s = s.clone();
        async move { ok(&s, &format!("/ascendant-timeline?jd={jd}&loc=56.1,-3.6&days=1&pdays=1&pd=4{extra}")).await }
    };
    let a = asc(JD, "&ref=mc").await;
    assert!(close(f(&a["date"]["jd"]), noon) && close(f(&a["start_date"]["jd"]), noon - 1.0) && close(f(&a["ascendants"][4]["jd"]), noon));
    assert!(close(f(&a["points"]["ascendant"]), astro_calc_core::ascendant(noon, geo)) && a["ref"] == "mc");
    assert_eq!(asc(JD + 0.02, "&ref=mc").await, a);
    assert!(asc(JD, "").await["ref"].is_null());
    // A place is needed, and only the two references are known.
    assert_eq!(get(&s, &format!("/timeline?jd={JD}&bodies=su&days=1&ref=mc")).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(get(&s, &format!("/timeline?jd={JD}&loc=56.1,-3.6&bodies=su&days=1&ref=sunrise")).await.0, StatusCode::BAD_REQUEST);
    // Near the date line the reference is still the last crossing, whatever the calendar says.
    let auckland = GeoPos::new(-36.85, 174.76, 0.0).unwrap();
    let nz = ok(&s, &format!("/timeline?jd={JD}&loc=-36.85,174.76&bodies=su&days=1&ref=mc")).await;
    let nz_noon = s.eph.last_solar_noon(JD, auckland).unwrap().value.value();
    assert!(close(f(&nz["date"]["jd"]), nz_noon) && JD - nz_noon > 0.0 && JD - nz_noon < 1.0);
    assert!(nz["date"]["utc"].as_str().unwrap().starts_with("1996-01-12T00:2"), "{}", nz["date"]["utc"]);
}

#[tokio::test]
async fn transits_from_solar_noon_and_midnight() {
    let Some(s) = state() else { return };
    let geo = GeoPos::new(56.1, -3.6, 0.0).unwrap();
    let q = format!("jd={JD}&loc=56.1,-3.6");
    let midnight = s.eph.last_solar_midnight(JD, geo).unwrap().value.value();
    let noon = s.eph.last_solar_noon(JD, geo).unwrap().value.value();
    let times = |v: &Value| -> Vec<f64> { v.as_array().unwrap().iter().map(|d| f(&d["day_start"])).collect() };

    // Day by day from solar midnight: each day begins at one, and they are the Sun's own
    // midnights, a little under or over 24 hours apart.
    let v = ok(&s, &format!("/rise-sets?{q}&bodies=su,mo&days=3&pdays=2&ref=ic")).await;
    assert_eq!(v["ref"], "ic");
    let starts = times(&v["bodies"][0]["days"]);
    assert_eq!(starts.len(), 5);
    assert!(close(starts[2], midnight) && close(f(&v["date"]["jd"]), midnight));
    for (i, start) in starts.iter().enumerate() {
        // Half a day in, the last solar midnight is the day's own start.
        assert!(close(*start, s.eph.last_solar_midnight(start + 0.5, geo).unwrap().value.value()), "day {i}");
        let sun = &v["bodies"][0]["days"][i];
        // The Sun's lower transit is the start itself; the rest follow within the day, in order.
        assert!(close(f(&sun["ic"]), *start));
        assert!(f(&sun["rise"]) > *start && f(&sun["mc"]) > f(&sun["rise"]) && f(&sun["set"]) > f(&sun["mc"]) && f(&sun["set"]) < start + 1.0);
        assert!((f(&sun["mc"]) - start - 0.5).abs() < 0.001 && f(&sun["alt_max"]) > 0.0 && f(&sun["alt_min"]) < 0.0);
        // The Moon's day begins at the same moment, and its events come after it.
        let moon = &v["bodies"][1]["days"][i];
        assert!(close(f(&moon["day_start"]), *start) && f(&moon["mc"]) > *start && f(&moon["ic"]) > *start);
        let expected = s.eph.next_transit(Body::Moon, *start, geo, TransitEvent::Rise, RiseSetOptions::default(), 2.0).unwrap().value.unwrap().value();
        assert!(close(f(&moon["rise"]), expected));
    }
    assert!(starts.windows(2).all(|w| (w[1] - w[0] - 1.0).abs() < 0.0005 && w[1] - w[0] != 1.0));
    assert!(close(f(&v["start_date"]["jd"]), starts[0]) && (f(&v["end_date"]["jd"]) - starts[4] - 1.0).abs() < 0.0005);
    assert!(close(f(&v["next_ref_date"]["jd"]), s.eph.next_solar_midnight(JD, geo).unwrap().value.value()));
    // The same answer all through the solar day.
    assert_eq!(ok(&s, &format!("/rise-sets?jd={}&loc=56.1,-3.6&bodies=su,mo&days=3&pdays=2&ref=ic", midnight + 0.9)).await, v);
    // From solar noon: the Sun's upper transit is the start, and its midnight comes half a day on.
    let n = ok(&s, &format!("/rise-sets?{q}&bodies=su&days=2&pdays=0&ref=mc")).await;
    let day = &n["bodies"][0]["days"][0];
    assert!(close(f(&day["day_start"]), noon) && close(f(&day["mc"]), noon) && (f(&day["ic"]) - noon - 0.5).abs() < 0.001);
    assert!(f(&day["set"]) > noon && f(&day["set"]) < f(&day["ic"]) && f(&day["rise"]) > f(&day["ic"]));
    // Without `ref` the days are still the local mean days.
    let plain = ok(&s, &format!("/rise-sets?{q}&bodies=su&days=1&pdays=0")).await;
    assert!(plain["ref"].is_null() && close(f(&plain["bodies"][0]["days"][0]["day_start"]), local_day_start(JD, geo.lng)));

    // The path of events: the day it is built round begins at the reference.
    let e = ok(&s, &format!("/rise-set-events?{q}&bodies=su&num=24&ref=mc")).await;
    assert_eq!(e["ref"], "mc");
    assert!(close(f(&e["day_start"]["jd"]), noon) && close(f(&e["date"]["jd"]), noon));
    assert!(close(f(&e["start_date"]["jd"]), noon - 0.5) && close(f(&e["end_date"]["jd"]), noon + 1.5));
    let events = e["bodies"][0]["events"].as_array().unwrap();
    assert!(events.iter().any(|item| item["type"] == "mc" && (f(&item["jd"]) - noon).abs() < 1e-5));
    assert_eq!(ok(&s, &format!("/rise-set-events?jd={}&loc=56.1,-3.6&bodies=su&num=24&ref=mc", noon + 0.7)).await, e);
    let em = ok(&s, &format!("/rise-set-events?{q}&bodies=su&num=24&ref=ic")).await;
    assert!(close(f(&em["day_start"]["jd"]), midnight));

    // Transposed points: their days begin at the solar midnights too.
    let t = ok(&s, &format!("/transposed-transits?{q}&h_jd=2440000&bodies=su,mo&days=2&pdays=1&ref=ic")).await;
    assert_eq!(t["ref"], "ic");
    let t_starts = times(&t["bodies"][0]["days"]);
    assert_eq!(t_starts.len(), 3);
    assert!(close(t_starts[1], midnight) && close(f(&t["date"]["jd"]), midnight) && close(t_starts[0], starts[1]) && close(t_starts[2], starts[3]));
    assert!(f(&t["bodies"][0]["days"][1]["mc"]) > midnight && f(&t["bodies"][0]["days"][1]["mc"]) < midnight + 1.0);
    assert_eq!(ok(&s, &format!("/transposed-transits?jd={}&loc=56.1,-3.6&h_jd=2440000&bodies=su,mo&days=2&pdays=1&ref=ic", midnight + 0.4)).await, t);
    let t_plain = ok(&s, &format!("/transposed-transits?{q}&h_jd=2440000&bodies=su&days=1")).await;
    assert!(t_plain["ref"].is_null() && close(f(&t_plain["bodies"][0]["days"][0]["day_start"]), local_day_start(JD, geo.lng)));
    // Unknown references are refused everywhere.
    for path in ["/rise-sets", "/rise-set-events", "/transposed-transits"] {
        assert_eq!(get(&s, &format!("{path}?{q}&h_jd=2440000&ref=dawn")).await.0, StatusCode::BAD_REQUEST, "{path}");
    }
}

#[tokio::test]
async fn events_and_series() {
    let Some(s) = state() else { return };
    let v = ok(&s, &format!("/stations?jd={JD}&bodies=me,ma&num=5&before=2")).await;
    let mercury = &v["bodies"][0];
    assert_eq!((mercury["key"].as_str(), mercury["retrograde"].as_bool()), (Some("me"), Some(true)));
    assert_eq!(mercury["stations"].as_array().unwrap().len(), 7);
    let live = s.eph.next_stations(Body::Mercury, JD, 5, 2).unwrap();
    for (got, want) in mercury["stations"].as_array().unwrap().iter().zip(&live.stations) {
        assert_eq!(got["type"], want.kind().key());
        assert!((f(&got["jd"]) - want.jd()).abs() < 1e-4);
    }
    let ranged = ok(&s, &format!("/stations?jd={JD}&bodies=me&days=365")).await;
    assert!((10..=14).contains(&ranged["bodies"][0]["stations"].as_array().unwrap().len()));
    assert_eq!(ok(&s, &format!("/stations?jd={JD}")).await["bodies"].as_array().unwrap().len(), 8);

    let v = ok(&s, &format!("/moon-phases?jd={JD}&num=6")).await;
    let phases = v["phases"].as_array().unwrap();
    assert_eq!(phases.len(), 6);
    assert!(close(f(&phases[0]["jd"]), s.eph.next_moon_phase(JD).unwrap().jd.value()));
    assert!(phases.windows(2).all(|w| f(&w[1]["jd"]) - f(&w[0]["jd"]) > 6.0));
    let month = ok(&s, &format!("/moon-phases?jd={JD}&days=30")).await;
    assert!((3..=5).contains(&month["phases"].as_array().unwrap().len()));
    let topo = ok(&s, &format!("/moon-phases?jd={JD}&num=1&ps=topo&loc=56.1,-3.6")).await;
    assert!((f(&topo["phases"][0]["jd"]) - f(&phases[0]["jd"])).abs() > 1e-4);
    // Each phase has one time, its number and the Moon's longitude: no name, no other time.
    let first = phases[0].as_object().unwrap();
    assert_eq!(first.keys().map(String::as_str).collect::<Vec<_>>(), ["jd", "phase", "lng"]);
    let moon = s.eph.calc_longitude(Body::Moon, f(&phases[0]["jd"]), GeoPos::default(), Perspective::Geocentric, None).unwrap().value;
    assert!((f(&phases[0]["lng"]) - moon).abs() < 1e-6);
    // At the new moon the Moon is at the Sun's longitude; at the full moon, opposite it.
    for phase in phases {
        let sun = s.eph.calc_longitude(Body::Sun, f(&phase["jd"]), GeoPos::default(), Perspective::Geocentric, None).unwrap().value;
        let apart = (f(&phase["lng"]) - sun).rem_euclid(360.0);
        let want = (phase["phase"].as_f64().unwrap() - 1.0) * 90.0;
        assert!(((apart - want + 180.0).rem_euclid(360.0) - 180.0).abs() < 0.01, "{phase}");
    }
    // `df` picks the form of the time.
    let iso = ok(&s, &format!("/moon-phases?jd={JD}&num=1&df=iso")).await;
    assert!(iso["phases"][0]["utc"].as_str().unwrap().ends_with('Z') && iso["phases"][0].get("jd").is_none());
    let unix = ok(&s, &format!("/moon-phases?jd={JD}&num=1&df=unix")).await;
    assert!(unix["phases"][0]["unix"].is_number() && unix["phases"][0].get("jd").is_none() && unix["phases"][0].get("utc").is_none());
    assert_eq!(get(&s, &format!("/moon-phases?jd={JD}&df=nope")).await.0, StatusCode::BAD_REQUEST);
    // The same choice applies wherever a response lists bare Julian Days.
    for (path, list, field) in [
        (format!("/timeline?jd={JD}&bodies=su&days=1&pd=2"), "/bodies/0/items/0", ""),
        (format!("/ascendant-timeline?jd={JD}&loc=56.1,-3.6&days=1&pdays=0&pd=24"), "/ascendants/0", ""),
        (format!("/nakshatras?jd={JD}&bodies=mo&num=3"), "/bodies/0/items/0", "start_"),
        (format!("/nakshatra?jd={JD}&bodies=mo"), "/bodies/0", "end_"),
        (format!("/dasha?jd={JD}"), "/periods/0", "start_"),
    ] {
        let plain = ok(&s, &path).await;
        let jd = f(&plain.pointer(list).unwrap_or_else(|| panic!("{path}: no {list}"))[format!("{field}jd")]);
        let iso = ok(&s, &format!("{path}&df=iso")).await;
        let item = iso.pointer(list).unwrap();
        assert!(item.get(format!("{field}jd")).is_none(), "{path}");
        assert!(item[format!("{field}utc")].as_str().is_some_and(|t| t.ends_with('Z')), "{path}: {item}");
        let unix = ok(&s, &format!("{path}&df=unix")).await;
        let secs = unix.pointer(list).unwrap()[format!("{field}unix")].as_f64().unwrap_or_else(|| panic!("{path}: no unix time"));
        assert!((secs - (jd - 2_440_587.5) * 86_400.0).abs() < 1.0, "{path}");
        // The date of the request stays whole.
        assert!(iso["date"]["jd"].is_number() && iso["date"]["utc"].is_string(), "{path}");
        assert_eq!(iso["date"], plain["date"], "{path}");
    }
    // With an ayanamsha the longitude is sidereal.
    let sid = ok(&s, &format!("/moon-phases?jd={JD}&num=1&aya=true_citra")).await;
    assert!((f(&sid["phases"][0]["lng"]) - (f(&phases[0]["lng"]) - f(&sid["ayanamsha"]["value"])).rem_euclid(360.0)).abs() < 2e-3);

    // Tithis: the list opens with the one in force and runs for a lunar month by default.
    let v = ok(&s, &format!("/tithis?jd={JD}")).await;
    let tithis = v["tithis"].as_array().unwrap();
    assert_eq!((tithis.len(), v["ps"].as_str()), (30, Some("geocentric")));
    assert_eq!(tithis[0]["num"], v["tithi"]["num"]);
    assert!(f(&tithis[0]["jd"]) <= JD && f(&tithis[1]["jd"]) > JD);
    assert!(close(f(&tithis[1]["jd"]), s.eph.next_tithi(JD).unwrap().jd.value()));
    // Each has the Moon's longitude as it begins: the Sun's plus 12° for each tithi gone by.
    for tithi in tithis {
        let sun = s.eph.calc_longitude(Body::Sun, f(&tithi["jd"]), GeoPos::default(), Perspective::Geocentric, None).unwrap().value;
        let ahead = (f(&tithi["lng"]) - sun).rem_euclid(360.0);
        let want = (tithi["num"].as_f64().unwrap() - 1.0) * 12.0;
        assert!(((ahead - want + 180.0).rem_euclid(360.0) - 180.0).abs() < 0.01, "{tithi}");
    }
    let sid = ok(&s, &format!("/tithis?jd={JD}&aya=true_citra&karanas=1")).await;
    assert!(sid["sidereal"] == true && sid["karanas"][0]["lng"].is_number() && v["sidereal"] == false);
    for pair in tithis.windows(2) {
        assert_eq!(pair[1]["num"].as_u64().unwrap(), pair[0]["num"].as_u64().unwrap() % 30 + 1);
    }
    // The 1st and the 16th begin at the new and the full moon.
    let phases = ok(&s, &format!("/moon-phases?jd={JD}&days=31")).await;
    for phase in phases["phases"].as_array().unwrap() {
        let same = tithis.iter().find(|t| t["phase_offset"] == 0 && t["phase"] == phase["phase"]);
        match phase["phase"].as_u64() {
            Some(1 | 3) => assert!((f(&same.unwrap()["jd"]) - f(&phase["jd"])).abs() < 1e-6, "{phase}"),
            _ => assert!(same.is_none()),
        }
    }
    // Each has the phase in force as it begins; the 1st and the 16th alone begin at one.
    for tithi in tithis {
        let num = tithi["num"].as_u64().unwrap();
        assert_eq!(tithi["phase"].as_u64().unwrap(), (num - 1) * 12 / 90 + 1, "{tithi}");
        // Its offset is in karanas, two to a tithi: even in the 1st and 3rd phases, odd in the others.
        assert_eq!(tithi["phase_offset"].as_u64().unwrap(), (num - 1) * 2 % 15, "{tithi}");
    }
    // The quarters fall within a tithi: they are listed apart, each as `/moon-phases` has it.
    let between = v["phases"].as_array().unwrap();
    assert_eq!(between.iter().map(|p| p["phase"].as_u64().unwrap()).collect::<std::collections::BTreeSet<_>>(), [2, 4].into());
    for quarter in between {
        assert_eq!(quarter.as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>(), ["jd", "phase", "lng"]);
        let same = phases["phases"].as_array().unwrap().iter().find(|p| p["phase"] == quarter["phase"] && (f(&p["jd"]) - f(&quarter["jd"])).abs() < 1e-6);
        assert!(same.is_some() || f(&quarter["jd"]) < JD, "{quarter}");
        let within = tithis.iter().rfind(|t| f(&t["jd"]) <= f(&quarter["jd"])).unwrap();
        assert!([8, 23].contains(&within["num"].as_u64().unwrap()), "{quarter}");
    }
    let new = tithis.iter().find(|t| t["num"] == 1).unwrap();
    assert_eq!((new["paksha"].as_str(), new.get("name"), new["day"].as_u64()), (Some("shukla"), None, Some(1)));
    let week = ok(&s, &format!("/tithis?jd={JD}&days=7")).await;
    assert!((7..=9).contains(&week["tithis"].as_array().unwrap().len()));
    assert_eq!(ok(&s, &format!("/tithis?jd={JD}&num=3")).await["tithis"].as_array().unwrap().len(), 3);
    // Karanas: twice as many, the quarters among their boundaries.
    let k = ok(&s, &format!("/tithis?jd={JD}&karanas=1&num=60")).await;
    let karanas = k["karanas"].as_array().unwrap();
    assert_eq!((karanas.len(), k["tithis"].is_null()), (60, true));
    assert_eq!(karanas[0]["num"], k["karana"]["num"]);
    for karana in karanas {
        let num = karana["num"].as_u64().unwrap();
        assert_eq!(karana["phase"].as_u64().unwrap(), (num - 1) / 15 + 1, "{karana}");
        assert_eq!(karana["phase_offset"].as_u64().unwrap(), (num - 1) % 15, "{karana}");
    }
    assert_eq!(k["phases"], serde_json::json!([]));
    assert!(karanas.iter().all(|c| c["tithi"].as_u64() == Some(c["num"].as_u64().unwrap().div_ceil(2))));

    // Nakshatras: the Moon by default, True Citra unless another ayanamsha is named.
    let v = ok(&s, &format!("/nakshatra?jd={JD}")).await;
    assert_eq!((v["ayanamsha"]["key"].as_str(), v["ps"].as_str(), v["bodies"].as_array().unwrap().len()), (Some("tc"), Some("geocentric"), 1));
    let moon = &v["bodies"][0];
    let want = s.eph.calc_longitude(Body::Moon, JD, GeoPos::default(), Perspective::Geocentric, Some(Ayanamsha::TrueCitra)).unwrap().value;
    assert!(close(f(&moon["lng"]), want));
    let span = 360.0 / 27.0;
    assert_eq!((moon["key"].as_str(), moon["num"].as_u64()), (Some("mo"), Some((want / span) as u64 + 1)));
    assert!((f(&moon["degrees"]) - want % span).abs() < 1e-9 && (f(&moon["fraction"]) - (want % span) / span).abs() < 1e-9);
    assert_eq!(moon["pada"].as_u64(), Some((want * 0.3) as u64 % 4 + 1));
    assert!(moon.get("name").is_none() && moon["lord"].is_string());
    // The Moon's stay: about a day, round the date, in the same nakshatra from end to end.
    let (start, end) = (f(&moon["start_jd"]), f(&moon["end_jd"]));
    assert!(start <= JD && JD < end && (0.8..1.2).contains(&(end - start)), "{start} {end}");
    let inside = ok(&s, &format!("/nakshatra?jd={}", start + 0.001)).await;
    let after = ok(&s, &format!("/nakshatra?jd={}", end + 0.001)).await;
    assert_eq!(inside["bodies"][0]["num"], moon["num"]);
    assert_eq!(after["bodies"][0]["num"].as_u64(), Some(moon["num"].as_u64().unwrap() % 27 + 1));
    assert!(f(&inside["bodies"][0]["fraction"]) < 0.01 && (f(&after["bodies"][0]["start_jd"]) - end).abs() < 1e-6);
    let lahiri = ok(&s, &format!("/nakshatra?jd={JD}&aya=lh&bodies=su,mo,as&loc=56.1,-3.6")).await;
    assert_eq!((lahiri["ayanamsha"]["key"].as_str(), lahiri["bodies"].as_array().unwrap().len()), (Some("lh"), 3));
    assert!((f(&lahiri["bodies"][1]["lng"]) - want).abs() < 0.1 && !close(f(&lahiri["bodies"][1]["lng"]), want));
    // The listing opens with the nakshatra in force and its true start, then counts on.
    let listing = ok(&s, &format!("/nakshatras?jd={JD}")).await;
    assert_eq!((listing["ayanamsha"]["key"].as_str(), listing["bodies"][0]["key"].as_str()), (Some("tc"), Some("mo")));
    assert!(listing["date"]["jd"].is_number() && close(f(&listing["start_date"]["jd"]), JD) && listing["end_date"].is_null());
    let items = listing["bodies"][0]["items"].as_array().unwrap();
    assert_eq!(items.len(), 27);
    assert_eq!((&items[0]["num"], &items[0]["lord"]), (&moon["num"], &moon["lord"]));
    assert!((f(&items[0]["start_jd"]) - start).abs() < 1e-6 && (f(&items[1]["start_jd"]) - end).abs() < 1e-6);
    for pair in items.windows(2) {
        assert_eq!(pair[1]["num"].as_u64(), Some(pair[0]["num"].as_u64().unwrap() % 27 + 1));
        assert!((0.8..1.2).contains(&(f(&pair[1]["start_jd"]) - f(&pair[0]["start_jd"]))) && pair[1]["direct"] == true);
    }
    assert_eq!(items.iter().map(|i| i["num"].as_u64().unwrap()).collect::<std::collections::BTreeSet<_>>().len(), 27);
    assert_eq!(items[0].as_object().unwrap().keys().collect::<Vec<_>>(), items[5].as_object().unwrap().keys().collect::<Vec<_>>());
    // By count, or up to an end date; several bodies each get a list.
    let few = ok(&s, &format!("/nakshatras?jd={JD}&num=3&bodies=mo,su")).await;
    assert_eq!((few["bodies"][0]["items"].as_array().unwrap().len(), few["bodies"][1]["items"].as_array().unwrap().len()), (3, 3));
    assert_eq!(few["bodies"][0]["items"][2], items[2]);
    let span_of = |v: &Value, i: usize| f(&v["bodies"][1]["items"][i + 1]["start_jd"]) - f(&v["bodies"][1]["items"][i]["start_jd"]);
    assert!((13.0..14.5).contains(&span_of(&few, 0)));
    let month = ok(&s, &format!("/nakshatras?jd={JD}&days=10")).await;
    let within = month["bodies"][0]["items"].as_array().unwrap();
    assert!((10..=12).contains(&within.len()) && f(&within[within.len() - 1]["start_jd"]) <= JD + 10.0);
    assert!(close(f(&month["end_date"]["jd"]), JD + 10.0) && within[..5] == items[..5]);
    // A retrograde planet steps back: Mercury re-entered Mula from Purva Ashadha in late December 2023.
    let mercury = ok(&s, "/nakshatras?dt=2023-12-01T00:00:00&days=60&bodies=me").await;
    let path: Vec<(u64, bool)> = mercury["bodies"][0]["items"].as_array().unwrap().iter().map(|i| (i["num"].as_u64().unwrap(), i["direct"] == true)).collect();
    assert!(path.windows(2).any(|w| w[1].0 + 1 == w[0].0 && !w[1].1), "{path:?}");
    for bad in ["bodies=as&loc=56.1,-3.6", "days=-1"] {
        assert_eq!(get(&s, &format!("/nakshatras?jd={JD}&{bad}")).await.0, StatusCode::BAD_REQUEST, "{bad}");
    }
    // The Sun spends about a fortnight in one; the ascendant has no stay.
    let sun = &lahiri["bodies"][0];
    assert!((13.0..14.5).contains(&(f(&sun["end_jd"]) - f(&sun["start_jd"]))));
    assert!(lahiri["bodies"][2].get("start_jd").is_none() && lahiri["bodies"][2].get("end_jd").is_none());
    assert_eq!(get(&s, &format!("/nakshatra?jd={JD}&bodies=as")).await.0, StatusCode::BAD_REQUEST);

    // A plain series: two samples a day for three days.
    let v = ok(&s, &format!("/timeline?jd={JD}&bodies=su,mo&days=3&pd=2&df=all")).await;
    assert_eq!((v["unit"].as_str(), v["bodies"].as_array().unwrap().len()), (Some("days"), 2));
    let moon = v["bodies"][1]["items"].as_array().unwrap();
    assert_eq!(moon.len(), 6);
    assert!((f(&moon[1]["jd"]) - JD - 0.5).abs() < 1e-9);
    // The dates of the span: the moment asked about, and its two ends, each in full.
    assert_eq!((f(&v["date"]["jd"]), f(&v["start_date"]["jd"]), f(&v["end_date"]["jd"])), (JD, JD, JD + 3.0));
    assert_eq!((v["start_date"]["utc"].as_str(), v["end_date"]["utc"].as_str()), (Some("1996-01-12T11:25:00Z"), Some("1996-01-15T11:25:00Z")));
    assert_eq!(v["end_date"]["unix"], 821_445_900 + 3 * 86_400);
    // Stations and phenomena on request: Mercury's retrograde of October 2026, with its shadows.
    let start = 2_461_311.5; // 2026-09-28
    let v = ok(&s, &format!("/timeline?jd={start}&bodies=me,su&days=70&pd=4&stations=1&pheno=1")).await;
    let mercury = &v["bodies"][0];
    let events: Vec<(&str, f64)> = mercury["stations"].as_array().unwrap().iter().map(|e| (e["type"].as_str().unwrap(), f(&e["jd"]) - start)).collect();
    let types: Vec<&str> = events.iter().map(|e| e.0).collect();
    assert_eq!(types, ["shadow-start", "retro-start", "retro-peak", "retro-end", "shadow-end"]);
    // 4 October, 24 October, 13 November and 30 November.
    for (n, day) in [(0, 6.38), (1, 26.30), (3, 46.66), (4, 63.26)] {
        assert!((events[n].1 - day).abs() < 0.01, "{events:?}");
    }
    // Each shadow ends at the degree of the station across the loop.
    let lng = |n: usize| f(&mercury["stations"][n]["lng"]);
    assert!((lng(0) - lng(3)).abs() < 1e-5 && (lng(4) - lng(1)).abs() < 1e-5);
    let items = mercury["items"].as_array().unwrap();
    let state = |day: usize| (items[day * 4]["retrograde"].as_bool(), items[day * 4]["station"]["last"].as_str(), items[day * 4]["station"]["shadow"].as_str());
    assert_eq!(state(0), (Some(false), Some("peak"), Some("none")));
    assert_eq!(state(20), (Some(false), Some("peak"), Some("pre")));
    assert_eq!(state(30), (Some(true), Some("retro-start"), Some("none")));
    assert_eq!(state(50), (Some(false), Some("retro-end"), Some("post")));
    assert_eq!(state(65), (Some(false), Some("retro-end"), Some("none")));
    assert!((f(&items[80]["station"]["days_until"]) - (events[1].1 - 20.0)).abs() < 1e-6);
    // The phenomena are interpolated, and close to those worked out for the moment itself.
    for n in [3, 101, 149, 151, 277] {
        let exact = &ok(&s, &format!("/pheno?jd={}&bodies=me", f(&items[n]["jd"]))).await["bodies"][0];
        let found = &items[n]["pheno"];
        assert!((f(&found["elongation"]).abs() - f(&exact["elongation"])).abs() < 1e-3, "{found} {exact}");
        assert!((f(&found["illuminated"]) - f(&exact["illuminated"])).abs() < 1e-5 && (f(&found["magnitude"]) - f(&exact["magnitude"])).abs() < 0.02);
        assert!((f(&found["diameter"]) - f(&exact["diameter"])).abs() < 1e-7);
    }
    // An evening object before the inferior conjunction of 4 November, a morning one after.
    assert!(f(&items[100]["pheno"]["elongation"]) > 0.0 && f(&items[200]["pheno"]["elongation"]) < 0.0);
    // The Sun has phenomena but no stations; without the options an item has neither.
    let sun = &v["bodies"][1];
    assert!(sun.get("stations").is_none() && sun["items"][0].get("station").is_none() && sun["items"][0]["pheno"]["diameter"].is_number());
    let both = ok(&s, &format!("/timeline?jd={start}&bodies=su,mo,ea,ra&days=2&stations=1")).await;
    for body in both["bodies"].as_array().unwrap() {
        let item = &body["items"][0];
        assert!(body.get("stations").is_none() && item.get("station").is_none() && item.get("retrograde").is_none(), "{body}");
    }
    let plain = ok(&s, &format!("/timeline?jd={start}&bodies=me&days=2")).await;
    assert!(plain["bodies"][0].get("stations").is_none() && plain["bodies"][0]["items"][0].get("pheno").is_none());
    // In a combined view they go with the Earth's block; from the Sun alone there are none.
    let both = ok(&s, &format!("/timeline?jd={start}&bodies=me&days=10&ps=hg&stations=1&pheno=1&df=iso")).await;
    let item = &both["bodies"][0]["items"][0];
    assert!(item["geo"]["station"].is_object() && item["geo"]["pheno"].is_object() && item["helio"].get("station").is_none());
    assert!(both["bodies"][0]["stations"][0]["utc"].is_string() && both["bodies"][0]["stations"][0].get("jd").is_none());
    assert_eq!(get(&s, &format!("/timeline?jd={start}&bodies=me&days=2&ps=helio&stations=1")).await.0, StatusCode::BAD_REQUEST);
    // `years` is the same series over a longer span: one sample a day, and the same fields.
    let v = ok(&s, &format!("/timeline?jd={JD}&bodies=su&years=2")).await;
    let sun = v["bodies"][0]["items"].as_array().unwrap();
    assert_eq!((v["unit"].as_str(), sun.len()), (Some("days"), 731));
    assert_eq!((f(&v["span"]), f(&v["end_date"]["jd"])), (731.0, JD + 731.0));
    let expected = s.eph.calc_position(Body::Sun, JD + 30.0, GeoPos::default(), CoordSystem::Ecliptic, Perspective::Geocentric).unwrap();
    assert_eq!((f(&sun[30]["jd"]), f(&sun[30]["lng"])), (JD + 30.0, expected.lng));
    let (daily, yearly) = (moon[0].as_object().unwrap(), sun[0].as_object().unwrap());
    assert!(daily.keys().eq(yearly.keys()) && !yearly.contains_key("date") && !yearly.contains_key("age"));
    // Other spans carry the same three dates; an open-ended one has no end.
    let v = ok(&s, &format!("/ascendant-timeline?jd={JD}&loc=51.5,-0.1&days=2&pdays=1")).await;
    assert_eq!((f(&v["date"]["jd"]), f(&v["start_date"]["jd"]), f(&v["end_date"]["jd"])), (JD, JD - 1.0, JD + 2.0));
    let v = ok(&s, &format!("/tithis?jd={JD}&num=3")).await;
    assert!(f(&v["start_date"]["jd"]) == JD && v["end_date"].is_null());
    let v = ok(&s, &format!("/tithis?jd={JD}&days=10")).await;
    assert_eq!(f(&v["end_date"]["jd"]), JD + 10.0);

    // Aspects agree with the core matcher.
    let v = ok(&s, &format!("/aspects?jd={JD}&bodies=su,mo,me,ve,ma,ju,sa&aspects=0:8,60:6,90:8,120:8,180:8")).await;
    let bodies = parse_body_list("su,mo,me,ve,ma,ju,sa").unwrap();
    let pos = s.eph.calc_positions(&bodies, JD, GeoPos::default(), CoordSystem::Ecliptic, Perspective::Geocentric).unwrap();
    let targets = aspect_orbs(&[(0.0, 8.0), (60.0, 6.0), (90.0, 8.0), (120.0, 8.0), (180.0, 8.0)]);
    let mut expected = Vec::new();
    for (i, a) in pos.iter().enumerate() {
        for b in &pos[i + 1..] {
            expected.extend(match_aspects(a.lng, b.lng, &targets).into_iter().map(|m| (a.body.to_string(), b.body.to_string(), m.target(), m.divergence())));
        }
    }
    let got = v["aspects"].as_array().unwrap();
    assert!(!expected.is_empty());
    assert_eq!(got.len(), expected.len(), "{got:?} vs {expected:?}");
    for (g, e) in got.iter().zip(&expected) {
        assert_eq!((g["a"].as_str().unwrap(), g["b"].as_str().unwrap(), f(&g["aspect"])), (e.0.as_str(), e.1.as_str(), e.2));
        assert!((f(&g["divergence"]).abs() - e.3).abs() < 1e-9);
        // Signed: negative when the bodies are closer together than the exact aspect.
        assert!((f(&g["divergence"]) - (f(&g["separation"]) - e.2)).abs() < 1e-9);
    }
    assert_eq!(ok(&s, &format!("/aspects?jd={JD}&orb=3")).await["targets"][0]["orb"], 3.0);
}

#[tokio::test]
async fn information_and_errors() {
    let Some(s) = state() else { return };
    let v = ok(&s, "/").await;
    assert_eq!(v["name"], "astro-calc-api");
    assert!(v["endpoints"].as_array().unwrap().len() >= 15);
    let v = ok(&s, "/bodies").await;
    assert!(v["bodies"].as_array().unwrap().iter().any(|b| b["key"] == "su" && b["available"] == true));
    assert_eq!(ok(&s, "/stars").await["stars"].as_array().unwrap().len(), 410);

    for (path, status) in [
        ("/positions?bodies=su,xx", StatusCode::BAD_REQUEST),
        ("/positions?dt=not-a-date", StatusCode::BAD_REQUEST),
        ("/positions?jd=abc", StatusCode::BAD_REQUEST),
        ("/positions?cs=galactic", StatusCode::BAD_REQUEST),
        ("/positions?eq=3", StatusCode::BAD_REQUEST),
        ("/positions?ps=topo", StatusCode::BAD_REQUEST),
        ("/positions?bodies=as,su", StatusCode::BAD_REQUEST),
        ("/longitude", StatusCode::BAD_REQUEST),
        ("/longitude?body=as", StatusCode::BAD_REQUEST),
        ("/longitudes?bodies=su,zz", StatusCode::BAD_REQUEST),
        ("/longitudes?ps=helio&bodies=su", StatusCode::BAD_REQUEST),
        ("/longitudes?aya=zz", StatusCode::BAD_REQUEST),
        ("/positions?cs=all", StatusCode::BAD_REQUEST),
        ("/extended-positions", StatusCode::BAD_REQUEST),
        ("/extended-position?loc=10,10", StatusCode::BAD_REQUEST),
        ("/timeline?cs=all&days=3&loc=10,10", StatusCode::BAD_REQUEST),
        ("/positions?ps=local", StatusCode::BAD_REQUEST),
        ("/positions?ps=martian", StatusCode::BAD_REQUEST),
        ("/positions?ps=helio&bodies=su", StatusCode::BAD_REQUEST),
        ("/positions?ps=areo&bodies=ra", StatusCode::BAD_REQUEST),
        ("/positions?ps=helio&cs=hor&loc=10,10", StatusCode::BAD_REQUEST),
        ("/positions?cs=hor", StatusCode::BAD_REQUEST),
        ("/positions?loc=95,0&ps=topo", StatusCode::BAD_REQUEST),
        ("/positions?aya=zz", StatusCode::BAD_REQUEST),
        ("/positions?sid=1", StatusCode::BAD_REQUEST),
        ("/position", StatusCode::BAD_REQUEST),
        ("/angles?jd=2450094.9", StatusCode::BAD_REQUEST),
        ("/houses?loc=10,10&hsys=Q", StatusCode::BAD_REQUEST),
        ("/rise-set?loc=10,10&mode=9", StatusCode::BAD_REQUEST),
        ("/rise-set?loc=10,10&disc=middle", StatusCode::BAD_REQUEST),
        ("/rise-set?loc=10,10&twilight=dusk", StatusCode::BAD_REQUEST),
        ("/rise-set?loc=10,10&horizon=95", StatusCode::BAD_REQUEST),
        ("/rise-set?loc=10,10&refraction=maybe", StatusCode::BAD_REQUEST),
        ("/timeline?bodies=su", StatusCode::BAD_REQUEST),
        ("/timeline?days=1000000&pd=24", StatusCode::BAD_REQUEST),
        ("/aspects?aspects=90:x", StatusCode::BAD_REQUEST),
        ("/rise-sets", StatusCode::BAD_REQUEST),
        ("/transposed-transits?loc=10,10", StatusCode::BAD_REQUEST),
        ("/transposed-transits?h_jd=2451545", StatusCode::BAD_REQUEST),
        ("/transposed-transits?loc=10,10&h_jd=2451545&h_loc=abc", StatusCode::BAD_REQUEST),
        ("/transposed-positions?loc=10,10", StatusCode::BAD_REQUEST),
        ("/transposed-positions?h_jd=2451545", StatusCode::BAD_REQUEST),
        ("/transposed-positions?loc=10,10&h_jd=2451545&ps=topo", StatusCode::BAD_REQUEST),
        ("/transposed-positions?loc=10,10&h_jd=2451545&ps=helio", StatusCode::BAD_REQUEST),
        ("/rise-sets?loc=10,10&days=1.5", StatusCode::BAD_REQUEST),
        ("/rise-sets?loc=10,10&pdays=-1", StatusCode::BAD_REQUEST),
        ("/rise-sets?loc=10,10&days=0&pdays=0", StatusCode::BAD_REQUEST),
        ("/rise-sets?loc=10,10&days=5000", StatusCode::BAD_REQUEST),
        ("/positions?jd=-4000000", StatusCode::UNPROCESSABLE_ENTITY), // 15,665 BCE: before every JPL file
        ("/nowhere", StatusCode::NOT_FOUND),
    ] {
        let (got, body) = get(&s, path).await;
        assert_eq!(got, status, "{path}: {body}");
        assert_eq!(body["valid"], false, "{path}");
        assert!(body["error"].as_str().is_some_and(|e| !e.is_empty()), "{path}");
    }
}

async fn post(state: &Arc<AppState>, path: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::post(path).header("content-type", "application/json").body(HttpBody::from(body.to_string())).unwrap();
    let response = router(state.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// Records at scattered dates, alternately tagged `f` and `m`, deliberately unsorted.
fn bulk_records(n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| {
            let jd = 2_415_020.5 + ((i * 7919) % 73_000) as f64 + 0.37;
            serde_json::json!({
                "ref": format!("Person{i}"), "lat": 44.8993 - (i % 50) as f64, "lng": 12.39373 + (i % 90) as f64, "jd": jd,
                "tags": { "sex": if i % 2 == 0 { "f" } else { "m" }, "group": i % 3 },
            })
        })
        .collect()
}

#[tokio::test]
async fn bulk_charts_echo_refs_and_tags() {
    let Some(s) = state() else { return };
    let mut records = bulk_records(40);
    records[5] = serde_json::json!({ "ref": "UniqueNameA", "lat": 44.8993, "lng": 12.39373, "dt": "1976-12-08T17:39:45Z", "tags": { "sex": "f" } });
    records.push(serde_json::json!({ "ref": "BadDate", "lat": 0.0, "lng": 0.0, "dt": "not a date" }));
    records.push(serde_json::json!({ "ref": "TooEarly", "lat": 0.0, "lng": 0.0, "jd": 0.0 }));
    records.push(serde_json::json!({ "ref": "NoPlace", "dt": "1990-01-01T00:00:00Z" }));
    let (status, all) = post(&s, "/bulk/charts?bodies=as,su,mo,ma&df=all", Value::Array(records.clone())).await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert_eq!(all["count"], 40);
    let errors: Vec<&str> = all["errors"].as_array().unwrap().iter().map(|e| e["ref"].as_str().unwrap()).collect();
    // A malformed item comes first, with its position; then bad values, then failed calculations.
    assert_eq!(errors, ["NoPlace", "BadDate", "TooEarly"]);
    assert_eq!(all["errors"][0]["index"], 42);
    // Input order, with the metadata handed back.
    let chart = &all["charts"][5];
    assert_eq!((chart["ref"].as_str(), chart["tags"]["sex"].as_str(), chart["engine"].as_str()), (Some("UniqueNameA"), Some("f"), Some("jpl")));
    assert_eq!(chart["date"]["utc"], "1976-12-08T17:39:45Z");
    let keys: Vec<&str> = chart["bodies"].as_array().unwrap().iter().map(|b| b["key"].as_str().unwrap()).collect();
    assert_eq!(keys, ["as", "su", "mo", "ma"]);
    // The same numbers as the single-chart endpoint.
    let single = ok(&s, "/positions?dt=1976-12-08T17:39:45&loc=44.8993,12.39373&bodies=as,su,mo,ma&ps=geo").await;
    for (bulk, one) in chart["bodies"].as_array().unwrap().iter().zip(single["bodies"].as_array().unwrap()) {
        assert!((f(&bulk["lng"]) - f(&one["lng"])).abs() < 1e-9);
    }
    // Early years are read as dates. Whether this one can be calculated depends on the
    // planetary file installed: a long one covers it, the DE440 files do not.
    let (status, early) = get(&s, "/longitude?body=su&dt=0900-07-06T09:24:37&df=iso").await;
    if s.eph.date_range().is_some_and(|range| range.contains(2_049_964.89)) {
        assert_eq!(status, StatusCode::OK, "{early}");
        assert!(early["date"]["utc"].as_str().unwrap().starts_with("0900-07-06"), "{early}");
    } else {
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{early}");
        assert!(early["error"].as_str().unwrap().starts_with("0900-07-06"), "{early}");
    }
    // The wrapped form and the tag filter.
    let (_, women) = post(&s, "/bulk/charts?bodies=su&tags=sex:f,group:0", serde_json::json!({ "items": records })).await;
    let list = women["charts"].as_array().unwrap();
    assert!(!list.is_empty() && list.len() < 20);
    assert!(list.iter().all(|c| c["tags"]["sex"] == "f" && c["tags"]["group"] == 0));
    // Malformed bodies are a 400, not a panic.
    let (status, bad) = post(&s, "/bulk/charts", serde_json::json!({ "nonsense": true })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    assert_eq!(bad["valid"], false);
}

#[tokio::test]
async fn bulk_aspect_searches_return_only_matches() {
    let Some(s) = state() else { return };
    let records = bulk_records(300);
    let query = "bodies=ma&bodies2=su,mo,me,ve,ma,ju,sa&aspects=150:2.0167";
    let request = serde_json::json!({ "source": records[0], "target": &records[1..] });
    // A list where the source and its targets belong is refused, and is no fault of the server.
    let (status, _) = post(&s, &format!("/bulk/aspects/one-to-many?{query}"), serde_json::json!([])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, found) = post(&s, &format!("/bulk/aspects/one-to-many?{query}"), request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["source"]["ref"], "Person0");
    let matches = found["matches"].as_array().unwrap();
    assert!(!matches.is_empty() && matches.len() < 150, "{}", matches.len());
    assert_eq!(found["count"], matches.len());
    for m in matches {
        assert!(m["ref"].as_str().unwrap().starts_with("Person") && m["tags"]["sex"].is_string());
        for a in m["aspects"].as_array().unwrap() {
            assert_eq!((a["a"].as_str(), f(&a["aspect"])), (Some("ma"), 150.0));
            assert!(f(&a["divergence"]).abs() <= 2.0167);
            // Signed: negative when the bodies are closer together than the exact aspect.
            let gap = (f(&a["lng_b"]) - f(&a["lng_a"])).rem_euclid(360.0);
            assert!((f(&a["divergence"]) - (gap.min(360.0 - gap) - 150.0)).abs() < 1e-9, "{a}");
        }
        assert!(f(&m["closest"]) <= 2.0167);
    }
    // Filtering by tag keeps a subset of the same matches.
    let (_, women) = post(&s, &format!("/bulk/aspects/one-to-many?{query}&tags=sex:f"), request.clone()).await;
    let women = women["matches"].as_array().unwrap();
    assert!(women.len() < matches.len());
    assert!(women.iter().all(|w| w["tags"]["sex"] == "f" && matches.iter().any(|m| m["ref"] == w["ref"])));
    // Progressing the source changes what matches.
    let (status, progressed) = post(&s, &format!("/bulk/aspects/one-to-many?{query}&prog=a&dt=2020-01-01"), request).await;
    assert_eq!(status, StatusCode::OK, "{progressed}");
    assert_eq!(progressed["progressed"]["a"], "progressed");
    assert_ne!(progressed["matches"], found["matches"]);

    // Pairs: only within each pair, both refs echoed.
    let pairs: Vec<Value> = records.chunks(2).map(|p| serde_json::json!({ "a": p[0], "b": p[1] })).collect();
    let (status, found) = post(&s, "/bulk/aspects/pairs?bodies=su,mo,ve,ma&aspects=150:2.0167", Value::Array(pairs)).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    let matches = found["matches"].as_array().unwrap();
    assert!(!matches.is_empty() && matches.len() < 150);
    for m in matches {
        let (a, b): (usize, usize) = (m["a"]["ref"].as_str().unwrap()[6..].parse().unwrap(), m["b"]["ref"].as_str().unwrap()[6..].parse().unwrap());
        assert_eq!((a % 2, b), (0, a + 1));
    }

    // Many to many: every match names two different records of the list.
    let (status, found) = post(&s, "/bulk/aspects/many-to-many?bodies=ma&bodies2=ve&aspects=150:2.0167", Value::Array(records[..80].to_vec())).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    let matches = found["matches"].as_array().unwrap();
    assert!(!matches.is_empty());
    assert!(matches.iter().all(|m| m["a"]["ref"] != m["b"]["ref"] && m["aspects"][0]["a"] == "ma" && m["aspects"][0]["b"] == "ve"));
    // Too long a list for the quadratic search is refused.
    let (status, _) = post(&s, "/bulk/aspects/many-to-many?bodies=ma", Value::Array(bulk_records(5_001))).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn upagrahas_lagnas_and_sphutas() {
    let Some(s) = state() else { return };
    // A Monday afternoon in 1966: before 1970, where the weekday must still be right.
    let place = "dt=1966-07-18T15:00:00&loc=49.78,12.3";
    let v = ok(&s, &format!("/sphutas?{place}")).await;
    assert_eq!((v["ayanamsha"]["key"].as_str(), v["day"]["weekday"].as_u64(), v["day"]["is_day_time"].as_bool()), (Some("tc"), Some(1), Some(true)));
    assert_eq!(ok(&s, &format!("/indian-day?{place}")).await["weekday"].as_u64(), Some(1));
    assert_eq!(v["day"]["part_lords"], serde_json::json!(["mo", "ma", "me", "ju", "ve", "sa", "", "su"]));
    let item = |list: &str, key: &str| v[list].as_array().unwrap().iter().find(|p| p["key"] == key).unwrap_or_else(|| panic!("no {key}")).clone();
    let lng = |list: &str, key: &str| f(&item(list, key)["lng"]);
    let turn = |x: f64| x.rem_euclid(360.0);
    let same = |a: f64, b: f64| (turn(a - b + 180.0) - 180.0).abs() < 1e-6;
    assert_eq!((v["upagrahas"].as_array().unwrap().len(), v["lagnas"].as_array().unwrap().len(), v["sphutas"].as_array().unwrap().len()), (6, 6, 11));

    // On a Monday Saturn's is the sixth part of the daylight. Gulika is the ascendant at its
    // start and Mandi at its middle, both sidereal.
    let (rise, set) = (f(&v["day"]["rise"]["jd"]), f(&v["day"]["set"]["jd"]));
    let (gulika, mandi) = (item("upagrahas", "gulika"), item("upagrahas", "mandi"));
    assert_eq!((gulika["part"].as_u64(), gulika["lord"].as_str(), mandi["part"].as_u64()), (Some(6), Some("sa"), Some(6)));
    assert!(close(f(&gulika["date"]["jd"]), rise + (set - rise) * 5.0 / 8.0));
    assert!(close(f(&mandi["date"]["jd"]), rise + (set - rise) * 5.5 / 8.0));
    let asc = ok(&s, &format!("/ascendant?jd={}&loc=49.78,12.3", f(&gulika["date"]["jd"]))).await;
    let aya = ok(&s, &format!("/ayanamsha?jd={}&aya=tc", f(&gulika["date"]["jd"]))).await;
    assert!(same(lng("upagrahas", "gulika"), f(&asc["points"]["ascendant"]) - f(&aya["ayanamshas"][0]["value"])));

    // The sources are the sidereal longitudes of /longitudes, and the sums are made from them.
    let src = &v["sources"];
    assert_eq!(v["ps"], "geo");
    for (ps, of) in [("geo", &v), ("topo", &ok(&s, &format!("/sphutas?{place}&ps=topo")).await)] {
        let lngs = ok(&s, &format!("/longitudes?{place}&bodies=su,mo,ra&aya=tc&ps={ps}")).await;
        for (i, key) in ["su", "mo", "ra"].into_iter().enumerate() {
            assert!(close(f(&of["sources"][key]), f(&lngs["longitudes"][i]["lng"])), "{ps} {key}");
        }
        assert!(same(f(&of["yoga"]["sum"]), f(&of["sources"]["su"]) + f(&of["sources"]["mo"])));
    }
    let (asc, su, mo, ra, g) = (f(&src["as"]), f(&src["su"]), f(&src["mo"]), f(&src["ra"]), lng("upagrahas", "gulika"));
    assert!(same(lng("sphutas", "yogi_sphuta"), su + mo + 280.0 / 3.0) && same(lng("sphutas", "avayogi_sphuta"), su + mo + 280.0));
    assert!(same(f(&v["yoga"]["sum"]), su + mo) && f(&v["yoga"]["fraction"]) < 1.0);
    assert!(same(lng("sphutas", "prana_sphuta"), asc * 5.0 + g) && same(lng("sphutas", "deha_sphuta"), mo * 8.0 + g) && same(lng("sphutas", "mrtyu_sphuta"), g * 7.0 + su));
    assert!(same(lng("sphutas", "tri_sphuta"), asc + mo + g) && same(lng("sphutas", "panca_sphuta"), asc + mo + g + su + ra));
    assert!(same(lng("sphutas", "bhrgu_bindu"), (mo + ra) / 2.0));
    assert_eq!(item("sphutas", "yogi_sphuta")["lord"], item("sphutas", "yogi_sphuta")["nakshatra"]["lord"]);
    assert!(item("sphutas", "bija_sphuta").get("lord").is_none());
    // Keys alone identify the points: display names are the client's to supply.
    for list in ["upagrahas", "lagnas", "sphutas"] {
        assert!(v[list].as_array().unwrap().iter().all(|p| p.get("name").is_none() && p["key"].is_string()));
    }

    // The lagnas start from the Sun at sunrise and keep pace with the day.
    let (sunrise_sun, progress) = (f(&src["sun_at_sunrise"]), f(&v["day"]["progress"]));
    assert!(same(lng("lagnas", "bhava_lagna"), sunrise_sun + progress * 360.0));
    assert!(same(lng("lagnas", "hora_lagna"), sunrise_sun + progress * 720.0) && same(lng("lagnas", "ghati_lagna"), sunrise_sun + progress * 1800.0));
    assert!((lng("lagnas", "varnada_lagna") % 30.0 - asc % 30.0).abs() < 1e-6 && (lng("lagnas", "indu_lagna") % 30.0 - mo % 30.0).abs() < 1e-6);

    // After sunset the night is divided instead, beginning with the fifth weekday lord.
    let night = ok(&s, "/sphutas?dt=1966-07-18T22:00:00&loc=49.78,12.3&aya=lahiri").await;
    assert_eq!((night["day"]["is_day_time"].as_bool(), night["day"]["weekday"].as_u64(), night["ayanamsha"]["key"].as_str()), (Some(false), Some(1), Some("lh")));
    assert_eq!(night["day"]["part_lords"][0], "ve");
    let g = &night["upagrahas"][0];
    assert_eq!((g["key"].as_str(), g["part"].as_u64()), (Some("gulika"), Some(2)));
    let set = f(&night["day"]["set"]["jd"]);
    assert!((f(&g["date"]["jd"]) - (set + (f(&night["day"]["next_rise"]["jd"]) - set) / 8.0)).abs() < 1e-9);

    // A place is required.
    let (status, body) = get(&s, "/sphutas?dt=1966-07-18T22:00:00").await;
    assert_eq!((status, body["valid"].as_bool()), (StatusCode::BAD_REQUEST, Some(false)));
}

#[tokio::test]
async fn dasha_periods() {
    let Some(s) = state() else { return };
    // The systems and seeds a menu needs, without a calculation.
    let reference = ok(&s, "/dasha/systems").await;
    let systems = reference["systems"].as_array().unwrap();
    assert_eq!((systems.len(), reference["seeds"].as_array().unwrap().len()), (13, 10));
    assert_eq!((systems[0]["key"].as_str(), systems[0]["base_years"].as_f64(), systems[0]["lords"][0]["key"].as_str()), (Some("vimshottari"), Some(120.0), Some("ke")));

    // Vimshottari from the Moon by default: the lord in force is the Moon's nakshatra's.
    let v = ok(&s, &format!("/dasha?jd={JD}")).await;
    let nak = ok(&s, &format!("/nakshatra?jd={JD}")).await;
    assert_eq!((v["seed"]["key"].as_str(), v["system"]["key"].as_str(), v["system"]["years"].as_f64()), (Some("mo"), Some("vimshottari"), Some(120.0)));
    assert_eq!(v["periods"][0]["key"], nak["bodies"][0]["lord"]);
    assert!((v["seed"]["fraction"].as_f64().unwrap() - nak["bodies"][0]["fraction"].as_f64().unwrap()).abs() < 1e-9);
    let periods = v["periods"].as_array().unwrap();
    assert_eq!(periods.len(), 9);
    assert!(periods[0].get("children").is_none());
    let (start, end) = (v["start_jd"].as_f64().unwrap(), v["end_jd"].as_f64().unwrap());
    assert!(start <= JD && JD < periods[0]["end_jd"].as_f64().unwrap());
    assert!((end - start - 120.0 * 365.242_199).abs() < 1e-6);
    assert_eq!((periods[0]["start_jd"].as_f64(), periods[8]["end_jd"].as_f64()), (Some(start), Some(end)));
    let balance = v["balance_years"].as_f64().unwrap();
    assert!((balance * 365.242_199 - (periods[0]["end_jd"].as_f64().unwrap() - JD)).abs() < 1e-6);

    // Three levels, each dividing its parent among all nine from the parent's own lord.
    let deep = ok(&s, &format!("/dasha?jd={JD}&depth=3")).await;
    let second = &deep["periods"][1];
    let children = second["children"].as_array().unwrap();
    assert_eq!((children.len(), children[0]["children"].as_array().unwrap().len()), (9, 9));
    assert_eq!((&children[0]["key"], &children[0]["start_jd"], &children[8]["end_jd"]), (&second["key"], &second["start_jd"], &second["end_jd"]));
    assert!(children[0]["children"][0].get("children").is_none());

    // The periods in force at a moment, one per level.
    let active = ok(&s, &format!("/dasha?jd={JD}&at={}", JD + 3000.0)).await;
    let chain = active["active"].as_array().unwrap();
    assert_eq!(chain.len(), 5);
    assert!(chain.iter().all(|p| p["start_jd"].as_f64().unwrap() <= JD + 3000.0 && JD + 3000.0 < p["end_jd"].as_f64().unwrap()));

    // A shorter span scales every period; another system has its own lords and span.
    let half = ok(&s, &format!("/dasha?jd={JD}&years=60")).await;
    assert!(((JD - half["start_jd"].as_f64().unwrap()) * 2.0 - (JD - start)).abs() < 1e-6);
    assert_eq!(half["system"]["scale"].as_f64(), Some(0.5));
    let ashtottari = ok(&s, &format!("/dasha?jd={JD}&system=ashtottari&seed=su")).await;
    assert_eq!((ashtottari["periods"].as_array().unwrap().len(), ashtottari["system"]["years"].as_f64(), ashtottari["seed"]["scheme"].as_u64()), (8, Some(108.0), Some(28)));
    ok(&s, &format!("/dasha?jd={JD}&seed=as&loc=51.5,-0.1")).await;

    for bad in ["seed=as", "system=nope", "years=0.4", "years=121", "depth=4", "depth=0", "year_length=10", "seed=xx", "at=never"] {
        assert_eq!(get(&s, &format!("/dasha?jd={JD}&{bad}")).await.0, StatusCode::BAD_REQUEST, "{bad}");
    }
}

/// Posts a form: a file part, and any further parts as name and JSON text.
async fn post_form(state: &Arc<AppState>, path: &str, file: (&str, &str), parts: &[(&str, Value)]) -> (StatusCode, Value) {
    const BOUNDARY: &str = "----astro-calc-test";
    let mut body = format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{}\"\r\nContent-Type: application/octet-stream\r\n\r\n{}\r\n", file.0, file.1);
    for (name, value) in parts {
        body += &format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n");
    }
    body += &format!("--{BOUNDARY}--\r\n");
    let request = Request::post(path).header("content-type", format!("multipart/form-data; boundary={BOUNDARY}")).body(HttpBody::from(body)).unwrap();
    let response = router(state.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn bulk_record_offset() {
    let Some(s) = state() else { return };
    // 17:30 at +05:30 is noon UTC, as is a record that says so outright.
    let records = serde_json::json!([
        { "ref": "local", "lat": 19.0, "lng": 72.8, "dt": "2000-01-01T17:30:00", "tzo": 19800 },
        { "ref": "utc", "lat": 19.0, "lng": 72.8, "dt": "2000-01-01T12:00:00Z" },
        { "ref": "far", "lat": 19.0, "lng": 72.8, "dt": "2000-01-01T12:00:00", "tzo": 90000 },
    ]);
    let (status, v) = post(&s, "/bulk/charts?bodies=su", records).await;
    assert_eq!((status, v["count"].as_u64(), v["errors"].as_array().unwrap().len()), (StatusCode::OK, Some(2), 1));
    let jd = |i: usize| v["charts"][i]["date"]["jd"].as_f64().unwrap();
    assert!((jd(0) - 2_451_545.0).abs() < 1e-9 && (jd(1) - 2_451_545.0).abs() < 1e-9);
    assert_eq!((v["charts"][0]["tzo"].as_i64(), v["charts"][1].get("tzo")), (Some(19800), None));
}

#[tokio::test]
async fn bulk_from_spreadsheets() {
    let Some(s) = state() else { return };
    let people = "Name,Birth Date,Birth Time,TZ,Lat,Lng,Gender\n\
                  Ann,2000-01-01,13:00,+01:00,49.3838,12.447,f\n\
                  Bob,01/01/2000,12:00,,-33.9,151.2,m\n\
                  ,,,,,,\n\
                  Cy,2000-01-01,12:00,,north,3,\n\
                  Dee,1990-06-15,06:30,2,51.5,-0.1,f\n";

    // Step one: the columns, the first rows, a guessed mapping and what it makes of the rows.
    let (status, preview) = post_form(&s, "/bulk/sheet/preview?target=charts", ("people.csv", people), &[]).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let keys: Vec<&str> = preview["columns"].as_array().unwrap().iter().map(|c| c["key"].as_str().unwrap()).collect();
    assert_eq!(keys, ["name", "birth_date", "birth_time", "tz", "lat", "lng", "gender"]);
    assert_eq!((preview["rows"].as_array().unwrap().len(), preview["rows"][0]["row"].as_u64(), preview["rows"][0]["values"]["name"].as_str()), (5, Some(2), Some("Ann")));
    assert_eq!((preview["suggested"].as_bool(), preview["problems"].as_array().unwrap().len()), (Some(true), 0));
    assert_eq!((preview["mapping"]["record"]["date"].as_str(), preview["mapping"]["record"]["time"].as_str(), preview["mapping"]["record"]["offset"].as_str()), (Some("birth_date"), Some("birth_time"), Some("tz")));
    assert_eq!((preview["items"].as_array().unwrap().len(), preview["errors"].as_array().unwrap().len(), preview["blank"].as_u64()), (3, 1, Some(1)));
    assert_eq!(preview["target"]["endpoint"].as_str(), Some("/bulk/charts/sheet"));

    // Step two: the same file with the mapping settled, here with a tag added.
    let mut mapping = preview["mapping"].clone();
    mapping["record"]["tags"] = serde_json::json!({ "sex": "Gender" });
    let (status, charts) = post_form(&s, "/bulk/charts/sheet?bodies=su,mo", ("people.csv", people), &[("mapping", mapping.clone())]).await;
    assert_eq!(status, StatusCode::OK, "{charts}");
    assert_eq!((charts["count"].as_u64(), charts["errors"].as_array().unwrap().len()), (Some(3), 1));
    assert_eq!((charts["errors"][0]["row"].as_u64(), charts["sheet"]["used"].as_u64(), charts["sheet"]["blank"].as_u64()), (Some(5), Some(3), Some(1)));
    let ann = &charts["charts"][0];
    assert_eq!((ann["ref"].as_str(), ann["tags"]["sex"].as_str(), ann["tzo"].as_i64(), ann["bodies"].as_array().unwrap().len()), (Some("Ann"), Some("f"), Some(3600), 2));
    assert!((ann["date"]["jd"].as_f64().unwrap() - 2_451_545.0).abs() < 1e-9);
    // The same answer as the JSON endpoint gives for the same record.
    let (_, direct) = post(&s, "/bulk/charts?bodies=su,mo", serde_json::json!([{ "ref": "Ann", "lat": 49.3838, "lng": 12.447, "jd": 2_451_545.0 }])).await;
    assert_eq!(ann["bodies"], direct["charts"][0]["bodies"]);
    // The tag filter applies to tags that came from columns.
    let (_, women) = post_form(&s, "/bulk/charts/sheet?bodies=su&tags=sex:f", ("people.csv", people), &[("mapping", mapping.clone())]).await;
    assert_eq!(women["count"].as_u64(), Some(2));
    // Without a mapping the guess is used.
    let (status, guessed) = post_form(&s, "/bulk/charts/sheet?bodies=su", ("people.csv", people), &[]).await;
    assert_eq!((status, guessed["count"].as_u64()), (StatusCode::OK, Some(3)));

    // Every row against every other, and the first row against the rest.
    let (status, all) = post_form(&s, "/bulk/aspects/many-to-many/sheet?orb=10", ("people.csv", people), &[("mapping", mapping.clone())]).await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert!(all["count"].as_u64().unwrap() <= 3);
    let (status, one) = post_form(&s, "/bulk/aspects/one-to-many/sheet?orb=10", ("people.csv", people), &[("mapping", mapping.clone())]).await;
    assert_eq!((status, one["source"]["ref"].as_str(), one["sheet"]["source_row"].as_u64()), (StatusCode::OK, Some("Ann"), Some(2)));
    assert!(one["matches"].as_array().unwrap().iter().all(|m| m["ref"] != "Ann"));
    let mut from_dee = mapping.clone();
    from_dee["source_row"] = serde_json::json!(6);
    let (_, one) = post_form(&s, "/bulk/aspects/one-to-many/sheet?orb=10", ("people.csv", people), &[("mapping", from_dee)]).await;
    assert_eq!(one["source"]["ref"].as_str(), Some("Dee"));
    let source = serde_json::json!({ "ref": "Zed", "lat": 1.0, "lng": 2.0, "dt": "1980-03-03T03:03:03" });
    let (_, one) = post_form(&s, "/bulk/aspects/one-to-many/sheet?orb=10", ("people.csv", people), &[("mapping", mapping.clone()), ("source", source)]).await;
    assert_eq!((one["source"]["ref"].as_str(), one["sheet"].get("source_row")), (Some("Zed"), None));

    // Pairs: two records to a row, the place in one column, found by the column names.
    let pairs = "person_a_name,person_a_dob,person_a_pob,person_b_name,person_b_dob,person_b_pob\n\
                 Ann,2000-01-01 12:00,\"49.38, 12.45\",Bob,2000-01-01T11:00:00Z,-33.9;151.2\n";
    let (status, preview) = post_form(&s, "/bulk/sheet/preview?target=pairs", ("pairs.csv", pairs), &[]).await;
    assert_eq!((status, preview["mapping"]["a"]["latlng"].as_str(), preview["mapping"]["b"]["dt"].as_str()), (StatusCode::OK, Some("person_a_pob"), Some("person_b_dob")));
    let (status, found) = post_form(&s, "/bulk/aspects/pairs/sheet?orb=10", ("pairs.csv", pairs), &[]).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!((found["sheet"]["used"].as_u64(), found["errors"].as_array().unwrap().len()), (Some(1), 0));

    // A mapping that does not fit lists every problem; other failures say what is wrong.
    let wrong = serde_json::json!({ "record": { "dt": "born", "lat": "lat" } });
    let (status, v) = post_form(&s, "/bulk/charts/sheet", ("people.csv", people), &[("mapping", wrong.clone())]).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v["error"].as_str().unwrap().contains("no column \"born\"") && v["error"].as_str().unwrap().contains("no column gives the place"), "{v}");
    let (status, v) = post_form(&s, "/bulk/sheet/preview", ("people.csv", people), &[("mapping", wrong)]).await;
    assert_eq!((status, v["problems"].as_array().unwrap().len(), v["suggested"].as_bool()), (StatusCode::OK, 2, Some(false)));
    for (path, file, parts, expected) in [
        ("/bulk/charts/sheet", ("people.txt", people), vec![], StatusCode::BAD_REQUEST),
        ("/bulk/charts/sheet", ("people.xlsx", people), vec![], StatusCode::UNPROCESSABLE_ENTITY),
        ("/bulk/charts/sheet", ("people.csv", ""), vec![], StatusCode::BAD_REQUEST),
        ("/bulk/charts/sheet", ("people.csv", people), vec![("mapping", serde_json::json!({ "record": { "birthday": "x" } }))], StatusCode::BAD_REQUEST),
        ("/bulk/sheet/preview?target=nonsense", ("people.csv", people), vec![], StatusCode::BAD_REQUEST),
    ] {
        assert_eq!(post_form(&s, path, file, &parts).await.0, expected, "{path} {}", file.0);
    }
}

#[tokio::test]
async fn bulk_sheet_tags() {
    let Some(s) = state() else { return };
    // Tags from several columns, one of them a comma-separated list.
    let people = "name,dob,lat,lng,gender,height_range,interests\n\
                  Ann,2000-01-01 12:00,49.4,12.4,f,160-170,\"chess, rowing\"\n\
                  Bob,1990-06-15 06:30,51.5,-0.1,m,180-190,rowing\n";
    let mapping = serde_json::json!({ "record": {
        "ref": "name", "dt": "dob", "lat": "lat", "lng": "lng",
        "tags": { "gender": "gender", "height": "height_range", "interests": { "column": "interests", "split": "," } },
    } });
    let (status, all) = post_form(&s, "/bulk/charts/sheet?bodies=su", ("people.csv", people), &[("mapping", mapping.clone())]).await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert_eq!(all["charts"][0]["tags"], serde_json::json!({ "gender": "f", "height": "160-170", "interests": ["chess", "rowing"] }));
    assert_eq!(all["charts"][1]["tags"]["interests"], serde_json::json!(["rowing"]));
    // The filter matches any member of a list, and several tags together.
    for (filter, count) in [("interests:rowing", 2), ("interests:chess", 1), ("interests:chess,gender:m", 0), ("height:180-190", 1)] {
        let (_, found) = post_form(&s, &format!("/bulk/charts/sheet?bodies=su&tags={filter}"), ("people.csv", people), &[("mapping", mapping.clone())]).await;
        assert_eq!(found["count"].as_u64(), Some(count), "{filter}");
    }
    // The same holds for records sent as JSON.
    let records = serde_json::json!([{ "ref": "x", "lat": 1.0, "lng": 2.0, "jd": 2_451_545.0, "tags": { "interests": ["chess", "rowing"] } }]);
    assert_eq!(post(&s, "/bulk/charts?bodies=su&tags=interests:chess", records).await.1["count"].as_u64(), Some(1));
}

#[tokio::test]
async fn bulk_sheet_size_limit() {
    let Some(s) = state() else { return };
    assert_eq!(s.max_spreadsheet_bytes, 2 * 1024 * 1024);
    // Just over the default 2 MB: refused before anything is read.
    let big = format!("name,dob,lat,lng\n{}", "Ann,2000-01-01,1,2\n".repeat(2 * 1024 * 1024 / 19 + 1));
    let (status, v) = post_form(&s, "/bulk/sheet/preview", ("big.csv", &big), &[]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{v}");
    assert!(v["error"].as_str().unwrap().contains("limit 2 MB"), "{v}");
    assert_eq!(post_form(&s, "/bulk/charts/sheet", ("big.csv", &big), &[]).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    // A server set to allow less refuses a file the default would take.
    let small = Arc::new(AppState { max_spreadsheet_bytes: 64, ..AppState::load(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../astro-calc-core/data")).unwrap() });
    let people = "name,dob,lat,lng\nAnn,2000-01-01 12:00,49.4,12.4\nBob,1990-06-15 06:30,51.5,-0.1\nCy,1985-03-02,40.4,-3.7\n";
    assert_eq!(post_form(&small, "/bulk/sheet/preview", ("people.csv", people), &[]).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(post_form(&s, "/bulk/sheet/preview", ("people.csv", people), &[]).await.0, StatusCode::OK);
}

#[tokio::test]
async fn greek_lots() {
    let Some(s) = state() else { return };
    let same = |a: f64, b: f64| ((a - b + 180.0).rem_euclid(360.0) - 180.0).abs() < 1e-6;
    // Noon and midnight at Greenwich: a day chart and a night chart.
    for (jd, is_day) in [(2_460_000.0, true), (2_460_000.5, false)] {
        let q = format!("jd={jd}&loc=51.48,0");
        let v = ok(&s, &format!("/greek-lots?{q}")).await;
        assert_eq!(v["is_day_time"], is_day);
        assert_eq!(v["sidereal"], false);
        let lots = v["lots"].as_array().unwrap();
        assert_eq!(lots.len(), 13);
        let lng = |key: &str| f(&lots.iter().find(|l| l["key"] == key).unwrap_or_else(|| panic!("no {key}"))["lng"]);
        let longitudes = ok(&s, &format!("/longitudes?{q}&ps=geo&bodies=su,mo,ve")).await;
        let [su, mo, ve] = [0, 1, 2].map(|i| f(&longitudes["longitudes"][i]["lng"]));
        let asc = f(&v["ascendant"]);
        let (by_day, by_night) = (asc + mo - su, asc + su - mo);
        assert!(same(lng("fortune"), if is_day { by_day } else { by_night }));
        assert!(same(lng("spirit"), if is_day { by_night } else { by_day }));
        assert!(same(lng("sex_male"), asc + ve - su));
        assert!(same(lng("exaltation"), if is_day { asc + 19.0 - su } else { asc + 33.0 - mo }));
        // Sidereal: lots made of arcs move with the ascendant, by the ayanamsha.
        let sid = ok(&s, &format!("/greek-lots?{q}&aya=true_citra")).await;
        let aya = f(&sid["ayanamsha"]["value"]);
        assert_eq!(sid["sidereal"], true);
        let sid_lng = |key: &str| f(&sid["lots"].as_array().unwrap().iter().find(|l| l["key"] == key).unwrap()["lng"]);
        assert!(same(f(&sid["ascendant"]), asc - aya) && same(sid_lng("fortune"), lng("fortune") - aya));
    }
    assert_eq!(get(&s, "/greek-lots?jd=2460000").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(get(&s, "/greek-lots?jd=2460000&loc=51.48,0&ps=helio").await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn delta_t_and_terrestrial_time() {
    let Some(s) = state() else { return };
    // The core's answers, as they are.
    let v = ok(&s, &format!("/delta-t?jd={JD}")).await;
    let seconds = s.eph.delta_t(JD);
    assert!(close(f(&v["delta_t"]), seconds) && (61.0..63.0).contains(&seconds), "{seconds}");
    assert!(close(f(&v["jd_tt"]), s.eph.terrestrial_time(JD).value()));
    assert!(close(f(&v["date"]["jd"]), JD));
    assert_eq!((v["scale"].as_str(), v["basis"].as_str()), (Some("ut"), Some("observed")));
    assert!(f(&v["observed_until"]["jd"]) > 2_461_000.0);

    // A date given in Terrestrial Time is the same moment, and so the same answers.
    let jd_tt = f(&v["jd_tt"]);
    let back = ok(&s, &format!("/delta-t?jd={jd_tt}&scale=tt")).await;
    assert!((f(&back["date"]["jd"]) - JD).abs() * 86_400.0 < 1e-3);
    assert!((f(&back["jd_tt"]) - jd_tt).abs() * 86_400.0 < 1e-3);
    assert_eq!(back["scale"].as_str(), Some("tt"));
    let lng = |v: &Value| f(&v["bodies"][0]["lng"]);
    let by_ut = ok(&s, &format!("/positions?jd={JD}&bodies=mo")).await;
    let by_tt = ok(&s, &format!("/positions?jd={jd_tt}&scale=tt&bodies=mo")).await;
    assert!((lng(&by_ut) - lng(&by_tt)).abs() < 1e-6, "{} {}", lng(&by_ut), lng(&by_tt));
    // Read as Universal Time, the same number is a minute later: the Moon has moved on.
    let later = ok(&s, &format!("/positions?jd={jd_tt}&bodies=mo")).await;
    assert!((lng(&later) - lng(&by_ut)).abs() > 0.005);
    // As a date-time, with an offset, and at the end of a range
    let by_dt = ok(&s, "/delta-t?dt=1996-01-12T12:26:02&tzoh=1&scale=tt").await;
    assert!((f(&by_dt["date"]["jd"]) - JD).abs() * 86_400.0 < 1.0);
    let range = ok(&s, &format!("/moon-phases?jd={jd_tt}&jd2={}&scale=tt", jd_tt + 40.0)).await;
    assert!((f(&range["end_date"]["jd"]) - (JD + 40.0)).abs() * 86_400.0 < 0.1);

    // With scale=tt the date that heads an answer says how far it is from Terrestrial Time;
    // without it, nothing is added.
    for query in [format!("jd={JD}"), format!("jd={JD}&scale=ut")] {
        let plain = ok(&s, &format!("/positions?{query}&bodies=mo")).await;
        assert!(plain["date"]["delta_t"].is_null() && plain["date"]["jd_tt"].is_null(), "{query}");
    }
    let with_tt = ok(&s, &format!("/positions?jd={}&scale=tt&bodies=mo", f(&v["jd_tt"]))).await;
    assert!((f(&with_tt["date"]["jd"]) - JD).abs() * 86_400.0 < 1e-3);
    assert!((f(&with_tt["date"]["jd_tt"]) - f(&v["jd_tt"])).abs() < 1e-8);
    assert!((f(&with_tt["date"]["delta_t"]) - f(&v["delta_t"])).abs() < 1e-6);

    // What the value rests on
    let old = ok(&s, "/delta-t?dt=1000-01-01").await;
    assert_eq!(old["basis"].as_str(), Some("historical"));
    assert!((f(&old["delta_t"]) - 1650.0).abs() < 2.0);
    let future = ok(&s, "/delta-t?dt=2100-01-01").await;
    assert_eq!(future["basis"].as_str(), Some("forecast"));
    assert!((80.0..100.0).contains(&f(&future["delta_t"])), "{}", future["delta_t"]);
    // Outside the supported range a date in Universal Time is still answered, and says so;
    // one in Terrestrial Time is refused, here and for every calculation.
    let (start, end) = (f(&v["range_start"]["jd"]), f(&v["range_end"]["jd"]));
    assert!(start < 1_460_000.0 && end > 2_497_000.0, "{start} {end}");
    for jd in [start - 400.0, end + 400.0] {
        let beyond = ok(&s, &format!("/delta-t?jd={jd}")).await;
        assert_eq!(beyond["basis"].as_str(), Some("extrapolated"));
        for path in ["/delta-t", "/positions", "/houses"] {
            let (status, body) = get(&s, &format!("{path}?jd={jd}&scale=tt&bodies=mo&loc=51.5,0")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{path} {jd}");
            assert!(body.to_string().contains("scale=tt is supported from"), "{body}");
        }
    }
    assert_eq!(get(&s, &format!("/delta-t?jd={}&scale=tt", end - 400.0)).await.0, StatusCode::OK);
    assert_eq!(get(&s, "/delta-t?dt=-0600-06-01&scale=tt").await.0, StatusCode::OK);
    assert_eq!(get(&s, &format!("/moon-phases?jd={JD}&jd2={}&scale=tt", end + 400.0)).await.0, StatusCode::BAD_REQUEST);

    assert_eq!(get(&s, &format!("/delta-t?jd={JD}&scale=tdb")).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(get(&s, &format!("/positions?jd={JD}&scale=tdb&bodies=mo")).await.0, StatusCode::BAD_REQUEST);

    // Bulk records each say their own scale.
    let records = serde_json::json!([
        { "ref": "ut", "lat": 19.0, "lng": 72.8, "jd": JD },
        { "ref": "tt", "lat": 19.0, "lng": 72.8, "jd": jd_tt, "scale": "tt" },
        { "ref": "bad", "lat": 19.0, "lng": 72.8, "jd": JD, "scale": "tdb" },
    ]);
    let (status, v) = post(&s, "/bulk/charts?bodies=su", records).await;
    assert_eq!((status, v["count"].as_u64(), v["errors"].as_array().unwrap().len()), (StatusCode::OK, Some(2), 1));
    let jd = |i: usize| f(&v["charts"][i]["date"]["jd"]);
    assert!((jd(0) - JD).abs() < 1e-9 && (jd(1) - JD).abs() * 86_400.0 < 1e-3);
}

#[tokio::test]
async fn eclipses_and_bodies_crossing_the_sun() {
    let Some(state) = state() else { return };
    // From 2024-01-01: a penumbral lunar eclipse, then the total solar eclipse of 8 April.
    let two = ok(&state, "/eclipses?dt=2024-01-01T00:00:00&num=2").await;
    assert_eq!((two["count"].as_u64(), two["eclipses"][0]["type"].as_str()), (Some(2), Some("penumbral")));
    let total = &two["eclipses"][1];
    assert_eq!((total["kind"].as_str(), total["type"].as_str(), total["central"].as_bool()), (Some("solar"), Some("total"), Some(true)));
    assert!((f(&total["jd"]) - 2_460_409.262).abs() < 0.001 && (f(&total["magnitude"]) - 1.0566).abs() < 0.002 && total.get("local").is_none());
    // One kind over a span, as seen from a place, with times as dates.
    let year = ok(&state, "/eclipses?dt=2024-01-01T00:00:00&days=366&kind=solar&loc=32.7767,-96.797&df=iso").await;
    assert_eq!((year["count"].as_u64(), year["kind"].as_str()), (Some(2), Some("solar")));
    let dallas = &year["eclipses"][0];
    assert_eq!((dallas["utc"].as_str(), dallas["local"]["type"].as_str()), (Some("2024-04-08T18:17:20Z"), Some("total")));
    assert!(dallas["local"]["central_start"]["utc"].as_str().unwrap().starts_with("2024-04-08T18:40:4") && f(&dallas["local"]["obscuration"]) == 1.0);
    assert!(year["eclipses"][1]["local"].is_null());
    let lunar = ok(&state, "/eclipses?dt=2022-11-01T00:00:00&num=1&kind=lunar&loc=32.7767,-96.797&df=iso").await;
    let e = &lunar["eclipses"][0];
    assert_eq!((e["type"].as_str(), e["local"]["visible"].as_bool()), (Some("total"), Some(true)));
    assert!(e["total"]["start_utc"].is_string() && e["partial"]["end_utc"].is_string() && f(&e["umbral_magnitude"]) > 1.3);
    for bad in ["/eclipses?kind=both", "/eclipses?jd=2451545&days=40000"] {
        assert_eq!(get(&state, bad).await.0, StatusCode::BAD_REQUEST, "{bad}");
    }

    // From the Earth, Mercury next crosses the Sun on 2032-11-13 and 2039-11-07.
    let mercury = ok(&state, "/solar-transits?dt=2026-12-28T00:00:00&num=2&df=iso").await;
    assert_eq!((mercury["ps"].as_str(), mercury["bodies"].to_string().as_str(), mercury["count"].as_u64()), (Some("geo"), r#"["me","ve"]"#, Some(2)));
    let first = &mercury["transits"][0];
    assert_eq!((first["key"].as_str(), first["kind"].as_str(), first["type"].as_str()), (Some("me"), Some("transit"), Some("full")));
    assert!(first["utc"].as_str().unwrap().starts_with("2032-11-13T08:54") && first["start_utc"].as_str().unwrap().starts_with("2032-11-13T06:4"));
    assert!(first["inner"]["end_utc"].as_str() < first["end_utc"].as_str() && f(&first["magnitude"]) < 0.01 && f(&first["separation"]) < f(&first["sun_radius"]));
    assert!(mercury["transits"][1]["utc"].as_str().unwrap().starts_with("2039-11-07T08:4"));
    // From Mars the Earth and the Moon cross it on 2084-11-10, when asked for.
    let mars = ok(&state, "/solar-transits?ps=areo&bodies=ea,mo&jd=2461402.5&num=2&df=iso").await;
    assert_eq!((mars["transits"][0]["key"].as_str(), mars["transits"][1]["key"].as_str()), (Some("ea"), Some("mo")));
    assert!(mars["transits"][0]["utc"].as_str().unwrap().starts_with("2084-11-10T"));
    assert_eq!(ok(&state, "/solar-transits?ps=areo&jd=2461402.5&num=1").await["bodies"].to_string(), r#"["me","ve"]"#);
    // From the Moon the Earth eclipses the Sun at each lunar eclipse.
    let moon = ok(&state, "/solar-transits?ps=seleno&bodies=ea&dt=2022-11-01T00:00:00&days=30").await;
    assert_eq!((moon["count"].as_u64(), moon["transits"][0]["kind"].as_str(), moon["transits"][0]["type"].as_str()), (Some(1), Some("eclipse"), Some("total")));
    assert!(f(&moon["transits"][0]["obscuration"]) == 1.0 && moon["transits"][0]["inner"]["start_jd"].is_f64());
    // From Jupiter, Mars can; from Mercury nothing does.
    assert_eq!(ok(&state, "/solar-transits?ps=jovi&jd=2461402.5&num=3").await["bodies"].to_string(), r#"["me","ve","ma"]"#);
    assert_eq!(ok(&state, "/solar-transits?ps=hermeo&jd=2461402.5").await["count"].as_u64(), Some(0));
    for bad in ["/solar-transits?ps=helio", "/solar-transits?ps=topo&loc=51,0", "/solar-transits?bodies=ma", "/solar-transits?bodies=mo", "/solar-transits?jd=2451545&years=600"] {
        assert_eq!(get(&state, bad).await.0, StatusCode::BAD_REQUEST, "{bad}");
    }
}

#[tokio::test]
async fn eclipses_before_and_after_a_date() {
    let Some(state) = state() else { return };
    // Round 2026-12-28: the lunar eclipse of 28 August before it, then the annular and penumbral eclipses of February 2027.
    let round = ok(&state, "/eclipses?bodies=su,mo&dt=2026-12-28T12:00:00&next=2&prev=1&df=iso").await;
    assert_eq!((round["count"].as_u64(), round["kind"].as_str()), (Some(3), Some("all")), "{round}");
    let when: Vec<&str> = round["eclipses"].as_array().unwrap().iter().map(|e| &e["utc"].as_str().unwrap()[..10]).collect();
    assert_eq!(when, ["2026-08-28", "2027-02-06", "2027-02-20"]);
    // `num` and `before` are the same parameters.
    assert_eq!(ok(&state, "/eclipses?dt=2026-12-28T12:00:00&num=2&before=1&df=iso").await["eclipses"], round["eclipses"]);
    // One body, and a span with those before it.
    let solar = ok(&state, "/eclipses?bodies=su&dt=2026-12-28T12:00:00&years=5&prev=2&df=iso").await;
    let list = solar["eclipses"].as_array().unwrap();
    assert!(solar["kind"] == "solar" && list.iter().all(|e| e["kind"] == "solar") && list[1]["utc"].as_str().unwrap().starts_with("2026-08-12"), "{solar}");
    assert!(list.len() >= 11 && list.windows(2).all(|w| w[0]["utc"].as_str() < w[1]["utc"].as_str()));
    assert_eq!(ok(&state, "/eclipses?bodies=mo&jd=2461403&next=1").await["kind"].as_str(), Some("lunar"));
    assert_eq!(get(&state, "/eclipses?bodies=su,mo,ve").await.0, StatusCode::BAD_REQUEST);
    // Transits: the last two of Mercury before the date, and the next.
    let mercury = ok(&state, "/solar-transits?bodies=me&dt=2026-12-28T12:00:00&next=1&prev=2&df=iso").await;
    let when: Vec<&str> = mercury["transits"].as_array().unwrap().iter().map(|e| &e["utc"].as_str().unwrap()[..10]).collect();
    assert_eq!(when, ["2016-05-09", "2019-11-11", "2032-11-13"]);
    // The stations still count theirs the same way.
    let stations = ok(&state, "/stations?bodies=me&jd=2461403&next=2&prev=1").await;
    assert_eq!(stations["bodies"][0]["stations"].as_array().unwrap().len(), 3);
}
