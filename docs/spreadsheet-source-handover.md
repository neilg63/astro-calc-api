# Spreadsheets as a data source: handover notes

How to let `astro-calc-api` take a spreadsheet where it now takes a JSON list, using the
[`spreadsheet-to-json`](https://crates.io/crates/spreadsheet-to-json) crate (0.5.3 at the
time of writing).

Status: **built, 2026-11-29**, as `src/handlers/sheet.rs` (with `src/models/mapping.rs` and `src/models/sheet.rs`) with a preview endpoint and a `…/sheet` twin of
each bulk endpoint; see "Spreadsheets as the source" in the README. It departs from these
notes in one way: rows are read flat and fitted to the schema in this project, so that fields
can be combined or split, and dates go through `fuzzy-datetime` directly. What follows is the
original note. At the time of writing: **nothing here is built yet.** The mapping in section 3 was run as a small
standalone program against the published crate, with the output shown. Everything about
endpoints, limits and errors in this project is a proposal.

## 1. The problem

The bulk endpoints take records in a JSON body. `/bulk/aspects/pairs` takes a list of:

```json
{
  "a": { "ref": "UniqueNameA", "lat": 62.1854, "lng": 16.6714, "dt": "1973-04-17T11:23:19Z" },
  "b": { "ref": "UniqueNameB", "lat": 44.8993, "lng": 12.39373, "dt": "1976-12-08T17:39:45Z" }
}
```

People who hold this data in a spreadsheet have it flat, one row per pair:

```text
person_a_name, person_a_dob, person_a_pob, person_a_gender, person_b_name, person_b_dob, person_b_pob, person_b_gender
```

The difference from `spreadsheet-api` is the direction of the mapping. There the sheet
decides the output and the user tidies it. Here **the schema is fixed** (`Record`, `Pair`
in `src/models/record.rs`) and the columns have to be fitted to it, usually with one level of
nesting (`a.…`, `b.…`).

## 2. Approach

Turn each row into the JSON the endpoint already accepts, then hand that list to the code
that exists. Nothing downstream of `parse_items` needs to change.

```text
upload (xlsx, ods, csv…)
   → temp file
   → spreadsheet-to-json, with one Column per schema field     (section 3)
   → Vec<serde_json::Value>, each shaped { "a": {…}, "b": {…} }
   → small fix-ups the crate does not do                        (section 4)
   → parse_items::<Pair>() and the existing aspect search
```

The library does the reading, the type casting and the nesting. This project supplies
the list of schema fields and which column feeds each.

## 3. Mapping columns into a fixed schema

The crate takes a list of `Column`s. Each one says: which sheet column (`source_key`),
how to read its cells (`format`), and where the value goes in the row (`key`). A `key`
of `KeySegment::Object("a", Simple("name"))` puts the value at `a.name`.

Describe the schema once, as data, and build the columns from it:

```rust
use std::sync::Arc;
use serde_json::{Map, Value};
use spreadsheet_to_json::{Column, DateTimeMode, EmptyOutput, Format, KeySegment, OptionSet, process_spreadsheet_direct};

/// One field of the target schema: its name in a record, how a cell is read into it,
/// and whether a record needs it.
struct Field {
    name: &'static str,
    format: &'static str,
    required: bool,
}

const FIELDS: [Field; 4] = [
    Field { name: "name", format: "text", required: true },
    Field { name: "dob", format: "ds", required: true },
    Field { name: "pob", format: "float[](,)", required: true },
    Field { name: "gender", format: "text", required: false },
];
const ROLES: [&str; 2] = ["a", "b"];

/// The column a field of a role is read from when the client names none: person_a_dob.
fn default_source(role: &str, field: &str) -> String {
    format!("person_{role}_{field}")
}

/// `sources` is the client's own mapping, schema path to column: {"a.dob": "born_1"}.
fn columns(sources: &Map<String, Value>) -> Vec<Column> {
    let mut columns = vec![];
    for role in ROLES {
        for field in &FIELDS {
            let path = format!("{role}.{}", field.name);
            let source = sources
                .get(&path)
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| default_source(role, field.name));
            let format: Format = field.format.parse().unwrap_or(Format::Auto);
            let mut column = Column::from_source_key_with_format(&source, None, format, None, DateTimeMode::Full, false);
            column.key = Some(KeySegment::Object(Arc::from(role), Arc::new(KeySegment::Simple(Arc::from(field.name)))));
            if !field.required {
                // no key at all where the cell is blank, so an Option<…> field is None
                column.empty_output = EmptyOutput::Skip;
            }
            columns.push(column);
        }
    }
    columns
}

fn rows(path: &str, sources: &Map<String, Value>) -> Result<Vec<Value>, String> {
    let mut opts = OptionSet::new(path);
    opts.rows.columns = columns(sources);
    let result = process_spreadsheet_direct(&opts).map_err(|e| e.to_string())?;
    Ok(result.to_vec().into_iter().map(|row| Value::Object(row.into_iter().collect())).collect())
}
```

