//! JSON replies, with every time in them written the way the request's `df` asks.
//!
//! Handlers build their answers with a Julian Day wherever a time appears, alone (`jd`,
//! `start_jd`, `end_jd`) or as a date object holding the Julian Day, the UTC date-time and
//! the Unix time together. [`Json`] holds an answer back from being written out until
//! [`format_times`], a layer over every route, has cut the times of its listings down to
//! the one form asked for. The dates that head an answer (`date`, `start_date`, `end_date`
//! and the like) stay whole, and with `scale=tt` also say how far they are from
//! Terrestrial Time.

use astro_calc_core::{DeltaT, DeltaTModel, JdTt, JdUt};
use axum::body::Body;
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use chrono::SecondsFormat;
use julian_day_converter::{julian_day_to_datetime, julian_day_to_unixtime};
use serde_json::{Value, json};

use crate::error::ApiError;

/// How the times of a response are written, as `df` asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimeFormat {
    /// A Julian Day (UT), under `jd`. The default.
    #[default]
    Jd,
    /// An ISO 8601 date-time in UTC, under `utc`.
    Iso,
    /// Seconds since 1970, under `unix`.
    Unix,
    /// All three together in every date object, in listings too; a time given alone stays
    /// a Julian Day.
    All,
}

impl TimeFormat {
    /// The format named by `df` in a query string; a Julian Day when it is absent or empty.
    pub fn from_query(query: Option<&str>) -> Result<Self, ApiError> {
        let named = query.unwrap_or_default().split('&').filter_map(|pair| pair.strip_prefix("df=")).next_back();
        match named.map(|key| key.trim().to_ascii_lowercase()).as_deref() {
            None | Some("" | "jd") => Ok(Self::Jd),
            Some("iso" | "utc") => Ok(Self::Iso),
            Some("unix") => Ok(Self::Unix),
            Some("all") => Ok(Self::All),
            Some(other) => Err(ApiError::bad(format!("unknown df: {other} (use jd, iso, unix or all)"))),
        }
    }

    /// The key a time is given under.
    fn key(self) -> &'static str {
        match self {
            Self::Jd | Self::All => "jd",
            Self::Iso => "utc",
            Self::Unix => "unix",
        }
    }
}

/// The keys of a date object.
const FORMS: [&str; 3] = ["jd", "utc", "unix"];

/// Writes the times of a response's listings in one form.
///
/// Within a list, a date object (one with `jd`, `utc` and `unix`) keeps only the key of
/// that form. Outside any list it stays whole: those are the dates that head the answer.
/// A Julian Day given alone under `jd`, `start_jd` or `end_jd` moves to `utc`, `start_utc`
/// or `end_utc`, or to `unix`, `start_unix` or `end_unix`, wherever it is.
pub fn write_times(v: &mut Value, format: TimeFormat) {
    if format != TimeFormat::All {
        write(v, format, false);
    }
}

fn write(v: &mut Value, format: TimeFormat, listed: bool) {
    let wanted = format.key();
    match v {
        Value::Array(items) => items.iter_mut().for_each(|item| write(item, format, true)),
        Value::Object(map) => {
            let whole = FORMS.iter().all(|form| map.contains_key(*form));
            let old = std::mem::take(map);
            for (key, mut value) in old {
                if whole && FORMS.contains(&key.as_str()) {
                    if !listed || key == wanted {
                        map.insert(key, value);
                    }
                    continue;
                }
                let stem = match key.as_str() {
                    "jd" => Some(""),
                    "start_jd" => Some("start_"),
                    "end_jd" => Some("end_"),
                    _ => None,
                };
                match (stem, value.as_f64()) {
                    (Some(stem), Some(jd)) if format != TimeFormat::Jd => {
                        map.insert(format!("{stem}{wanted}"), moment(jd)[wanted].take());
                    }
                    (Some(stem), None) if format != TimeFormat::Jd && value.is_null() => {
                        map.insert(format!("{stem}{wanted}"), Value::Null);
                    }
                    _ => {
                        write(&mut value, format, listed);
                        map.insert(key, value);
                    }
                }
            }
        }
        _ => {}
    }
}

