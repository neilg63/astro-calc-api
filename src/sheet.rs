//! Spreadsheets as the source of the bulk endpoints: a workbook or CSV file is uploaded in
//! place of the JSON list, with a mapping that says which column feeds each field of a record.
//!
//! It takes two steps. `POST /bulk/sheet/preview` reads the file and answers with its
//! columns, its first rows and a suggested mapping. The four `…/sheet` endpoints then take
//! the file again with the mapping the client settled on, turn each row into the record the
//! JSON endpoints accept, and run the same calculation. Nothing is kept between the two.
//!
//! A record's fields may be spread over the columns differently from sheet to sheet, so a
//! mapping can combine or split them: the moment is one date-time column, or a date and a
//! time column, or a Julian Day, with an optional offset from UTC; the place is a latitude
//! and a longitude column, or one column holding both.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use alphanumeric::{DecimalSeparator, detect_column_format};
use axum::Json;
use axum::extract::{Multipart, State};
use axum::http::StatusCode;
use chrono::{NaiveDateTime, NaiveTime};
use fuzzy_datetime::{DateOptions, DateOrder, detect_date_format_from_list, fuzzy_to_datetime};
use julian_day_converter::JulianDay;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use spreadsheet_to_json::heck::ToSnakeCase;
use spreadsheet_to_json::{DateTimeMode, OptionSet, process_spreadsheet_direct};

use crate::AppState;
use crate::bulk::{self, MAX_RECORDS, Record};
use crate::error::ApiError;
use crate::params::Q;

type Reply = Result<Json<Value>, ApiError>;
type App = State<Arc<AppState>>;

/// Rows a preview shows.
const PREVIEW_ROWS: usize = 20;
/// Rows a preview reads to work out how the dates, times and numbers are written.
const PREVIEW_SCAN: usize = 1000;
/// The kinds of file that can be read, by extension.
const EXTENSIONS: [&str; 7] = ["xlsx", "xlsm", "xlsb", "xls", "ods", "csv", "tsv"];

fn unprocessable(message: impl Into<String>) -> ApiError {
    ApiError { status: StatusCode::UNPROCESSABLE_ENTITY, message: message.into() }
}

/// Which bulk calculation a sheet is for: it decides the shape of the mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Charts,
    Pairs,
    OneToMany,
    ManyToMany,
}

