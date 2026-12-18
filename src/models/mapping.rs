//! How a spreadsheet's columns feed the fields of a record: the mapping a client sends, or
//! one guessed from the names of the columns.

use fuzzy_datetime::DateOrder;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use spreadsheet_to_json::heck::ToSnakeCase;

use crate::error::ApiError;
use crate::models::sheet::tag_source;

/// Which bulk calculation a sheet is for: it decides the shape of the mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Charts,
    Pairs,
    OneToMany,
    ManyToMany,
}

impl Target {
    pub(crate) fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "charts" | "chart" => Some(Self::Charts),
            "pairs" | "aspects-pairs" => Some(Self::Pairs),
            "one-to-many" | "aspects-one-to-many" => Some(Self::OneToMany),
            "many-to-many" | "aspects-many-to-many" => Some(Self::ManyToMany),
            _ => None,
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Charts => "charts",
            Self::Pairs => "pairs",
            Self::OneToMany => "one-to-many",
            Self::ManyToMany => "many-to-many",
        }
    }

    pub(crate) fn endpoint(self) -> &'static str {
        match self {
            Self::Charts => "/bulk/charts/sheet",
            Self::Pairs => "/bulk/aspects/pairs/sheet",
            Self::OneToMany => "/bulk/aspects/one-to-many/sheet",
            Self::ManyToMany => "/bulk/aspects/many-to-many/sheet",
        }
    }

    /// The records each row holds, as the mapping names them.
    pub(crate) fn roles(self) -> &'static [&'static str] {
        if self == Self::Pairs { &["a", "b"] } else { &["record"] }
    }
}

/// Which column feeds each field of one record. Every value is a column's key: its header
/// in snake case.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FieldMap {
    /// The record's reference. Without one, a record is named after its row: `row-7`.
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// The moment: one column with date and time, or `date` with an optional `time`, or `jd`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jd: Option<String>,
    /// Hours the written time is ahead of UTC (`5.5`, or `+05:30`); or `offset_min` for the
    /// same in minutes (`330`), or `tzo` in seconds (`19800`), as a record's own `tzo`. UTC
    /// without any of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset_min: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tzo: Option<String>,
    /// The place: `lat` and `lng`, or `latlng` for one column holding both.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lat: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lng: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latlng: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
    /// Tag name to column: echoed back with the record and matched by the `tags` filter.
    /// A column whose cells hold several values is given as `{ "column": …, "split": "," }`,
    /// and its tag is then the list of them.
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub tags: Map<String, Value>,
    /// How this record's dates are read where they do not begin with the year: `dmy` or
    /// `mdy`. Without it the mapping's own `date_order` applies, or the column decides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_order: Option<String>,
    /// `decimal` where the time column holds hours as a decimal number, so that `17.45` is
    /// 17:27. Without it `17.45` is a time written with a dot: 17:45.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_format: Option<String>,
}