/// A moment as Julian Day, ISO UTC string and Unix seconds: the one place a date object is
/// rendered, so every date in every response is converted the same way.
pub fn moment(jd: f64) -> Value {
    let utc = julian_day_to_datetime(jd).ok().map(|d| d.and_utc().to_rfc3339_opts(SecondsFormat::Secs, true));
    json!({ "jd": jd, "utc": utc, "unix": julian_day_to_unixtime(jd) })
}

/// [`moment`], or null without one.
pub fn opt_moment(jd: Option<JdUt>) -> Value {
    jd.map_or(Value::Null, |t| moment(t.value()))
}

/// Adds the dates of a request over a span of time to its response: the moment asked about
/// as `date`, and the two ends of the span as `start_date` and `end_date`. An open-ended
/// span has a `null` `end_date`.
pub fn with_dates(mut response: Value, jd: JdUt, start: f64, end: Option<f64>) -> Value {
    response["date"] = moment(jd.value());
    response["start_date"] = moment(start);
    response["end_date"] = end.map_or(Value::Null, moment);
    response
}

/// A JSON answer, held as a value until [`format_times`] writes it out.
pub struct Json<T>(pub T);

/// An answer on its way to [`format_times`].
#[derive(Clone)]
struct Pending(Value);

impl IntoResponse for Json<Value> {
    fn into_response(self) -> Response {
        let mut response = Response::new(Body::empty());
        response.extensions_mut().insert(Pending(self.0));
        response
    }
}

impl Json<Value> {
    /// Changes an answer that is on its way to [`format_times`], from a layer of the
    /// application's own inside it: to add what that layer knows about the request, say.
    /// Returns whether `response` held such an answer; an error does not.
    pub fn amend(response: &mut Response, change: impl FnOnce(&mut Value)) -> bool {
        match response.extensions_mut().get_mut::<Pending>() {
            Some(Pending(value)) => {
                change(value);
                true
            }
            None => false,
        }
    }
}

/// Whether the dates of the request are in Terrestrial Time (`scale=tt`), in which case
/// the dates that head the answer say how far they are from it. Without it ΔT is left out.
fn wants_delta_t(query: Option<&str>) -> bool {
    let named = query.unwrap_or_default().split('&').filter_map(|pair| pair.strip_prefix("scale=")).next_back();
    named.is_some_and(|key| key.trim().eq_ignore_ascii_case("tt"))
}

/// Adds to each date that heads an answer what separates it from Terrestrial Time: `delta_t`,
/// ΔT = TT − UT in seconds, and `jd_tt`, the same moment as a Julian Day in Terrestrial Time.
/// The dates are `date` and any other key ending in `_date`, at the top of the answer and in
/// each item of a list at the top of it, as in a bulk answer.
fn write_delta_t(value: &mut Value) {
    fn heads(object: &mut serde_json::Map<String, Value>) {
        for (key, date) in object.iter_mut() {
            let Some(jd) = (key == "date" || key.ends_with("_date")).then(|| date.get("jd").and_then(Value::as_f64)).flatten() else { continue };
            let jd = JdUt(jd);
            date["jd_tt"] = json!(JdTt::from_ut_with(jd, DeltaTModel::default()).value());
            date["delta_t"] = json!(DeltaTModel::default().seconds(jd));
        }
    }
    let Some(object) = value.as_object_mut() else { return };
    heads(object);
    for item in object.values_mut().filter_map(Value::as_array_mut).flatten() {
        if let Some(item) = item.as_object_mut() {
            heads(item);
        }
    }
}

