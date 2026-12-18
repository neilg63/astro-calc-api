//! What the handlers share.

use std::path::Path;

use astro_calc_core::{EphemError, Ephemeris, StationTable};

use crate::config;

/// What the handlers share: the ephemeris and, if present, a pre-computed station table.
pub struct AppState {
    pub eph: Ephemeris,
    pub stations: Option<StationTable>,
    /// Largest spreadsheet the bulk endpoints accept, in bytes.
    pub max_spreadsheet_bytes: usize,
}

impl AppState {
    /// Loads every `.bsp` file in `data_dir`, and `stations.bin` there if it was built from
    /// the same ephemeris.
    pub fn load(data_dir: impl AsRef<Path>) -> Result<Self, EphemError> {
        let table = data_dir.as_ref().join("stations.bin");
        Self::load_with_table(data_dir, table)
    }

    /// Loads every `.bsp` file in `data_dir` and the station table at `table`, which is
    /// ignored if it is missing or was built from a different ephemeris.
    pub fn load_with_table(data_dir: impl AsRef<Path>, table: impl AsRef<Path>) -> Result<Self, EphemError> {
        let eph = Ephemeris::open_dir(&data_dir)?;
        let stations = StationTable::open(table).ok().filter(|t| t.matches(&eph));
        let max_spreadsheet_bytes = (config::DEFAULT_MAX_SPREADSHEET_UPLOAD_MB * 1024.0 * 1024.0) as usize;
        Ok(Self { eph, stations, max_spreadsheet_bytes })
    }
}