impl FieldMap {
    /// The columns named, each with the field that names it.
    pub(crate) fn columns(&self) -> Vec<(&'static str, &str)> {
        let named = [
            ("ref", &self.reference),
            ("dt", &self.dt),
            ("date", &self.date),
            ("time", &self.time),
            ("jd", &self.jd),
            ("offset", &self.offset),
            ("offset_min", &self.offset_min),
            ("tzo", &self.tzo),
            ("lat", &self.lat),
            ("lng", &self.lng),
            ("latlng", &self.latlng),
            ("alt", &self.alt),
        ];
        let mut list: Vec<(&'static str, &str)> = named.into_iter().filter_map(|(field, column)| column.as_deref().map(|c| (field, c))).collect();
        list.extend(self.tags.values().filter_map(|tag| tag_source(tag).map(|(column, _)| ("tags", column))));
        list
    }

    /// Column names as the reader keys them, so that "Birth Date" finds `birth_date`.
    fn normalised(mut self) -> Self {
        let tidy = |column: &mut Option<String>| *column = column.take().map(|c| c.trim().to_snake_case()).filter(|c| !c.is_empty());
        for column in [
            &mut self.reference,
            &mut self.dt,
            &mut self.date,
            &mut self.time,
            &mut self.jd,
            &mut self.offset,
            &mut self.offset_min,
            &mut self.tzo,
            &mut self.lat,
            &mut self.lng,
            &mut self.latlng,
            &mut self.alt,
        ] {
            tidy(column);
        }
        for tag in self.tags.values_mut() {
            match tag {
                Value::String(c) => *c = c.trim().to_snake_case(),
                Value::Object(source) => {
                    if let Some(Value::String(c)) = source.get_mut("column") {
                        *c = c.trim().to_snake_case();
                    }
                }
                _ => {}
            }
        }
        self.tags.retain(|_, tag| tag_source(tag).is_some_and(|(column, _)| !column.is_empty()));
        self
    }

    /// What stops this from yielding records: columns the sheet lacks, and a moment or a
    /// place that no column supplies.
    pub(crate) fn problems(&self, role: &str, keys: &[String], problems: &mut Vec<String>) {
        for (field, column) in self.columns() {
            if !keys.iter().any(|k| k == column) {
                problems.push(format!("{role}.{field}: the sheet has no column \"{column}\""));
            }
        }
        if self.dt.is_none() && self.date.is_none() && self.jd.is_none() {
            problems.push(format!("{role}: no column gives the moment: map dt, or date (with time), or jd"));
        }
        if self.latlng.is_none() && (self.lat.is_none() || self.lng.is_none()) {
            problems.push(format!("{role}: no column gives the place: map lat and lng, or latlng"));
        }
    }
}

/// How a sheet is read and fitted to the records of a bulk request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Mapping {
    /// The worksheet, by name or by position from 0. The first unless given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheet: Option<Value>,
    /// The row holding the column headers, counted from 1 as a spreadsheet shows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header_row: Option<usize>,
    /// How a date such as 03/04/1999 is read: `dmy` or `mdy`. Without it the order is worked
    /// out from the column's own dates, day first where none of them settles it. A date that
    /// begins with the year is read as such whatever this says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_order: Option<String>,
    /// Whether numbers written as text use a comma for the decimal point: `49,3838`.
    pub decimal_comma: bool,
    /// The one record of each row (charts, one-to-many, many-to-many).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<FieldMap>,
    /// The two records of each row (pairs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub a: Option<FieldMap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub b: Option<FieldMap>,
    /// One-to-many: the sheet row that holds the source record; the others are the targets.
    /// The first data row unless given, or unless the request carries its own `source`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_row: Option<usize>,
    /// The same mapping the other way round, column to field: `{ "partner_a_name": "a.ref",
    /// "partner_a_gender": "a.tags.gender" }`. A field is one of a record's (`name` will do for
    /// `ref`), after `a.` or `b.` for a pair; `tags.x` makes the column tag `x`, and `tags.x[]`
    /// makes it a list, the cell parted on commas. Given, it stands in place of `record`, `a`
    /// and `b`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub columns: Option<Map<String, Value>>,
    /// The offset from UTC, in seconds, of every time that has none of its own: no offset
    /// written after it, and none in an offset column. `19800` for a sheet of times kept at
    /// +05:30. Without it such times are UTC.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tzo: Option<i64>,
}

impl Mapping {
    pub(crate) fn role(&self, role: &str) -> Option<&FieldMap> {
        match role {
            "a" => self.a.as_ref(),
            "b" => self.b.as_ref(),
            _ => self.record.as_ref(),
        }
    }

    fn normalised(mut self) -> Self {
        self.record = self.record.map(FieldMap::normalised);
        self.a = self.a.map(FieldMap::normalised);
        self.b = self.b.map(FieldMap::normalised);
        self
    }