/// The layer that writes each answer out, its times in the form `df` asks for.
pub async fn format_times(request: Request, next: Next) -> Response {
    let format = match TimeFormat::from_query(request.uri().query()) {
        Ok(format) => format,
        Err(error) => return error.into_response(),
    };
    let delta_t = wants_delta_t(request.uri().query());
    let mut response = next.run(request).await;
    match response.extensions_mut().remove::<Pending>() {
        Some(Pending(mut value)) => {
            write_times(&mut value, format);
            if delta_t {
                write_delta_t(&mut value);
            }
            (response.status(), axum::Json(value)).into_response()
        }
        None => response,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn written(format: TimeFormat) -> Value {
        let mut v = json!({
            "date": moment(2_451_545.0),
            "start_jd": 2_451_545.0,
            "items": [{ "jd": 2_451_545.0, "lng": 1.5 }, { "start_jd": 2_451_545.0, "end_jd": null }],
            "stations": [{ "jd": 2_451_545.0, "utc": "2000-01-01T12:00:00Z", "unix": 946_728_000, "kind": "retro" }],
            "bodies": [{ "key": "su", "rise": moment(2_451_545.0) }],
        });
        write_times(&mut v, format);
        v
    }

    #[test]
    fn one_form_in_listings() {
        let jd = written(TimeFormat::Jd);
        // The date that heads the answer stays whole.
        assert_eq!(jd["date"], moment(2_451_545.0));
        assert_eq!(jd["start_jd"], json!(2_451_545.0));
        assert_eq!(jd["items"], json!([{ "jd": 2_451_545.0, "lng": 1.5 }, { "start_jd": 2_451_545.0, "end_jd": null }]));
        assert_eq!(jd["stations"], json!([{ "jd": 2_451_545.0, "kind": "retro" }]));
        assert_eq!(jd["bodies"], json!([{ "key": "su", "rise": { "jd": 2_451_545.0 } }]));

        let iso = written(TimeFormat::Iso);
        assert_eq!(iso["date"], moment(2_451_545.0));
        assert_eq!(iso["start_utc"], json!("2000-01-01T12:00:00Z"));
        assert_eq!(iso["items"], json!([{ "utc": "2000-01-01T12:00:00Z", "lng": 1.5 }, { "start_utc": "2000-01-01T12:00:00Z", "end_utc": null }]));
        assert_eq!(iso["stations"], json!([{ "utc": "2000-01-01T12:00:00Z", "kind": "retro" }]));
        assert_eq!(iso["bodies"], json!([{ "key": "su", "rise": { "utc": "2000-01-01T12:00:00Z" } }]));

        let unix = written(TimeFormat::Unix);
        assert_eq!(unix["date"], moment(2_451_545.0));
        assert_eq!(unix["items"][1], json!({ "start_unix": 946_728_000, "end_unix": null }));
        assert_eq!(unix["bodies"][0]["rise"], json!({ "unix": 946_728_000 }));

        let all = written(TimeFormat::All);
        assert_eq!(all["bodies"][0]["rise"], moment(2_451_545.0));
        assert_eq!(all["items"][0], json!({ "jd": 2_451_545.0, "lng": 1.5 }));
    }

    #[test]
    fn delta_t_with_the_dates_that_head_an_answer() {
        assert!(wants_delta_t(Some("jd=1&scale=tt")) && wants_delta_t(Some("scale=TT")));
        assert!(!wants_delta_t(None) && !wants_delta_t(Some("jd=1")) && !wants_delta_t(Some("scale=ut")) && !wants_delta_t(Some("xscale=tt")));
        let mut v = json!({
            "date": moment(2_451_545.0), "end_date": null, "start_date": moment(2_451_544.0),
            "bodies": [{ "key": "su", "rise": moment(2_451_545.0) }],
            "results": [{ "ref": "a", "date": moment(2_451_545.0) }],
        });
        write_delta_t(&mut v);
        let delta_t = v["date"]["delta_t"].as_f64().unwrap();
        assert!((delta_t - 63.83).abs() < 0.05, "{delta_t}");
        assert!((v["date"]["jd_tt"].as_f64().unwrap() - 2_451_545.0 - delta_t / 86_400.0).abs() < 1e-9);
        assert!(v["start_date"]["delta_t"].is_number() && v["results"][0]["date"]["jd_tt"].is_number());
        // Not the times of a listing, nor a date that is absent
        assert_eq!(v["bodies"][0]["rise"], moment(2_451_545.0));
        assert!(v["end_date"].is_null());
    }

    #[test]
    fn the_format_comes_from_the_query() {
        assert_eq!(TimeFormat::from_query(None).unwrap(), TimeFormat::Jd);
        assert_eq!(TimeFormat::from_query(Some("jd=2451545&df=iso")).unwrap(), TimeFormat::Iso);
        assert_eq!(TimeFormat::from_query(Some("df=UNIX&num=2")).unwrap(), TimeFormat::Unix);
        assert_eq!(TimeFormat::from_query(Some("df=all")).unwrap(), TimeFormat::All);
        assert!(TimeFormat::from_query(Some("df=nope")).is_err());
    }
}