impl Target {
    fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "charts" | "chart" => Some(Self::Charts),
            "pairs" | "aspects-pairs" => Some(Self::Pairs),
            "one-to-many" | "aspects-one-to-many" => Some(Self::OneToMany),
            "many-to-many" | "aspects-many-to-many" => Some(Self::ManyToMany),
            _ => None,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Charts => "charts",
            Self::Pairs => "pairs",
            Self::OneToMany => "one-to-many",
            Self::ManyToMany => "many-to-many",
        }
    }

    fn endpoint(self) -> &'static str {
        match self {
            Self::Charts => "/bulk/charts/sheet",
            Self::Pairs => "/bulk/aspects/pairs/sheet",
            Self::OneToMany => "/bulk/aspects/one-to-many/sheet",
            Self::ManyToMany => "/bulk/aspects/many-to-many/sheet",
        }
    }

    /// The records each row holds, as the mapping names them.
    fn roles(self) -> &'static [&'static str] {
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

impl FieldMap {
    /// The columns named, each with the field that names it.
    fn columns(&self) -> Vec<(&'static str, &str)> {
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
    fn problems(&self, role: &str, keys: &[String], problems: &mut Vec<String>) {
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

impl Mapping {
    fn role(&self, role: &str) -> Option<&FieldMap> {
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
    fn resolved(mut self) -> Result<Self, ApiError> {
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
    fn column_targets(&self, target: Target) -> Map<String, Value> {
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
    fn date_order(&self, role: &str) -> Result<Option<DateOrder>, ApiError> {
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
    fn decimal_hours(&self, role: &str) -> Result<bool, ApiError> {
        match self.role(role).and_then(|fields| fields.time_format.as_deref()).map(|f| f.trim().to_ascii_lowercase()).as_deref() {
            None | Some("") | Some("auto") | Some("clock") => Ok(false),
            Some("decimal") => Ok(true),
            Some(other) => Err(ApiError::bad(format!("a time format must be decimal, clock or auto, not {other}"))),
        }
    }

    /// Everything that keeps the mapping from fitting the sheet for this target.
    fn problems(&self, target: Target, keys: &[String]) -> Vec<String> {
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

/// A file written out for the reader, which opens a path; removed when this is dropped.
struct TempFile(PathBuf);

impl TempFile {
    fn write(bytes: &[u8], extension: &str) -> Result<Self, ApiError> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let name = format!("astro-calc-sheet-{}-{nanos}-{}.{extension}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, bytes).map_err(|e| ApiError { status: StatusCode::INTERNAL_SERVER_ERROR, message: format!("the upload could not be stored: {e}") })?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// What a request's form carried.
struct Upload {
    name: String,
    extension: String,
    bytes: Vec<u8>,
    mapping: Option<Mapping>,
    /// One-to-many: the source record, given apart from the sheet.
    source: Option<Value>,
}

/// Reads the form: a `file` part, and optional `mapping` and `source` parts holding JSON.
async fn upload(mut form: Multipart, max_bytes: usize) -> Result<Upload, ApiError> {
    let bad_form = |e: axum::extract::multipart::MultipartError| ApiError { status: e.status(), message: format!("invalid form: {}", e.body_text()) };
    let (mut file, mut mapping, mut source) = (None, None, None);
    while let Some(part) = form.next_field().await.map_err(bad_form)? {
        match part.name().unwrap_or_default() {
            "file" => {
                let name = part.file_name().unwrap_or_default().to_string();
                let bytes = part.bytes().await.map_err(bad_form)?;
                if bytes.len() > max_bytes {
                    let mb = |bytes: usize| (bytes as f64 / 1024.0 / 1024.0 * 100.0).round() / 100.0;
                    return Err(ApiError { status: StatusCode::PAYLOAD_TOO_LARGE, message: format!("the file is too large: {} MB (limit {} MB)", mb(bytes.len()), mb(max_bytes)) });
                }
                file = Some((name, bytes.to_vec()));
            }
            "mapping" => {
                let text = part.text().await.map_err(bad_form)?;
                if !text.trim().is_empty() {
                    mapping = Some(serde_json::from_str::<Mapping>(&text).map_err(|e| ApiError::bad(format!("invalid mapping: {e}")))?.resolved()?);
                }
            }
            "source" => {
                let text = part.text().await.map_err(bad_form)?;
                if !text.trim().is_empty() {
                    source = Some(serde_json::from_str::<Value>(&text).map_err(|e| ApiError::bad(format!("invalid source: {e}")))?);
                }
            }
            _ => {}
        }
    }
    let (name, bytes) = file.ok_or_else(|| ApiError::bad("a spreadsheet is required in the form's \"file\" part"))?;
    if bytes.is_empty() {
        return Err(ApiError::bad("the file is empty"));
    }
    let extension = Path::new(&name).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    if !EXTENSIONS.contains(&extension.as_str()) {
        return Err(ApiError::bad(format!("the file's name must end in one of .{}: it says what kind of file it is", EXTENSIONS.join(", ."))));
    }
    Ok(Upload { name, extension, bytes, mapping, source })
}

/// A sheet as read: its columns and rows, and where the rows sit in the file.
#[derive(Debug, Clone)]
pub struct Table {
    /// The workbook's sheets; one named `single` for a CSV file.
    pub sheets: Vec<String>,
    /// The column keys, in order: each header in snake case.
    pub keys: Vec<String>,
    pub rows: Vec<Map<String, Value>>,
    /// The header row and the first row of data, counted from 1 as a spreadsheet shows them.
    pub header_row: usize,
    pub first_row: usize,
}

impl Table {
    /// Reads at most `max` rows of the sheet the mapping chooses. Cells keep their natural
    /// type: numbers are numbers, and a spreadsheet's date cells arrive as
    /// `YYYY-MM-DDThh:mm:ss`. Blocks while it reads.
    pub fn read(path: &Path, extension: &str, mapping: &Mapping, max: usize) -> Result<Self, ApiError> {
        let mut opts = OptionSet::new(&path.to_string_lossy());
        match &mapping.sheet {
            None | Some(Value::Null) => {}
            Some(Value::String(name)) if !name.trim().is_empty() => opts = opts.sheet_name(name.trim()),
            Some(Value::String(_)) => {}
            Some(Value::Number(n)) => match n.as_u64() {
                Some(index) => opts = opts.sheet_index(index as u32),
                None => return Err(ApiError::bad("sheet must be a name or a position from 0")),
            },
            Some(_) => return Err(ApiError::bad("sheet must be a name or a position from 0")),
        }
        if let Some(row) = mapping.header_row {
            if row == 0 {
                return Err(ApiError::bad("header_row counts from 1"));
            }
            opts = opts.header_row(row - 1);
        }
        opts.rows.datetime_mode = DateTimeMode::Simple;
        opts.max = Some(max.min(u32::MAX as usize) as u32);
        let result = process_spreadsheet_direct(&opts).map_err(|e| {
            let hint = if extension == "xls" { " (a web page saved under an .xls name cannot be read)" } else { "" };
            unprocessable(format!("the file could not be read as .{extension}: {e}{hint}"))
        })?;
        if result.keys.is_empty() {
            return Err(unprocessable("the sheet has no columns"));
        }
        let rows = result.to_vec().into_iter().map(|row| row.into_iter().collect()).collect();
        Ok(Self {
            sheets: result.sheets.clone(),
            keys: result.keys.clone(),
            rows,
            header_row: result.header_row_index.map_or(0, |i| i + 1),
            first_row: result.body_start_index + 1,
        })
    }

    /// Makes time strings of the times that were read as numbers. A time written with a dot,
    /// `17.45`, reaches here as a decimal, from a CSV file and from a spreadsheet alike, and
    /// has lost any final zero on the way: 17.3 was 17.30. Each becomes `17:45`, `17:30`.
    /// Where the mapping says the column holds decimal hours, 17.45 becomes `17:27:00`.
    fn time_strings(&mut self, mapping: &Mapping, target: Target) {
        let columns: Vec<(&String, bool)> =
            target.roles().iter().filter_map(|role| Some((mapping.role(role)?.time.as_ref()?, mapping.decimal_hours(role).unwrap_or(false)))).collect();
        for row in &mut self.rows {
            for (column, decimal_hours) in &columns {
                let Some(cell) = row.get_mut(column.as_str()) else { continue };
                let written = if cell.is_number() { cell.as_f64() } else { cell.as_str().filter(|_| *decimal_hours).and_then(|t| t.trim().parse().ok()) };
                if let Some(clock) = written.and_then(|hours| number_time(hours, *decimal_hours)) {
                    *cell = json!(clock);
                }
            }
        }
    }

    /// How the mapped date and time columns are written, for each record of a row.
    fn formats(&self, mapping: &Mapping, target: Target) -> Value {
        let cells = |column: &String| -> Vec<&Value> { self.rows.iter().filter_map(|row| row.get(column.as_str())).collect() };
        let of = |role: &&str| {
            let fields = mapping.role(role)?;
            let date = fields.dt.as_ref().or(fields.date.as_ref()).map(|c| DateFormat::detect(cells(c).into_iter()).json(c));
            let time = fields.time.as_ref().and_then(|c| {
                let (pattern, example) = time_format(cells(c).into_iter())?;
                Some(json!({ "column": c, "pattern": pattern, "example": example, "numeric": times_are_numbers(cells(c).into_iter()) }))
            });
            Some(((*role).to_string(), json!({ "date": date, "time": time })))
        };
        Value::Object(target.roles().iter().filter_map(of).collect())
    }

    /// The sheet row of the row at `index`.
    fn row_number(&self, index: usize) -> usize {
        self.first_row + index
    }
}

/// The column a tag is read from, and what parts its cells into a list if they hold several
/// values: the tag is given as the column's key, or as `{ "column": …, "split": "," }`.
fn tag_source(tag: &Value) -> Option<(&str, Option<&str>)> {
    match tag {
        Value::String(column) => Some((column, None)),
        Value::Object(source) => Some((source.get("column")?.as_str()?, source.get("split").and_then(Value::as_str).filter(|s| !s.is_empty()))),
        _ => None,
    }
}

/// A time held as a number, as a time string. Hours and minutes parted by a dot unless the
/// number is `decimal_hours`: 17.3 is `17:30` the first way and `17:18:00` the second.
fn number_time(written: f64, decimal_hours: bool) -> Option<String> {
    if !(0.0..=24.0).contains(&written) {
        return None;
    }
    if decimal_hours {
        let seconds = (written * 3600.0).round() as u32;
        return Some(format!("{}:{:02}:{:02}", seconds / 3600, seconds % 3600 / 60, seconds % 60));
    }
    let minutes = ((written - written.floor()) * 100.0).round();
    (minutes < 60.0).then(|| format!("{}:{:02}", written.floor(), minutes))
}

/// A cell as text: trimmed, and nothing for an empty one.
fn text(cell: Option<&Value>) -> Option<String> {
    match cell? {
        Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// A cell as a number, whether the sheet held a number or text that reads as one.
fn number(cell: Option<&Value>, decimal_comma: bool) -> Result<Option<f64>, String> {
    match cell {
        Some(Value::Number(n)) => Ok(n.as_f64()),
        other => match text(other) {
            None => Ok(None),
            Some(s) => {
                // A lone comma is a decimal one even where the column does not use them
                // throughout: no coordinate or altitude is written with thousands parted.
                let lone_comma = s.matches(',').count() == 1 && !s.contains('.');
                let plain = if decimal_comma || lone_comma { s.replace(',', ".") } else { s.clone() };
                plain.replace(' ', "").parse::<f64>().ok().filter(|n| n.is_finite()).map(Some).ok_or(format!("not a number: {s}"))
            }
        },
    }
}

/// Whether a date is written with its year first: `1999-12-23`, `900-7-25`, `-500-3-15`.
fn year_first(date: &str) -> bool {
    let date = date.trim();
    date.starts_with('-') || date.chars().take_while(char::is_ascii_digit).count() >= 3
}

/// A time of day as written, in the form the date-time reader takes: `hh:mm` or `hh:mm:ss`.
/// Dots stand for colons where there are none (`11.47`), and a twelve-hour time (`3pm`,
/// `5:45 PM`, `12.30 a.m.`) is turned into the twenty-four-hour one.
fn clock_time(text: &str) -> Result<String, String> {
    let bad = || format!("not a time: {text}");
    let upper = text.trim().to_ascii_uppercase().replace("A.M.", "AM").replace("P.M.", "PM");
    let half = ["AM", "PM"].into_iter().find(|half| upper.ends_with(half));
    let digits = half.map_or(upper.as_str(), |_| upper[..upper.len() - 2].trim());
    // A colon-parted time may end in a fraction of a second, so its dots are left alone.
    let clock = if digits.contains(':') { digits.to_string() } else { digits.replace('.', ":") };
    if clock.is_empty() || !clock.chars().all(|c| c.is_ascii_digit() || c == ':' || c == '.') {
        return Err(bad());
    }
    let Some(half) = half else { return Ok(clock) };
    // chrono reads a twelve-hour clock once it is told the shape: the hour alone gets its minutes.
    let (clock, format) = match clock.matches(':').count() {
        0 => (format!("{clock}:00"), "%I:%M %p"),
        1 => (clock, "%I:%M %p"),
        _ => (clock, "%I:%M:%S%.f %p"),
    };
    NaiveTime::parse_from_str(&format!("{clock} {half}"), format).map(|time| time.format("%H:%M:%S%.f").to_string()).map_err(|_| bad())
}

/// The moment a date and a time of day make together, as they are written: no offset is
/// applied. A date that begins with the year is read so, even with its month or day missing
/// (`1999-12`); any other, such as `23/12/1999`, is read in the `order` given. The time may be
/// incomplete (`17` is 17:00); midnight without one.
fn written_moment(date: &str, time: Option<&str>, order: DateOrder) -> Result<NaiveDateTime, String> {
    let date = date.trim();
    let splitter = date.char_indices().find(|&(i, c)| i > 0 && matches!(c, '-' | '/' | '.')).map(|(_, c)| c);
    let options = DateOptions(if year_first(date) { DateOrder::YMD } else { order }, splitter);
    let joined = match time {
        Some(time) => format!("{date} {}", clock_time(time)?),
        None => date.to_string(),
    };
    fuzzy_to_datetime(&joined, Some(options), Some(':')).map_err(|_| match time {
        Some(time) => format!("not a date and time: {date} {time}"),
        None => format!("not a date: {date}"),
    })
}

/// The order of the dates in a column that do not begin with the year: the first of them
/// that can only be read one way decides, and the day comes first if none does.
fn detect_order<'a>(cells: impl Iterator<Item = &'a Value>) -> DateOrder {
    DateFormat::detect(cells).order
}

/// How the dates of a column are written, as far as the column shows.
#[derive(Debug, Clone, PartialEq)]
struct DateFormat {
    /// The order of the dates that do not begin with the year; day first unless they say otherwise.
    order: DateOrder,
    /// Whether one of those dates can only be read one way, so that the order is not a guess.
    settled: bool,
    /// Whether every date begins with the year, which leaves nothing to settle.
    year_first: bool,
    /// What parts a date: `/`, `.` or `-`.
    separator: Option<char>,
    /// The first date in the column, as written.
    example: Option<String>,
}

impl DateFormat {
    fn detect<'a>(cells: impl Iterator<Item = &'a Value>) -> Self {
        let dates: Vec<String> = cells.filter_map(|cell| text(Some(cell))).map(|written| split_date_time(&written).0.to_string()).collect();
        let others: Vec<&str> = dates.iter().map(String::as_str).filter(|date| !year_first(date)).collect();
        // The first date that can only be read one way decides; none may.
        let found = detect_date_format_from_list(&others).order();
        let example = others.first().map(|date| date.to_string()).or_else(|| dates.first().cloned());
        Self {
            order: if found == DateOrder::MDY { DateOrder::MDY } else { DateOrder::DMY },
            settled: found != DateOrder::YMD,
            year_first: others.is_empty() && !dates.is_empty(),
            separator: example.as_deref().and_then(|date| date.char_indices().find(|&(i, c)| i > 0 && matches!(c, '-' | '/' | '.')).map(|(_, c)| c)),
            example,
        }
    }

    fn order_key(&self) -> &'static str {
        match (self.year_first, self.order) {
            (true, _) => "ymd",
            (_, DateOrder::MDY) => "mdy",
            _ => "dmy",
        }
    }

    /// The shape of the dates: `d/m/Y`, `m/d/Y`, `Y-m-d`.
    fn pattern(&self) -> String {
        let parts = match self.order_key() {
            "ymd" => ["Y", "m", "d"],
            "mdy" => ["m", "d", "Y"],
            _ => ["d", "m", "Y"],
        };
        parts.join(&self.separator.map(String::from).unwrap_or_default())
    }

    fn json(&self, column: &str) -> Value {
        json!({ "column": column, "pattern": self.pattern(), "order": self.order_key(), "separator": self.separator.map(String::from), "settled": self.settled || self.year_first, "example": self.example })
    }
}

/// The shape of the times in a column, from the first of them: `H.M`, `H:M:S`, `h:M am/pm`.
fn time_format<'a>(mut cells: impl Iterator<Item = &'a Value>) -> Option<(String, String)> {
    let example = cells.find_map(|cell| text(Some(cell)))?;
    let (first, clock, _) = split_date_time(&example);
    let lower = clock.unwrap_or(first).to_ascii_lowercase();
    let half = lower.ends_with('m') && (lower.contains("am") || lower.contains("pm") || lower.contains("a.m") || lower.contains("p.m"));
    let digits = lower.trim_end_matches(|c: char| !c.is_ascii_digit());
    let separator = if digits.contains(':') { ":" } else if digits.contains('.') { "." } else { "" };
    let parts = if separator.is_empty() { 1 } else { digits.split(separator).count() };
    let pattern = [if half { "h" } else { "H" }, "M", "S"][..parts.min(3)].join(separator);
    Some((if half { format!("{pattern} am/pm") } else { pattern }, example))
}

/// Whether every time in a column is a bare number, such as 17.45: it may then be hours and
/// minutes parted by a dot, or hours as a decimal, and only the client can say which.
fn times_are_numbers<'a>(cells: impl Iterator<Item = &'a Value>) -> bool {
    let mut any = false;
    for written in cells.filter_map(|cell| text(Some(cell))) {
        if written.parse::<f64>().is_err() {
            return false;
        }
        any = true;
    }
    any
}


/// An offset from UTC in hours: `5.5`, `+05:30`, `-0300`, `Z`.
fn parse_offset(text: &str) -> Result<f64, String> {
    let bad = || format!("not an offset from UTC: {text}");
    let t = text.trim();
    if t.eq_ignore_ascii_case("z") || t.eq_ignore_ascii_case("utc") {
        return Ok(0.0);
    }
    let (sign, digits) = match t.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, t.strip_prefix('+').unwrap_or(t)),
    };
    let hours = if let Some((h, m)) = digits.split_once(':') {
        h.parse::<f64>().map_err(|_| bad())? + m.parse::<f64>().map_err(|_| bad())? / 60.0
    } else if digits.len() == 4 && digits.chars().all(|c| c.is_ascii_digit()) {
        digits[..2].parse::<f64>().map_err(|_| bad())? + digits[2..].parse::<f64>().map_err(|_| bad())? / 60.0
    } else {
        digits.parse::<f64>().map_err(|_| bad())?
    };
    if hours.abs() > 16.0 { Err(bad()) } else { Ok(sign * hours) }
}

/// A date-time cell apart: the date, the time if there is one, and an offset written after it.
fn split_date_time(text: &str) -> (&str, Option<&str>, Option<&str>) {
    let t = text.trim();
    let Some(at) = t.char_indices().find(|&(i, c)| i >= 6 && (c == 'T' || c == 't' || c.is_whitespace())).map(|(i, _)| i) else {
        return (t, None, None);
    };
    let (date, rest) = (t[..at].trim(), t[at + 1..].trim());
    if let Some(clock) = rest.strip_suffix(['Z', 'z']) {
        return (date, Some(clock.trim()), Some("Z"));
    }
    match rest.rfind(['+', '-']).filter(|&i| i > 0) {
        Some(i) => (date, Some(rest[..i].trim()), Some(&rest[i..])),
        None => (date, Some(rest).filter(|r| !r.is_empty()), None),
    }
}

/// How cells are read, from the mapping.
#[derive(Debug, Clone, Copy)]
struct Reading {
    /// The order of a date that does not begin with the year.
    order: DateOrder,
    decimal_comma: bool,
    /// Whether a time held as a number is hours as a decimal, not hours and minutes.
    decimal_hours: bool,
    /// The offset from UTC, in seconds, of a time with none of its own.
    default_offset: Option<f64>,
}

impl FieldMap {
    /// Whether the row has nothing in the columns that make a record: such rows are passed over.
    fn is_blank(&self, row: &Map<String, Value>) -> bool {
        let empty = |column: &Option<String>| column.as_ref().is_none_or(|c| text(row.get(c)).is_none());
        [&self.dt, &self.date, &self.time, &self.jd, &self.lat, &self.lng, &self.latlng].into_iter().all(empty)
    }

    /// The moment of a row as a Julian Day (UT), with the offset from UTC it was written in,
    /// in seconds, if it had one.
    fn moment(&self, row: &Map<String, Value>, how: Reading) -> Result<(f64, Option<i64>), String> {
        let cell = |column: &Option<String>| column.as_ref().and_then(|c| row.get(c));
        // A Julian Day is UT as it stands: no offset applies to it.
        if let Some(jd) = number(cell(&self.jd), how.decimal_comma)? {
            return Ok((jd, None));
        }
        let (mut date, mut time, mut offset) = (None, None, None);
        if let Some(written) = text(cell(&self.dt)) {
            let (d, t, o) = split_date_time(&written);
            (date, time) = (Some(d.to_string()), t.map(str::to_string));
            // Hours, as written after the time; kept in seconds.
            offset = o.map(parse_offset).transpose()?.map(|hours| hours * 3600.0);
        }
        if date.is_none()
            && let Some(written) = text(cell(&self.date))
        {
            // A date cell of a spreadsheet arrives with a midnight time after it.
            date = Some(split_date_time(&written).0.to_string());
        }
        match cell(&self.time) {
            // A time written with a dot is read by a spreadsheet, and from a CSV file, as a
            // number, which drops a final zero: 11.3 is 11.30, half past eleven.
            Some(Value::Number(n)) => {
                time = Some(n.as_f64().and_then(|written| number_time(written, how.decimal_hours)).ok_or(format!("not a time: {n}"))?);
            }
            other => {
                if let Some(written) = text(other) {
                    if let Some(clock) = written.parse::<f64>().ok().filter(|_| how.decimal_hours).and_then(|hours| number_time(hours, true)) {
                        time = Some(clock);
                    } else {
                        // A time cell of a spreadsheet may arrive with a date before it.
                        let (first, clock, _) = split_date_time(&written);
                        time = Some(clock.unwrap_or(first).to_string());
                    }
                }
            }
        }
        // An offset written with the time comes first; then a column of hours, of minutes, of seconds.
        if offset.is_none() {
            offset = match cell(&self.offset) {
                Some(Value::Number(n)) => n.as_f64(),
                other => text(other).map(|o| parse_offset(&o)).transpose()?,
            }
            .map(|hours| hours * 3600.0);
        }
        if offset.is_none() {
            offset = number(cell(&self.offset_min), how.decimal_comma)?.map(|minutes| minutes * 60.0);
        }
        if offset.is_none() {
            offset = number(cell(&self.tzo), how.decimal_comma)?;
        }
        // The sheet's own offset stands in where the row has none.
        if offset.is_none() {
            offset = how.default_offset;
        }
        if offset.is_some_and(|seconds| seconds.abs() > 86_400.0) {
            return Err("the offset from UTC is more than a day".into());
        }
        let written = written_moment(&date.ok_or("no date")?, time.as_deref(), how.order)?;
        let seconds_east = offset.map(|seconds| seconds.round() as i64);
        // The offset that was applied goes back with the record, in seconds.
        Ok(((written - chrono::Duration::seconds(seconds_east.unwrap_or(0))).to_jd(), seconds_east))
    }

    /// The place of a row: latitude and longitude.
    fn place(&self, row: &Map<String, Value>, how: Reading) -> Result<(f64, f64), String> {
        let cell = |column: &Option<String>| column.as_ref().and_then(|c| row.get(c));
        if let (Some(lat), Some(lng)) = (number(cell(&self.lat), how.decimal_comma)?, number(cell(&self.lng), how.decimal_comma)?) {
            return Ok((lat, lng));
        }
        let Some(both) = text(cell(&self.latlng)) else { return Err("no place".into()) };
        // What parts the two numbers is worked out from the cell: a semicolon, bar or slash
        // if it has one, and then any comma is a decimal one; else a comma or a space.
        let strong = |c: char| c == ';' || c == '|' || c == '/';
        let decimal_comma = how.decimal_comma || (both.contains(strong) && both.contains(','));
        let parts: Vec<&str> = both.split(|c: char| strong(c) || c.is_whitespace() || (c == ',' && !decimal_comma)).map(str::trim).filter(|p| !p.is_empty()).collect();
        let [lat, lng] = parts[..] else { return Err(format!("not a latitude and a longitude: {both}")) };
        let n = |part: &str| number(Some(&Value::String(part.to_string())), decimal_comma).map(|n| n.unwrap_or(f64::NAN));
        Ok((n(lat)?, n(lng)?))
    }

    /// The record of a row, in the form the JSON endpoints take; nothing for a blank row.
    fn record(&self, row: &Map<String, Value>, row_number: usize, how: Reading) -> Result<Option<Value>, String> {
        if self.is_blank(row) {
            return Ok(None);
        }
        let reference = self.reference.as_ref().and_then(|c| text(row.get(c))).unwrap_or_else(|| format!("row-{row_number}"));
        let named = |problem: String| format!("{reference}: {problem}");
        let (jd, tzo) = self.moment(row, how).map_err(named)?;
        let (lat, lng) = self.place(row, how).map_err(named)?;
        let mut record = json!({ "ref": reference, "lat": lat, "lng": lng, "jd": jd });
        if let Some(tzo) = tzo {
            record["tzo"] = json!(tzo);
        }
        if let Some(alt) = number(self.alt.as_ref().and_then(|c| row.get(c)), how.decimal_comma).map_err(named)? {
            record["alt"] = json!(alt);
        }
        let tags: Map<String, Value> = self
            .tags
            .iter()
            .filter_map(|(tag, source)| {
                let (column, split) = tag_source(source)?;
                let cell = row.get(column).filter(|v| text(Some(v)).is_some())?;
                let value = match (split, text(Some(cell))) {
                    // Several values in the cell: the tag is the list of them.
                    (Some(separator), Some(written)) => written.split(separator).map(str::trim).filter(|v| !v.is_empty()).map(Value::from).collect(),
                    _ => cell.clone(),
                };
                Some((tag.clone(), value))
            })
            .collect();
        if !tags.is_empty() {
            record["tags"] = Value::Object(tags);
        }
        Ok(Some(record))
    }
}

/// The rows of a sheet as the items of a bulk request.
#[derive(Debug, Default)]
pub struct Items {
    /// One item per usable row, each with its sheet row: a record, or `{ "a": …, "b": … }`.
    pub items: Vec<(usize, Value)>,
    /// Rows that could not be read, each with its `row` and what was wrong.
    pub errors: Vec<Value>,
    /// Rows with nothing in the mapped columns.
    pub blank: usize,
}

impl Items {
    /// Reads `rows` (all of them, or the first few for a preview) by the mapping.
    fn read(table: &Table, rows: usize, mapping: &Mapping, target: Target) -> Result<Self, ApiError> {
        for role in target.roles() {
            mapping.date_order(role)?;
            mapping.decimal_hours(role)?;
        }
        if mapping.tzo.is_some_and(|tzo| tzo.abs() > 86_400) {
            return Err(ApiError::bad("tzo is in seconds, within a day"));
        }
        // Each record's date column has its own order, worked out from the whole column.
        let how = |role: &str| {
            let column = mapping.role(role).and_then(|fields| fields.dt.as_ref().or(fields.date.as_ref()));
            let order = mapping.date_order(role).ok().flatten().unwrap_or_else(|| column.map_or(DateOrder::DMY, |c| detect_order(table.rows.iter().filter_map(|row| row.get(c)))));
            // Numbers written as text say for themselves whether they use a decimal comma.
            let numbers: Vec<String> = mapping
                .role(role)
                .map(|fields| [&fields.lat, &fields.lng, &fields.alt].into_iter().flatten().collect::<Vec<_>>())
                .unwrap_or_default()
                .into_iter()
                .flat_map(|c| table.rows.iter().filter_map(move |row| row.get(c)))
                .filter_map(|cell| cell.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
                .collect();
            let written: Vec<&str> = numbers.iter().map(String::as_str).collect();
            let decimal_comma = mapping.decimal_comma || detect_column_format(&written, PREVIEW_SCAN) == DecimalSeparator::Comma;
            Reading { order, decimal_comma, decimal_hours: mapping.decimal_hours(role).unwrap_or(false), default_offset: mapping.tzo.map(|tzo| tzo as f64) }
        };
        let readings: Vec<(&str, Reading)> = target.roles().iter().map(|role| (*role, how(role))).collect();
        let mut out = Self::default();
        for (index, row) in table.rows.iter().take(rows).enumerate() {
            let row_number = table.row_number(index);
            let read = |role: &str| {
                let how = readings.iter().find(|(r, _)| *r == role).map_or(readings[0].1, |(_, how)| *how);
                mapping.role(role).map_or(Ok(None), |fields| fields.record(row, row_number, how))
            };
            let item = match target {
                Target::Pairs => match (read("a"), read("b")) {
                    (Ok(None), Ok(None)) => Ok(None),
                    (Ok(Some(a)), Ok(Some(b))) => Ok(Some(json!({ "a": a, "b": b }))),
                    (Ok(None), Ok(Some(_))) => Err("a: the row has no first record".to_string()),
                    (Ok(Some(_)), Ok(None)) => Err("b: the row has no second record".to_string()),
                    (Err(e), _) => Err(format!("a: {e}")),
                    (_, Err(e)) => Err(format!("b: {e}")),
                },
                _ => read("record"),
            };
            match item {
                Ok(Some(item)) => out.items.push((row_number, item)),
                Ok(None) => out.blank += 1,
                Err(error) => out.errors.push(json!({ "row": row_number, "error": error })),
            }
        }
        Ok(out)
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
pub fn suggest(target: Target, keys: &[String]) -> Mapping {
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

/// What a mapping may name for each record, for a client building a form.
fn fields_json() -> Value {
    json!([
        { "name": "ref", "label": "Reference", "note": "The record's name or id, echoed back. Rows are named after their row number without one." },
        { "name": "dt", "label": "Date and time", "group": "moment", "note": "One column holding both, e.g. 1999-12-23 17:45. UTC unless it ends in an offset or an offset column is mapped." },
        { "name": "date", "label": "Date", "group": "moment", "note": "A date alone, with the time in its own column." },
        { "name": "time", "label": "Time", "group": "moment", "note": "The time of day that goes with the date column. Midnight without one." },
        { "name": "jd", "label": "Julian Day", "group": "moment", "note": "A Julian Day (UT), in place of a date." },
        { "name": "offset", "label": "UTC offset", "note": "Hours the written time is ahead of UTC: 5.5 or +05:30." },
        { "name": "offset_min", "label": "UTC offset (minutes)", "note": "The same in minutes: 330 for +05:30." },
        { "name": "tzo", "label": "UTC offset (seconds)", "note": "The same in seconds: 19800 for +05:30. Any value within a day, so local solar time can be given." },
        { "name": "lat", "label": "Latitude", "group": "place", "note": "Degrees, north positive." },
        { "name": "lng", "label": "Longitude", "group": "place", "note": "Degrees, east positive." },
        { "name": "latlng", "label": "Latitude and longitude", "group": "place", "note": "One column holding both, e.g. 49.38, 12.45." },
        { "name": "alt", "label": "Altitude", "note": "Metres above sea level." },
        { "name": "tags", "label": "Tags", "note": "Any other columns to carry with the record, as tag name to column." },
    ])
}

/// Reads the upload into a table off the async threads, with at most `max` rows.
async fn table(upload: &Upload, mapping: Mapping, max: usize) -> Result<Table, ApiError> {
    let file = TempFile::write(&upload.bytes, &upload.extension)?;
    let extension = upload.extension.clone();
    // The file is removed when the read is over, whichever way it ends.
    bulk::blocking(move || Table::read(file.path(), &extension, &mapping, max)).await?
}

/// `POST /bulk/sheet/preview`: reads an uploaded spreadsheet and answers with its columns,
/// its first rows and a mapping for `target` (`charts`, `pairs`, `one-to-many` or
/// `many-to-many`): the one sent in the form's `mapping` part, or one guessed from the
/// column names. The first rows are also shown as the records the mapping makes of them.
pub async fn preview(State(app): App, Q(q): Q, form: Multipart) -> Reply {
    let target_key = q.target.as_deref().unwrap_or("charts");
    let target = Target::from_key(target_key).ok_or_else(|| ApiError::bad(format!("unknown target: {target_key} (charts, pairs, one-to-many or many-to-many)")))?;
    let upload = upload(form, app.max_spreadsheet_bytes).await?;
    let given = upload.mapping.clone();
    // More rows are read than are shown, so that the formats are judged on a fair sample.
    let mut table = table(&upload, given.clone().unwrap_or_default(), PREVIEW_SCAN).await?;
    // The sheet and header row stay as the client chose them; only the fields are guessed.
    let mapping = match &given {
        Some(m) if target.roles().iter().any(|role| m.role(role).is_some()) => m.clone(),
        other => {
            let base = other.clone().unwrap_or_default();
            let guessed = suggest(target, &table.keys);
            Mapping { record: guessed.record, a: guessed.a, b: guessed.b, ..base }
        }
    };
    let suggested = given.as_ref() != Some(&mapping);
    let problems = mapping.problems(target, &table.keys);
    // The formats are read off the cells as they were written, before times are tidied.
    let formats = table.formats(&mapping, target);
    table.time_strings(&mapping, target);
    let read = Items::read(&table, PREVIEW_ROWS, &mapping, target)?;
    // The mapping seen from the sheet's side: the field each column feeds, if any.
    let targets = mapping.column_targets(target);
    let columns: Vec<Value> = table
        .keys
        .iter()
        .map(|key| {
            let sample: Vec<&Value> = table.rows.iter().filter_map(|row| row.get(key).filter(|v| text(Some(v)).is_some())).take(3).collect();
            json!({ "key": key, "sample": sample, "target": targets.get(key) })
        })
        .collect();
    let rows: Vec<Value> = table.rows.iter().take(PREVIEW_ROWS).enumerate().map(|(i, row)| json!({ "row": table.row_number(i), "values": row })).collect();
    Ok(Json(json!({
        "file": { "name": upload.name, "extension": upload.extension, "bytes": upload.bytes.len() },
        "sheets": table.sheets, "header_row": table.header_row, "first_row": table.first_row,
        "columns": columns, "rows": rows,
        "target": { "key": target.key(), "endpoint": target.endpoint(), "roles": target.roles(), "fields": fields_json() },
        "mapping": mapping, "suggested": suggested, "problems": problems, "formats": formats,
        "items": read.items.iter().map(|(row, item)| json!({ "row": row, "item": item })).collect::<Vec<_>>(),
        "errors": read.errors, "blank": read.blank,
    })))
}

/// The upload as the items of a bulk request, with what describes the sheet for the reply.
/// Fails unless the mapping fits the sheet: every problem is listed at once.
async fn items(upload: &Upload, target: Target, max: usize) -> Result<(Items, Table, Value), ApiError> {
    let given = upload.mapping.clone().unwrap_or_default();
    // One row more than may be used shows a sheet that is too long without reading it all.
    let mut table = table(upload, given.clone(), max + 1).await?;
    bulk::check_size(table.rows.len(), max)?;
    let mapping = if target.roles().iter().any(|role| given.role(role).is_some()) {
        given
    } else {
        let guessed = suggest(target, &table.keys);
        Mapping { record: guessed.record, a: guessed.a, b: guessed.b, ..given }
    };
    let problems = mapping.problems(target, &table.keys);
    if !problems.is_empty() {
        return Err(unprocessable(format!("the mapping does not fit the sheet: {}", problems.join("; "))));
    }
    table.time_strings(&mapping, target);
    let read = Items::read(&table, table.rows.len(), &mapping, target)?;
    let about = json!({
        "file": upload.name, "rows": table.rows.len(), "used": read.items.len(), "blank": read.blank,
        "header_row": table.header_row, "first_row": table.first_row, "mapping": mapping,
    });
    Ok((read, table, about))
}

/// Adds what describes the sheet to a finished reply.
fn with_sheet(reply: Reply, about: Value) -> Reply {
    reply.map(|Json(mut v)| {
        v["sheet"] = about;
        Json(v)
    })
}

fn values(items: Vec<(usize, Value)>) -> Vec<Value> {
    items.into_iter().map(|(_, item)| item).collect()
}

/// `POST /bulk/charts/sheet`: `/bulk/charts` for the rows of a spreadsheet.
pub async fn charts(State(app): App, Q(q): Q, form: Multipart) -> Reply {
    let upload = upload(form, app.max_spreadsheet_bytes).await?;
    let (read, _, about) = items(&upload, Target::Charts, MAX_RECORDS).await?;
    with_sheet(bulk::charts_of(app, q, values(read.items), read.errors).await, about)
}

/// `POST /bulk/aspects/pairs/sheet`: `/bulk/aspects/pairs` where each row holds a pair.
pub async fn aspects_pairs(State(app): App, Q(q): Q, form: Multipart) -> Reply {
    let upload = upload(form, app.max_spreadsheet_bytes).await?;
    let (read, _, about) = items(&upload, Target::Pairs, MAX_RECORDS / 2).await?;
    with_sheet(bulk::pairs_of(app, q, values(read.items), read.errors).await, about)
}

/// `POST /bulk/aspects/one-to-many/sheet`: `/bulk/aspects/one-to-many` with the targets
/// from a spreadsheet. The source is the form's `source` part, a record as JSON; without
/// one it is a row of the sheet, the mapping's `source_row` or else the first with a record.
pub async fn aspects_one_to_many(State(app): App, Q(q): Q, form: Multipart) -> Reply {
    let upload = upload(form, app.max_spreadsheet_bytes).await?;
    let (mut read, _, mut about) = items(&upload, Target::OneToMany, MAX_RECORDS).await?;
    let source_row = upload.mapping.as_ref().and_then(|m| m.source_row);
    let source = match upload.source.clone() {
        Some(source) => source,
        None => {
            let at = match source_row {
                Some(row) => read.items.iter().position(|(r, _)| *r == row).ok_or_else(|| unprocessable(format!("source_row {row} has no usable record")))?,
                None if read.items.is_empty() => return Err(unprocessable("the sheet has no usable record for the source")),
                None => 0,
            };
            let (row, source) = read.items.remove(at);
            about["source_row"] = json!(row);
            source
        }
    };
    let source: Record = serde_json::from_value(source).map_err(|e| ApiError::bad(format!("invalid source: {e}")))?;
    with_sheet(bulk::one_to_many_of(app, q, source, values(read.items), read.errors).await, about)
}

/// `POST /bulk/aspects/many-to-many/sheet`: `/bulk/aspects/many-to-many` for the rows of a
/// spreadsheet.
pub async fn aspects_many_to_many(State(app): App, Q(q): Q, form: Multipart) -> Reply {
    let upload = upload(form, app.max_spreadsheet_bytes).await?;
    let (read, _, about) = items(&upload, Target::ManyToMany, MAX_RECORDS).await?;
    with_sheet(bulk::many_to_many_of(app, q, values(read.items), read.errors).await, about)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table_of(csv: &str) -> Table {
        let file = TempFile::write(csv.as_bytes(), "csv").unwrap();
        Table::read(file.path(), "csv", &Mapping::default(), 1000).unwrap()
    }

    const HOW: Reading = Reading { order: DateOrder::DMY, decimal_comma: false, decimal_hours: false, default_offset: None };

    #[test]
    fn dates_times_and_offsets() {
        // What is written, as text again, for comparing.
        let at = |date: &str, time: Option<&str>, order| written_moment(date, time, order).map(|m| m.format("%Y-%m-%d %H:%M:%S").to_string());
        let d = |date: &str| at(date, None, DateOrder::DMY);
        assert_eq!(d("1999-12-23").as_deref(), Ok("1999-12-23 00:00:00"));
        assert_eq!(d("23/12/1999").as_deref(), Ok("1999-12-23 00:00:00"));
        assert_eq!(d("3.4.1999").as_deref(), Ok("1999-04-03 00:00:00"));
        assert_eq!(at("3/4/1999", None, DateOrder::MDY).as_deref(), Ok("1999-03-04 00:00:00"));
        // Incomplete and early dates are filled out; a year first is read so in any order.
        assert_eq!((d("1876-9-5").as_deref(), d("1999-12").as_deref(), d("900-7-25").as_deref()), (Ok("1876-09-05 00:00:00"), Ok("1999-12-01 00:00:00"), Ok("0900-07-25 00:00:00")));
        assert_eq!(at("1999/12/23", None, DateOrder::MDY).as_deref(), Ok("1999-12-23 00:00:00"));
        assert!(d("1999-13-01").is_err() && d("yesterday").is_err() && d("").is_err());
        // A date and a time from two cells, in local forms, make one moment.
        assert_eq!(at("25.6.1954", Some("11.47"), DateOrder::DMY).as_deref(), Ok("1954-06-25 11:47:00"));
        assert_eq!(at("12/25/2021", Some("3pm"), DateOrder::MDY).as_deref(), Ok("2021-12-25 15:00:00"));
        assert_eq!(at("1999-12-23", Some("17"), DateOrder::DMY).as_deref(), Ok("1999-12-23 17:00:00"));
        assert!(at("1999-12-23", Some("25:00"), DateOrder::DMY).is_err() && at("1999-12-23", Some("noon"), DateOrder::DMY).is_err());
        // The column's own dates settle the order; the day comes first when none does.
        let order = |dates: &[&str]| detect_order(dates.iter().map(|d| json!(d)).collect::<Vec<_>>().iter());
        assert_eq!((order(&["03/04/1999", "12/25/2021 10:00"]), order(&["03/04/1999", "25/12/2021"]), order(&["03/04/1999", "2021-12-25"])), (DateOrder::MDY, DateOrder::DMY, DateOrder::DMY));
        let t = |time: &str| clock_time(time);
        assert_eq!((t("17:45").as_deref(), t("11.47").as_deref(), t("11.47.30").as_deref(), t("17:45:30.5").as_deref()), (Ok("17:45"), Ok("11:47"), Ok("11:47:30"), Ok("17:45:30.5")));
        assert_eq!((t("2am").as_deref(), t("3pm").as_deref(), t("5:45 PM").as_deref(), t("12:00am").as_deref()), (Ok("02:00:00"), Ok("15:00:00"), Ok("17:45:00"), Ok("00:00:00")));
        assert_eq!((t("12.30 p.m.").as_deref(), t("11:23:19 pm").as_deref()), (Ok("12:30:00"), Ok("23:23:19")));
        // A twelve-hour time in any of its usual spellings.
        for written in ["5:45 pm", "5:45pm", "5:45 PM", "5:45 pM", "5:45PM", "5.45 pm", "5.45pm", "5.45 P.M.", "05:45 Pm", " 5:45  pm ", "5:45:00 pm"] {
            assert_eq!(t(written).as_deref(), Ok("17:45:00"), "{written}");
        }
        for written in ["5:45 am", "5:45am", "5:45 AM", "5.45 a.m.", "05:45Am"] {
            assert_eq!(t(written).as_deref(), Ok("05:45:00"), "{written}");
        }
        assert!(t("13pm").is_err() && t("noon").is_err() && t("").is_err());
        assert_eq!((parse_offset("+05:30"), parse_offset("-0300"), parse_offset("2"), parse_offset("Z")), (Ok(5.5), Ok(-3.0), Ok(2.0), Ok(0.0)));
        assert_eq!(split_date_time("1973-04-17T11:23:19Z"), ("1973-04-17", Some("11:23:19"), Some("Z")));
        assert_eq!(split_date_time("1973-04-17 11:23+02:00"), ("1973-04-17", Some("11:23"), Some("+02:00")));
        assert_eq!(split_date_time("17/04/1973 5:45 pm"), ("17/04/1973", Some("5:45 pm"), None));
        assert_eq!(split_date_time("1973-04-17"), ("1973-04-17", None, None));
        // J2000: 2000-01-01 12:00 UT is JD 2451545.0.
        assert_eq!(written_moment("2000-01-01", Some("12:00"), DateOrder::DMY).map(|m| m.to_jd()), Ok(2_451_545.0));
    }

    #[test]
    fn rows_become_records() {
        let t = table_of(
            "Name,Birth Date,Birth Time,TZ,Lat,Lng,Gender\n\
             Ann,2000-01-01,13:00,+01:00,49.3838,12.447,f\n\
             Bob,01/01/2000,12:00,,-33.9,151.2,m\n\
             ,,,,,,\n\
             Cy,2000-01-01,12:00,,north,3,\n",
        );
        assert_eq!(t.keys, ["name", "birth_date", "birth_time", "tz", "lat", "lng", "gender"]);
        assert_eq!((t.header_row, t.first_row), (1, 2));
        // The names are found without a mapping; gender is a tag only when asked for.
        let mut mapping = suggest(Target::Charts, &t.keys);
        let fields = mapping.record.clone().unwrap();
        assert_eq!((fields.reference.as_deref(), fields.dt.as_deref(), fields.date.as_deref(), fields.time.as_deref()), (Some("name"), None, Some("birth_date"), Some("birth_time")));
        assert_eq!((fields.offset.as_deref(), fields.lat.as_deref(), fields.lng.as_deref(), fields.latlng.as_deref()), (Some("tz"), Some("lat"), Some("lng"), None));
        assert!(mapping.problems(Target::Charts, &t.keys).is_empty());
        mapping.record.as_mut().unwrap().tags.insert("sex".into(), json!("gender"));
        mapping.record.as_mut().unwrap().tags.insert("letters".into(), json!({ "column": "name", "split": "n" }));
        let read = Items::read(&t, t.rows.len(), &mapping, Target::Charts).unwrap();
        assert_eq!((read.items.len(), read.blank, read.errors.len()), (2, 1, 1));
        let (row, ann) = &read.items[0];
        assert_eq!((*row, ann["ref"].as_str(), ann["jd"].as_f64(), ann["lat"].as_f64(), ann["tags"]["sex"].as_str()), (2, Some("Ann"), Some(2_451_545.0), Some(49.3838), Some("f")));
        assert_eq!((read.items[1].0, read.items[1].1["jd"].as_f64()), (3, Some(2_451_545.0)));
        // A cell parted into a list: "Ann" on "n".
        assert_eq!(ann["tags"]["letters"], json!(["A"]));
        assert!(mapping.problems(Target::Charts, &t.keys).is_empty());
        assert_eq!((read.errors[0]["row"].as_u64(), read.errors[0]["error"].as_str()), (Some(5), Some("Cy: not a number: north")));
    }

    #[test]
    fn combined_columns_and_pairs() {
        let t = table_of(
            "person_a_name,person_a_dob,person_a_pob,person_b_name,person_b_dob,person_b_pob\n\
             Ann,2000-01-01 12:00,\"49.38, 12.45\",Bob,2000-01-01T11:00:00Z,-33.9;151.2\n\
             Cy,2000-01-01,\"1, 2\",,,\n",
        );
        let mapping = suggest(Target::Pairs, &t.keys);
        let (a, b) = (mapping.a.clone().unwrap(), mapping.b.clone().unwrap());
        assert_eq!((a.reference.as_deref(), a.dt.as_deref(), a.latlng.as_deref()), (Some("person_a_name"), Some("person_a_dob"), Some("person_a_pob")));
        assert_eq!((b.reference.as_deref(), b.dt.as_deref(), b.latlng.as_deref()), (Some("person_b_name"), Some("person_b_dob"), Some("person_b_pob")));
        let read = Items::read(&t, t.rows.len(), &mapping, Target::Pairs).unwrap();
        assert_eq!((read.items.len(), read.errors.len()), (1, 1));
        let pair = &read.items[0].1;
        assert_eq!((pair["a"]["lat"].as_f64(), pair["a"]["lng"].as_f64(), pair["b"]["lat"].as_f64(), pair["b"]["lng"].as_f64()), (Some(49.38), Some(12.45), Some(-33.9), Some(151.2)));
        assert!((pair["b"]["jd"].as_f64().unwrap() - (2_451_545.0 - 1.0 / 24.0)).abs() < 1e-9);
        assert_eq!(read.errors[0]["error"].as_str(), Some("b: the row has no second record"));

        // A decimal comma, with the two numbers parted by a semicolon.
        let fields = FieldMap { latlng: Some("pob".into()), ..FieldMap::default() };
        let row: Map<String, Value> = [("pob".to_string(), json!("49,38; 12,45"))].into_iter().collect();
        assert_eq!(fields.place(&row, Reading { decimal_comma: true, ..HOW }), Ok((49.38, 12.45)));
        // The semicolon shows that the commas are decimal ones, without being told.
        assert_eq!(fields.place(&row, HOW), Ok((49.38, 12.45)));
    }

    #[test]
    fn mappings_that_do_not_fit() {
        let keys: Vec<String> = ["name", "when", "lat", "lng"].map(String::from).to_vec();
        // Nothing looks like a date: the guess leaves the moment for the client to map.
        let guessed = suggest(Target::Charts, &keys);
        assert_eq!(guessed.problems(Target::Charts, &keys), ["record: no column gives the moment: map dt, or date (with time), or jd"]);
        let typed: Mapping = serde_json::from_value(json!({ "record": { "ref": "Name", "dt": "When", "lat": "lat", "lng": "longitude" } })).unwrap();
        assert_eq!(typed.resolved().unwrap().problems(Target::Charts, &keys), ["record.lng: the sheet has no column \"longitude\""]);
        assert!(serde_json::from_value::<Mapping>(json!({ "record": { "birthday": "when" } })).is_err());
        assert_eq!(Mapping::default().problems(Target::Pairs, &keys), ["the mapping has no \"a\"", "the mapping has no \"b\""]);
    }

    #[test]
    fn mapping_given_column_to_field() {
        let given: Mapping = serde_json::from_value(json!({ "columns": {
            "Partner A Name": "a.name", "partner_a_dob": "a.dt", "partner_a_pob": "a.latlng", "partner_a_gender": "a.tags.gender",
            "partner_b_name": "b.ref", "partner_b_dob": "b.dt", "partner_b_pob": "b.latlng", "partner_b_likes": "b.tags.likes[]",
            "notes": "",
        } }))
        .unwrap();
        let mapping = given.resolved().unwrap();
        let (a, b) = (mapping.a.clone().unwrap(), mapping.b.clone().unwrap());
        assert_eq!((a.reference.as_deref(), a.dt.as_deref(), a.latlng.as_deref(), &a.tags["gender"]), (Some("partner_a_name"), Some("partner_a_dob"), Some("partner_a_pob"), &json!("partner_a_gender")));
        assert_eq!((b.reference.as_deref(), &b.tags["likes"]), (Some("partner_b_name"), &json!({ "column": "partner_b_likes", "split": "," })));
        assert!(mapping.record.is_none() && mapping.columns.is_none());
        // And back again, as a preview shows it.
        let targets = mapping.column_targets(Target::Pairs);
        assert_eq!((targets["partner_a_name"].as_str(), targets["partner_a_gender"].as_str(), targets["partner_b_likes"].as_str()), (Some("a.ref"), Some("a.tags.gender"), Some("b.tags.likes[]")));
        // Without a record named, the fields are the one record's.
        let plain: Mapping = serde_json::from_value(json!({ "columns": { "name": "ref", "born": "dt", "lat": "lat", "lng": "lng", "sex": "tags.sex" } })).unwrap();
        let plain = plain.resolved().unwrap();
        assert_eq!(plain.column_targets(Target::Charts)["sex"].as_str(), Some("tags.sex"));
        assert!(plain.problems(Target::Charts, &["name", "born", "lat", "lng", "sex"].map(String::from)).is_empty());
        let wrong = |columns: Value| serde_json::from_value::<Mapping>(json!({ "columns": columns })).unwrap().resolved().is_err();
        assert!(wrong(json!({ "x": "a.birthday" })) && wrong(json!({ "x": "dt", "y": "dt" })) && wrong(json!({ "x": "tags." })) && wrong(json!({ "x": 3 })));
    }

    #[test]
    fn date_time_and_offset_in_three_columns() {
        // Local forms, none of them ISO: the three columns together make the moment.
        let t = table_of(
            "name,date,time,offset_hrs,lat,lng\n\
             Ann,25.6.1954,11.47,1,52.5,13.4\n\
             Bob,3.4.1999,11.30,-5.5,40.7,-74.0\n\
             Cy,31.12.2000,23.59.30,0,0,0\n",
        );
        let mapping: Mapping = serde_json::from_value(json!({ "columns": { "name": "ref", "date": "date", "time": "time", "offset_hrs": "offset", "lat": "lat", "lng": "lng" } })).unwrap();
        let read = Items::read(&t, t.rows.len(), &mapping.resolved().unwrap(), Target::Charts).unwrap();
        assert_eq!((read.items.len(), read.errors.len()), (3, 0), "{:?}", read.errors);
        let jd = |i: usize| read.items[i].1["jd"].as_f64().unwrap();
        let at = |iso: &str| written_moment(&iso[..10], Some(&iso[11..]), DateOrder::DMY).unwrap().to_jd();
        // 11:47 at +1 is 10:47 UT; 11.30 is half past eleven, at -5.5 that is 17:00 UT.
        assert_eq!((jd(0), jd(1), jd(2)), (at("1954-06-25 10:47:00"), at("1999-04-03 17:00:00"), at("2000-12-31 23:59:30")));
        assert_eq!((read.items[0].1["tzo"].as_i64(), read.items[1].1["tzo"].as_i64()), (Some(3600), Some(-19800)));

        // The offset in minutes, or in seconds, comes to the same.
        let t = table_of("name,dob,mins,secs,lat,lng\nAnn,2000-01-01 5:30 pm,330,,19,72.8\nBob,2000-01-01 17.30,,19800,19,72.8\n");
        assert_eq!(suggest(Target::Charts, &["offset_minutes".to_string()]).record.unwrap().offset_min.as_deref(), Some("offset_minutes"));
        let mapping: Mapping = serde_json::from_value(json!({ "columns": { "name": "ref", "dob": "dt", "mins": "offset_min", "secs": "tzo", "lat": "lat", "lng": "lng" } })).unwrap();
        let read = Items::read(&t, t.rows.len(), &mapping.resolved().unwrap(), Target::Charts).unwrap();
        assert_eq!(read.errors.len(), 0, "{:?}", read.errors);
        for (_, record) in &read.items {
            assert_eq!((record["jd"].as_f64(), record["tzo"].as_i64()), (Some(2_451_545.0), Some(19800)));
        }
    }

    #[test]
    fn dotted_times_and_detected_formats() {
        // A time written with a dot is read as a decimal on the way in, and loses a final zero.
        let mut t = table_of("name,lat,lng,date,time\nAnn,49.4,12.4,6/11/1974,17.45\nBob,51.5,-0.1,25/3/1980,9.30\nCy,1,2,1/2/1990,0.05\n");
        assert_eq!((&t.rows[0]["time"], &t.rows[1]["time"]), (&json!(17.45), &json!(9.3)));
        let mapping = suggest(Target::Charts, &t.keys);
        // Day first is settled by 25/3/1980; the separators are found, not asked for.
        let formats = t.formats(&mapping, Target::Charts);
        assert_eq!(formats["record"]["date"], json!({ "column": "date", "pattern": "d/m/Y", "order": "dmy", "separator": "/", "settled": true, "example": "6/11/1974" }));
        assert_eq!((formats["record"]["time"]["pattern"].as_str(), formats["record"]["time"]["example"].as_str()), (Some("H.M"), Some("17.45")));
        t.time_strings(&mapping, Target::Charts);
        assert_eq!((&t.rows[0]["time"], &t.rows[1]["time"], &t.rows[2]["time"]), (&json!("17:45"), &json!("9:30"), &json!("0:05")));
        let read = Items::read(&t, t.rows.len(), &mapping, Target::Charts).unwrap();
        assert_eq!(read.errors.len(), 0, "{:?}", read.errors);
        let jd = |i: usize| read.items[i].1["jd"].as_f64().unwrap();
        let at = |iso: &str| written_moment(&iso[..10], Some(&iso[11..]), DateOrder::DMY).unwrap().to_jd();
        assert_eq!((jd(0), jd(1), jd(2)), (at("1974-11-06 17:45"), at("1980-03-25 09:30"), at("1990-02-01 00:05")));

        // Other shapes: month first settled by a 25th, an order nothing settles, years first, twelve-hour times.
        let shape = |dates: &[&str]| {
            let cells: Vec<Value> = dates.iter().map(|d| json!(d)).collect();
            let format = DateFormat::detect(cells.iter());
            (format.pattern(), format.settled || format.year_first)
        };
        assert_eq!(shape(&["3/4/1999", "12/25/2021"]), ("m/d/Y".to_string(), true));
        assert_eq!(shape(&["3.4.1999", "5.6.2001"]), ("d.m.Y".to_string(), false));
        assert_eq!(shape(&["1999-04-03", "2001-06-05 10:00"]), ("Y-m-d".to_string(), true));
        let clock = |time: &str| time_format([json!(time)].iter()).map(|(pattern, _)| pattern);
        assert_eq!((clock("17:45").as_deref(), clock("17:45:30").as_deref(), clock("5.45 pm").as_deref(), clock("3pm").as_deref()), (Some("H:M"), Some("H:M:S"), Some("h.M am/pm"), Some("h am/pm")));

        // Numbers written as text with a decimal comma are read as such, without being told.
        let t = table_of("name;lat;lng;dob\nAnn;49,3838;12,4470;2000-01-01\nBob;-33,9;151,2;2000-01-01\n");
        let read = Items::read(&t, t.rows.len(), &suggest(Target::Charts, &t.keys), Target::Charts).unwrap();
        assert_eq!((read.errors.len(), read.items.first().map(|(_, r)| r["lat"].as_f64())), (0, Some(Some(49.3838))), "{:?} {:?}", read.errors, t.rows);
    }

    #[test]
    fn formats_chosen_for_a_column() {
        // The same cells read three ways: as found, month first, and with decimal hours.
        let csv = "name,lat,lng,date,time\nAnn,1,2,3/4/1999,17.45\nBob,1,2,5/6/2001,9.50\n";
        let moments = |columns: Value| {
            let mut t = table_of(csv);
            let mapping = serde_json::from_value::<Mapping>(json!({ "columns": columns })).unwrap().resolved().unwrap();
            t.time_strings(&mapping, Target::Charts);
            let read = Items::read(&t, t.rows.len(), &mapping, Target::Charts).unwrap();
            assert_eq!(read.errors.len(), 0, "{:?}", read.errors);
            (read.items.iter().map(|(_, r)| r["jd"].as_f64().unwrap()).collect::<Vec<_>>(), t.rows[0]["time"].clone())
        };
        let at = |iso: &str| written_moment(&iso[..10], Some(&iso[11..]), DateOrder::DMY).unwrap().to_jd();
        let base = json!({ "name": "ref", "lat": "lat", "lng": "lng" });
        let with = |date: Value, time: Value| {
            let mut columns = base.clone();
            (columns["date"], columns["time"]) = (date, time);
            moments(columns)
        };
        assert_eq!(with(json!("date"), json!("time")), (vec![at("1999-04-03 17:45"), at("2001-06-05 09:50")], json!("17:45")));
        assert_eq!(with(json!({ "field": "date", "format": "mdy" }), json!("time")).0, vec![at("1999-03-04 17:45"), at("2001-05-06 09:50")]);
        // Year first is honoured too: these dates are not written so, and say as much.
        let t = table_of(csv);
        let ymd = serde_json::from_value::<Mapping>(json!({ "columns": { "name": "ref", "lat": "lat", "lng": "lng", "date": { "field": "date", "format": "ymd" } } })).unwrap().resolved().unwrap();
        let read = Items::read(&t, t.rows.len(), &ymd, Target::Charts).unwrap();
        assert_eq!((read.items.len(), read.errors[0]["error"].as_str()), (0, Some("Ann: not a date: 3/4/1999")));
        let iso = table_of("name,lat,lng,date\nAnn,1,2,1999-04-03\nBob,1,2,2001/6/5\n");
        let read = Items::read(&iso, 2, &ymd, Target::Charts).unwrap();
        assert_eq!(read.items.iter().map(|(_, r)| r["jd"].as_f64().unwrap()).collect::<Vec<_>>(), vec![at("1999-04-03 00:00"), at("2001-06-05 00:00")]);
        // 17.45 hours is 17:27; 9.5 hours is 9:30.
        assert_eq!(with(json!("date"), json!({ "field": "time", "format": "decimal" })), (vec![at("1999-04-03 17:27"), at("2001-06-05 09:30")], json!("17:27:00")));
        // The sheet says the times are bare numbers, so the client knows to ask.
        let t = table_of(csv);
        let formats = t.formats(&suggest(Target::Charts, &t.keys), Target::Charts);
        assert_eq!((formats["record"]["time"]["numeric"].as_bool(), formats["record"]["date"]["settled"].as_bool()), (Some(true), Some(false)));
        let wrong = |columns: Value| {
            let t = table_of(csv);
            serde_json::from_value::<Mapping>(json!({ "columns": columns })).unwrap().resolved().and_then(|m| Items::read(&t, 2, &m, Target::Charts)).is_err()
        };
        assert!(wrong(json!({ "date": { "field": "date", "format": "ydm" }, "lat": "lat", "lng": "lng" })));
        assert!(wrong(json!({ "lat": { "field": "lat", "format": "dmy" } })) && wrong(json!({ "date": { "format": "dmy" } })));
    }

    #[test]
    fn an_offset_for_the_whole_sheet() {
        // Local times with no offset of their own take the sheet's; a row's own offset comes first.
        let t = table_of("name,lat,lng,born,tz\nAnn,1,2,1/1/2000 17.30,\nBob,1,2,1/1/2000 13.00,1\nCy,1,2,2000-01-01T12:00:00Z,\n");
        let mapping = |tzo: Value| serde_json::from_value::<Mapping>(json!({ "tzo": tzo, "columns": { "name": "ref", "lat": "lat", "lng": "lng", "born": "dt", "tz": "offset" } })).unwrap().resolved().unwrap();
        let read = Items::read(&t, t.rows.len(), &mapping(json!(19800)), Target::Charts).unwrap();
        assert_eq!(read.errors.len(), 0, "{:?}", read.errors);
        let got: Vec<(Option<f64>, Option<i64>)> = read.items.iter().map(|(_, r)| (r["jd"].as_f64(), r["tzo"].as_i64())).collect();
        assert_eq!(got, [(Some(2_451_545.0), Some(19800)), (Some(2_451_545.0), Some(3600)), (Some(2_451_545.0), Some(0))]);
        // Without it the first is UTC as written, and carries no offset.
        let read = Items::read(&t, 1, &mapping(Value::Null), Target::Charts).unwrap();
        assert_eq!((read.items[0].1["jd"].as_f64(), read.items[0].1.get("tzo")), (Some(2_451_545.0 + 5.5 / 24.0), None));
        assert!(Items::read(&t, 1, &mapping(json!(90000)), Target::Charts).is_err());
    }
}