    /// Turns `columns`, the mapping given column to field, into the records' own field maps.
    /// Two columns may not feed one field.
    pub(crate) fn resolved(mut self) -> Result<Self, ApiError> {
        let Some(columns) = self.columns.take() else { return Ok(self.normalised()) };
        let (mut record, mut a, mut b) = (None, None, None);
        for (column, path) in &columns {
            // The field alone, or with how the column is written: { "field": "a.date", "format": "mdy" }.
            let (path, format) = match path {
                Value::String(path) => (path.trim(), None),
                Value::Object(given) => match given.get("field") {
                    Some(Value::String(path)) => (path.trim(), given.get("format").and_then(Value::as_str).map(str::trim).filter(|f| !f.is_empty())),
                    _ => return Err(ApiError::bad(format!("columns.{column}: an object needs a \"field\", such as \"a.date\""))),
                },
                Value::Null => continue,
                _ => return Err(ApiError::bad(format!("columns.{column}: the field must be text, such as \"a.ref\""))),
            };
            if path.is_empty() {
                continue;
            }
            let (fields, field) = match path.split_once('.') {
                Some(("a", field)) => (&mut a, field),
                Some(("b", field)) => (&mut b, field),
                Some(("record", field)) => (&mut record, field),
                _ => (&mut record, path),
            };
            let fields: &mut FieldMap = fields.get_or_insert_with(FieldMap::default);
            if let Some(tag) = field.strip_prefix("tags.") {
                let (tag, list) = tag.strip_suffix("[]").map_or((tag, false), |tag| (tag, true));
                if tag.is_empty() {
                    return Err(ApiError::bad(format!("columns.{column}: a tag needs a name: tags.gender")));
                }
                fields.tags.insert(tag.to_string(), if list { json!({ "column": column, "split": "," }) } else { json!(column) });
                continue;
            }
            let slot = match field {
                "ref" | "name" => &mut fields.reference,
                "dt" => &mut fields.dt,
                "date" => &mut fields.date,
                "time" => &mut fields.time,
                "jd" => &mut fields.jd,
                "offset" => &mut fields.offset,
                "offset_min" => &mut fields.offset_min,
                "tzo" => &mut fields.tzo,
                "lat" => &mut fields.lat,
                "lng" => &mut fields.lng,
                "latlng" => &mut fields.latlng,
                "alt" => &mut fields.alt,
                _ => return Err(ApiError::bad(format!("columns.{column}: unknown field \"{path}\""))),
            };
            if let Some(other) = slot.replace(column.clone()) {
                return Err(ApiError::bad(format!("columns \"{other}\" and \"{column}\" both map to {path}")));
            }
            match (field, format) {
                ("dt" | "date", Some(format)) => fields.date_order = Some(format.to_string()),
                ("time", Some(format)) => fields.time_format = Some(format.to_string()),
                (_, Some(_)) => return Err(ApiError::bad(format!("columns.{column}: only a date or a time column has a format"))),
                _ => {}
            }
        }
        (self.record, self.a, self.b) = (record, a, b);
        Ok(self.normalised())
    }

    /// The field each column feeds, as a path: `ref`, `tags.gender`, or `a.dt` in a pair.
    pub(crate) fn column_targets(&self, target: Target) -> Map<String, Value> {
        let mut targets = Map::new();
        for role in target.roles() {
            let Some(fields) = self.role(role) else { continue };
            let prefix = if *role == "record" { String::new() } else { format!("{role}.") };
            for (field, column) in fields.columns().into_iter().filter(|(field, _)| *field != "tags") {
                targets.insert(column.to_string(), json!(format!("{prefix}{field}")));
            }
            for (tag, source) in &fields.tags {
                if let Some((column, split)) = tag_source(source) {
                    targets.insert(column.to_string(), json!(format!("{prefix}tags.{tag}{}", if split.is_some() { "[]" } else { "" })));
                }
            }
        }
        targets
    }

    /// The order the client fixed for a record's dates that do not begin with the year, if
    /// it did: the record's own, or else the mapping's.
    pub(crate) fn date_order(&self, role: &str) -> Result<Option<DateOrder>, ApiError> {
        let given = self.role(role).and_then(|fields| fields.date_order.as_deref()).or(self.date_order.as_deref());
        match given.map(|o| o.trim().to_ascii_lowercase()).as_deref() {
            None | Some("") | Some("auto") => Ok(None),
            Some("ymd") => Ok(Some(DateOrder::YMD)),
            Some("dmy") => Ok(Some(DateOrder::DMY)),
            Some("mdy") => Ok(Some(DateOrder::MDY)),
            Some(other) => Err(ApiError::bad(format!("a date format must be dmy, mdy, ymd or auto, not {other}"))),
        }
    }