Run on the eight columns above plus an unmapped `notes` column, this gave:

```json
{"a":{"name":"Frank B","dob":"1999-12-23T17:45:00","pob":[49.3838,12.447],"gender":"m"},
 "b":{"name":"Aurelia A","dob":"2001-02-15T10:27:00","pob":[40.416775,-3.70379],"gender":"f"},
 "notes":"x"}
```

and, for a row with `person_a_dob` and `person_a_gender` blank:

```json
{"a":{"name":"No Date","dob":null,"pob":[1.0,2.0]},
 "b":{"name":"B","dob":"2001-02-15T00:00:00","pob":[3.0,4.0],"gender":"f"},
 "notes":"y"}
```

Things that output shows, each of which matters here:

- **Nesting works with one `Column` per field.** No pattern syntax is needed. The
  placeholder patterns of `spread-cli` (`person_a_{field}:a.{field}`) do the same job but
  live in the CLI and in `spreadsheet-api`, not in the crate, and they map whatever
  columns exist. A fixed schema is better served by naming each field.
- **`ds` normalises dates** to `YYYY-MM-DDThh:mm:ss`, whatever the cell held: an ISO
  string with `Z`, `2001-02-15 10:27`, a bare date (midnight), or a real spreadsheet
  date cell. That is the form `JdUt::from_iso` already takes in `Record::input`.
- **`float[](,)` splits a "lat,lng" cell** into two numbers.
- **A blank required cell is `null`**, so deserialising the row fails with a clear
  message. A blank optional cell marked `EmptyOutput::Skip` is simply absent.
- **Unmapped columns stay in the row** (`notes`). Take only the members the schema
  wants before deserialising, or use `#[serde(deny_unknown_fields)]` deliberately.
- **`source_key` is the snake_cased header.** "Person A Name", "person-a-name" and
  `person_a_name` all match `person_a_name`.

### The same thing as JSON

If the mapping is easier to hold as data than as Rust, the crate reads columns from
JSON, with the nested key written as a tagged object:

```rust
let opts = OptionSet::new(path).override_columns(&[
    serde_json::json!({
        "source_key": "person_a_dob",
        "format": "ds",
        "key": { "type": "object", "key": "a", "next": "dob" },
        "empty_output": "auto"
    }),
]);
```

`examples/key_segment_nesting.rs` in the crate's repository has more shapes, including
lists of objects, should a schema ever need a deeper level.

## 4. What the crate does not do, and where to do it

These belong in this project, in a small function applied to each row before
`parse_items`:

| Need | Why the crate stops short | Do this |
|---|---|---|
| `pob` as `lat` and `lng` | It can split one cell into a list, not into two named fields | Read `pob` as `[lat, lng]`, write `lat` and `lng`, reject a list that is not two numbers |
| `ref` | The schema's own name for it | Map the name column straight to `ref` (a `Field` named `ref`), or build it from the row number when the sheet has none |
| `tags` | A free-form object | Give each tag its own column mapped two levels down: `KeySegment::Object("a", Object("tags", Simple("gender")))` |
| Place names instead of coordinates | Reading a file is not geocoding | Out of scope; refuse with a message that says coordinates are needed |
| Required fields | It has no notion of "required" | Let `serde` report it per row, as `parse_items` already does |
| A source column that does not exist | An unmatched `source_key` is silently ignored | Check first: see below |

For `Record` as it stands, the natural field list is `ref`, `dt` (format `ds`), then
either `lat` and `lng` as two `float` columns, or one combined column split afterwards,
plus `alt` (optional) and whichever tag columns the client declares.

### Checking the mapping before reading the file

Because a wrong column name is ignored, a typo would give a sheet full of rows with
missing fields. Read the headers alone first and compare:

```rust
let mut peek = OptionSet::new(path);
peek.max = Some(0);                       // headers only, no rows
let headers = process_spreadsheet_direct(&peek)?.keys;   // the natural, snake_cased keys
```

Report every required field whose source is not among `headers`, in one error, before
reading any rows. Note that `keys` on a result read *with* nested columns is not
meaningful (it lists `a`, `a_02`, …): only use it from this headers-only read.

## 5. Fitting it into this project

**Dependency.** `spreadsheet-to-json = "0.5.3"`. It brings `calamine` (workbooks), `csv`
and `tokio`, which this project already has. Licence is MIT OR Apache-2.0, the same as
here.

**Endpoint.** Either of these keeps the existing endpoints untouched:

- a sibling per endpoint, e.g. `POST /bulk/aspects/pairs/sheet`, taking
  `multipart/form-data` with a `file` part and an optional `mapping` part; or
