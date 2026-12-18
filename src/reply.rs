//! JSON replies, with every time in them written the way the request's `df` asks.
//!
//! Handlers build their answers with a Julian Day wherever a time appears, alone (`jd`,
//! `start_jd`, `end_jd`) or as a date object holding the Julian Day, the UTC date-time and
//! the Unix time together. [`Json`] holds an answer back from being written out until
//! [`format_times`], a layer over every route, has cut the times of its listings down to
//! the one form asked for. The dates that head an answer (`date`, `start_date`, `end_date`
//! and the like) stay whole.

use astro_calc_core::JdUt;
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

/// The layer that writes each answer out, its times in the form `df` asks for.
pub async fn format_times(request: Request, next: Next) -> Response {
    let format = match TimeFormat::from_query(request.uri().query()) {
        Ok(format) => format,
        Err(error) => return error.into_response(),
    };
    let mut response = next.run(request).await;
    match response.extensions_mut().remove::<Pending>() {
        Some(Pending(mut value)) => {
            write_times(&mut value, format);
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
    fn the_format_comes_from_the_query() {
        assert_eq!(TimeFormat::from_query(None).unwrap(), TimeFormat::Jd);
        assert_eq!(TimeFormat::from_query(Some("jd=2451545&df=iso")).unwrap(), TimeFormat::Iso);
        assert_eq!(TimeFormat::from_query(Some("df=UNIX&num=2")).unwrap(), TimeFormat::Unix);
        assert_eq!(TimeFormat::from_query(Some("df=all")).unwrap(), TimeFormat::All);
        assert!(TimeFormat::from_query(Some("df=nope")).is_err());
    }
}