    /// Whether a record's time column holds hours as a decimal number.
    pub(crate) fn decimal_hours(&self, role: &str) -> Result<bool, ApiError> {
        match self.role(role).and_then(|fields| fields.time_format.as_deref()).map(|f| f.trim().to_ascii_lowercase()).as_deref() {
            None | Some("") | Some("auto") | Some("clock") => Ok(false),
            Some("decimal") => Ok(true),
            Some(other) => Err(ApiError::bad(format!("a time format must be decimal, clock or auto, not {other}"))),
        }
    }

    /// Everything that keeps the mapping from fitting the sheet for this target.
    pub(crate) fn problems(&self, target: Target, keys: &[String]) -> Vec<String> {
        let mut problems = Vec::new();
        for role in target.roles() {
            match self.role(role) {
                Some(fields) => fields.problems(role, keys, &mut problems),
                None => problems.push(format!("the mapping has no \"{role}\"")),
            }
        }
        problems
    }
}

/// Names a column may go by, for each field a mapping can be guessed for.
const SYNONYMS: [(&str, &[&str]); 12] = [
    ("ref", &["ref", "reference", "id", "name", "full_name", "label", "title"]),
    ("dt", &["dt", "datetime", "date_time", "dob", "date_of_birth", "birth_datetime", "birth_date_time", "born", "timestamp"]),
    ("date", &["date", "birth_date", "birthdate", "day"]),
    ("time", &["time", "birth_time", "birthtime", "tob", "time_of_birth"]),
    ("jd", &["jd", "julian_day", "julian_date"]),
    ("offset", &["offset", "utc_offset", "tz_offset", "tz", "timezone", "time_zone", "gmt_offset"]),
    ("offset_min", &["offset_min", "offset_mins", "offset_minutes", "utc_offset_minutes", "tz_minutes", "tzom"]),
    ("tzo", &["tzo", "tzos", "tz_seconds", "offset_seconds"]),
    ("lat", &["lat", "latitude"]),
    ("lng", &["lng", "lon", "long", "longitude"]),
    ("latlng", &["latlng", "lat_lng", "lat_long", "coordinates", "coords", "pob", "place_of_birth", "location", "geo"]),
    ("alt", &["alt", "altitude", "elevation"]),
];

/// The column that looks like `field` for a record, among `keys`. `affixes` are the ways the
/// record's columns are told apart from another's: a prefix (`a_`) or a suffix (`_a`).
fn guess(field: &str, keys: &[String], prefixes: &[String], suffixes: &[String]) -> Option<String> {
    let names = SYNONYMS.iter().find(|(f, _)| *f == field)?.1;
    for name in names {
        let candidates = prefixes.iter().map(|p| format!("{p}{name}")).chain(suffixes.iter().map(|s| format!("{name}{s}")));
        for candidate in candidates {
            if keys.contains(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// The likeliest mapping of one record's fields.
fn guess_fields(keys: &[String], prefixes: &[String], suffixes: &[String]) -> FieldMap {
    let find = |field: &str| guess(field, keys, prefixes, suffixes);
    let mut fields = FieldMap { reference: find("ref"), jd: find("jd"), offset: find("offset"), offset_min: find("offset_min"), tzo: find("tzo"), alt: find("alt"), ..FieldMap::default() };
    // One way to the moment and one to the place: a single column where there is one.
    fields.dt = find("dt");
    if fields.dt.is_none() {
        fields.date = find("date");
        fields.time = find("time");
    }
    (fields.lat, fields.lng) = (find("lat"), find("lng"));
    if fields.lat.is_none() || fields.lng.is_none() {
        (fields.lat, fields.lng) = (None, None);
        fields.latlng = find("latlng");
    }
    fields
}

/// A mapping guessed from the column names, for the client to correct.
pub(crate) fn suggest(target: Target, keys: &[String]) -> Mapping {
    let plain = || guess_fields(keys, &[String::new()], &[]);
    let of = |letter: &str, number: &str| {
        let prefixes: Vec<String> = ["", "person_", "partner_", "chart_", "p"].iter().flat_map(|p| [format!("{p}{letter}_"), format!("{p}{number}_")]).collect();
        let suffixes = vec![format!("_{letter}"), format!("_{number}")];
        guess_fields(keys, &prefixes, &suffixes)
    };
    match target {
        Target::Pairs => Mapping { a: Some(of("a", "1")), b: Some(of("b", "2")), ..Mapping::default() },
        _ => Mapping { record: Some(plain()), ..Mapping::default() },
    }
}
