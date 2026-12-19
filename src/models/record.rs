//! The records of a bulk request: a moment and a place each, alone or in pairs.

use astro_calc_core::{ChartInput, FromIsoString, GeoPos, JdUt};

use crate::models::params::TimeScale;
use serde::Deserialize;
use serde_json::{Value, json};

/// One record: a moment and a place, with the client's own reference and tags.
#[derive(Debug, Clone, Deserialize)]
pub struct Record {
    /// The client's identifier, echoed back.
    #[serde(rename = "ref")]
    pub reference: String,
    pub lat: f64,
    pub lng: f64,
    #[serde(default)]
    pub alt: f64,
    /// Date-time, `YYYY-MM-DDThh:mm:ss` with an optional `Z`: UTC unless `tzo` is given.
    pub dt: Option<String>,
    /// Seconds `dt` is ahead of UTC: 3600 for +01:00, -18000 for -05:00, 19800 for +05:30.
    /// Any whole number of seconds within a day, so that local solar time can be given.
    pub tzo: Option<i64>,
    /// Julian Day; takes precedence over `dt`.
    pub jd: Option<f64>,
    /// The time scale of `dt` or `jd`: `ut` (the default) or `tt`, Terrestrial Time.
    pub scale: Option<String>,
    /// Anything the client wants back; also used by the `tags` filter.
    #[serde(default)]
    pub tags: Value,
}

impl Record {
    /// The record as the input of a calculation, under `key`. Fails if its date or place is
    /// missing or invalid.
    pub fn input(&self, key: usize) -> Result<ChartInput<usize>, String> {
        let scale = TimeScale::parse(self.scale.as_deref())?;
        let jd = match (self.jd, &self.dt) {
            (Some(jd), _) if jd.is_finite() => JdUt(jd),
            (Some(_), _) => return Err("invalid jd".into()),
            (None, Some(dt)) => {
                let written = JdUt::from_iso(dt.trim().trim_end_matches(['Z', 'z'])).map_err(|_| format!("invalid date-time: {dt}"))?;
                match self.tzo {
                    Some(tzo) if tzo.abs() > 86_400 => return Err(format!("invalid tzo: {tzo} (seconds, within a day)")),
                    Some(tzo) => written.add_days(-(tzo as f64) / 86_400.0),
                    None => written,
                }
            }
            (None, None) => return Err("a date is required: dt or jd".into()),
        };
        let jd = scale.to_ut(jd.value())?;
        let geo = GeoPos::new(self.lat, self.lng, self.alt).map_err(|e| format!("invalid location: {e}"))?;
        Ok(ChartInput::new(key, jd, geo))
    }

    /// What identifies the record in an answer: its `ref`, and its `tzo` and `tags` if any.
    pub fn label(&self) -> Value {
        let mut label = json!({ "ref": self.reference });
        if let Some(tzo) = self.tzo {
            label["tzo"] = json!(tzo);
        }
        if !self.tags.is_null() {
            label["tags"] = self.tags.clone();
        }
        label
    }

    /// Whether every `key:value` of the filter is among the record's tags. A tag that is a
    /// list matches if any of its members does.
    pub fn has_tags(&self, filter: &[(String, String)]) -> bool {
        fn is(value: &Value, wanted: &str) -> bool {
            match value {
                Value::String(s) => s == wanted,
                Value::Null => false,
                Value::Array(members) => members.iter().any(|member| is(member, wanted)),
                // Numbers and booleans are compared by their JSON text.
                other => {
                    let text = other.to_string();
                    text == wanted
                }
            }
        }
        filter.iter().all(|(key, wanted)| self.tags.get(key).is_some_and(|value| is(value, wanted)))
    }
}

/// Two records to be compared with each other.
#[derive(Debug, Deserialize)]
pub struct Pair {
    pub a: Record,
    pub b: Record,
}