- the existing endpoints accepting `multipart/form-data` as well as JSON, switched on
  the content type.

The first is simpler to document and to limit separately. The query string stays
exactly as it is (bodies, aspects, perspective, ayanamsha, tags).

**The mapping part.** A JSON object from schema path to column name, all optional:

```json
{ "a.ref": "person_a_name", "a.dt": "person_a_dob", "a.pob": "person_a_pob",
  "b.ref": "person_b_name", "b.dt": "person_b_dob", "b.pob": "person_b_pob" }
```

With sensible defaults (section 3's `default_source`) a sheet that follows the naming
convention needs no mapping at all. Optional extras worth accepting from day one:
`sheet` (name or index, for a workbook with several) and `header_row`.

**The file has to be on disk.** The crate opens a path; it does not read from memory.
Write the upload to a temporary file with the right extension, since the format is
chosen by it, and delete the file when the request ends, on success and on failure.

**It blocks.** `process_spreadsheet_direct` is synchronous and reads the whole sheet.
Call it inside `tokio::task::spawn_blocking`. For very large files the crate also has a
streaming path (`process_spreadsheet_async` with a per-row callback), but the bulk
endpoints hold every record in memory anyway, so the direct call is the match.

**Limits.** Apply the existing ones to the result, not to the upload:

- `MAX_RECORDS` and `MAX_MANY_TO_MANY` to the number of rows read. Set
  `opts.max = Some(limit + 1)` so that an oversized sheet stops early and can be
  refused, instead of being read to the end.
- A separate, smaller cap on the upload itself than `MAX_BODY_BYTES` (64 MB of JSON is
  not the same as 64 MB of spreadsheet). A few megabytes covers 100,000 rows.

**Errors.** `parse_items` already reports a bad item by its index and `ref`. For a
sheet, turn the index into the sheet's row number (index + the first data row) so the
message points at the line the user can see. Keep three kinds apart:

1. the file cannot be read at all (not a spreadsheet, empty, password-protected): 400
   or 422, nothing calculated;
2. the mapping does not fit the sheet (a required column is missing): 422, listing
   every missing column;
3. individual rows are bad: calculated for the rest, with the bad rows under `errors`,
   as the JSON endpoints do now.

**Formats.** `.xlsx`, `.xlsm`, `.xlsb`, `.xls`, `.ods`, `.csv`, `.tsv`. Two things users
will hit:

- a file saved with a `.xls` name that is really an HTML page cannot be read; say so
  rather than "corrupt";
- numbers with a decimal comma (`49,3838`) need `opts.rows.decimal_comma = true`, or
  the per-column equivalent. Offer it as a mapping option. It cannot be combined with a
  "lat,lng" cell split on commas, which is one more reason to prefer separate `lat` and
  `lng` columns.

## 6. Suggested order of work

1. Add the dependency and a `sheet.rs` module holding the `Field` table for `Record`,
   `columns()`, the headers check and the row fix-ups. Unit-test it on small CSV strings
   written to a temp file; no HTTP needed.
2. One endpoint, `POST /bulk/charts/sheet`, since `Record` alone is the simpler schema.
3. `Pair` (`/bulk/aspects/pairs/sheet`), which is the same field table applied under
   two roles.
4. The mapping part, `sheet` and `header_row`, decimal comma.
5. README: the column naming convention, the mapping object, and a sample sheet.

## 7. Open questions

- **Combined or separate coordinates?** The example has `pob` as one "lat,lng" cell.
  Supporting both is cheap (two optional columns, or one split column), but the
  documentation should recommend one.
- **Which name for the date column?** `dob` in the example, `dt` in `Record`. Accepting
  either as the default source avoids a mapping for the common case.
- **Time zones.** `ds` gave the time as written and dropped the trailing `Z`; how it
  treats an explicit offset such as `+02:00` was not tested and needs checking. `Record`
  treats `dt` as UTC. A sheet of local birth times would be silently wrong: either
  require UTC and say so, or add a per-record offset column and apply it in the fix-up.
- **Should `gender` and similar go to `tags`?** They are not part of `Record`; `tags` is
  where the existing `tags` filter would find them.

## 8. Where to look

- This project: `src/models/record.rs` (`Record`, `Pair`) and `src/handlers/bulk.rs` (`list_items`, `parse_items`).
- The crate: `Column`, `KeySegment`, `Format`, `EmptyOutput` and `OptionSet` in
  `src/options.rs` and `src/key_segment.rs`; its README lists the format strings
  (`text`, `int`, `float`, `d0`–`d8`, `date`, `datetime`, `ds`, `truthy`, `float[](,)`).
- `spreadsheet-api` (`src/sheet/mapping.rs`) is a much fuller mapping layer on the same
  crate: a mapping document, validation with per-field errors, previews. It is more
  than this project needs, but it is the place to copy from if the mapping grows.
