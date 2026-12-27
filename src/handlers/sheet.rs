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

use std::path::Path;

use axum::extract::{Multipart, State};
use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::handlers::common::blocking;
use crate::handlers::{App, Q, Reply, bulk};
use crate::harmonic::AspectHarmonic;
use crate::limits::Limits;
use crate::models::mapping::{Mapping, Target, suggest};
use crate::models::record::Record;
use crate::models::sheet::{Items, PREVIEW_SCAN, Table, TempFile, text};
use crate::reply::Json;

/// Rows a preview shows.
const PREVIEW_ROWS: usize = 20;

/// The kinds of file that can be read, by extension.
const EXTENSIONS: [&str; 7] = ["xlsx", "xlsm", "xlsb", "xls", "ods", "csv", "tsv"];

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
    blocking(move || Table::read(file.path(), &extension, &mapping, max)).await?
}

/// `POST /bulk/sheet/preview`: reads an uploaded spreadsheet and answers with its columns,
/// its first rows and a mapping for `target` (`charts`, `pairs`, `one-to-many` or
/// `many-to-many`): the one sent in the form's `mapping` part, or one guessed from the
/// column names. The first rows are also shown as the records the mapping makes of them.
pub async fn preview(State(app): App, Q(q): Q, limits: Limits, form: Multipart) -> Reply {
    let target_key = q.target.as_deref().unwrap_or("charts");
    let target = Target::from_key(target_key).ok_or_else(|| ApiError::bad(format!("unknown target: {target_key} (charts, pairs, one-to-many or many-to-many)")))?;
    let upload = upload(form, limits.upload_bytes(app.max_spreadsheet_bytes)).await?;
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
        return Err(ApiError::unprocessable(format!("the mapping does not fit the sheet: {}", problems.join("; "))));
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
pub async fn charts(State(app): App, Q(q): Q, limits: Limits, form: Multipart) -> Reply {
    let upload = upload(form, limits.upload_bytes(app.max_spreadsheet_bytes)).await?;
    let (read, _, about) = items(&upload, Target::Charts, limits.records()).await?;
    with_sheet(bulk::charts_of(app, q, limits, values(read.items), read.errors).await, about)
}

/// `POST /bulk/aspects/pairs/sheet`: `/bulk/aspects/pairs` where each row holds a pair.
pub async fn aspects_pairs(State(app): App, Q(q): Q, limits: Limits, harmonic: AspectHarmonic, form: Multipart) -> Reply {
    let upload = upload(form, limits.upload_bytes(app.max_spreadsheet_bytes)).await?;
    let (read, _, about) = items(&upload, Target::Pairs, limits.records() / 2).await?;
    with_sheet(bulk::pairs_of(app, q, limits, harmonic, values(read.items), read.errors).await, about)
}

/// `POST /bulk/aspects/one-to-many/sheet`: `/bulk/aspects/one-to-many` with the targets
/// from a spreadsheet. The source is the form's `source` part, a record as JSON; without
/// one it is a row of the sheet, the mapping's `source_row` or else the first with a record.
pub async fn aspects_one_to_many(State(app): App, Q(q): Q, limits: Limits, harmonic: AspectHarmonic, form: Multipart) -> Reply {
    let upload = upload(form, limits.upload_bytes(app.max_spreadsheet_bytes)).await?;
    let (mut read, _, mut about) = items(&upload, Target::OneToMany, limits.records()).await?;
    let source_row = upload.mapping.as_ref().and_then(|m| m.source_row);
    let source = match upload.source.clone() {
        Some(source) => source,
        None => {
            let at = match source_row {
                Some(row) => read.items.iter().position(|(r, _)| *r == row).ok_or_else(|| ApiError::unprocessable(format!("source_row {row} has no usable record")))?,
                None if read.items.is_empty() => return Err(ApiError::unprocessable("the sheet has no usable record for the source")),
                None => 0,
            };
            let (row, source) = read.items.remove(at);
            about["source_row"] = json!(row);
            source
        }
    };
    let source: Record = serde_json::from_value(source).map_err(|e| ApiError::bad(format!("invalid source: {e}")))?;
    with_sheet(bulk::one_to_many_of(app, q, limits, harmonic, source, values(read.items), read.errors).await, about)
}

/// `POST /bulk/aspects/many-to-many/sheet`: `/bulk/aspects/many-to-many` for the rows of a
/// spreadsheet.
pub async fn aspects_many_to_many(State(app): App, Q(q): Q, limits: Limits, harmonic: AspectHarmonic, form: Multipart) -> Reply {
    let upload = upload(form, limits.upload_bytes(app.max_spreadsheet_bytes)).await?;
    let (read, _, about) = items(&upload, Target::ManyToMany, limits.records()).await?;
    with_sheet(bulk::many_to_many_of(app, q, limits, harmonic, values(read.items), read.errors).await, about)
}
