//! Server settings, read from the environment. A `.env` file in the working directory is
//! loaded first; variables already set in the real environment take precedence over it.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;

/// Settings with their defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// `ASTRO_DATA_DIR`: folder holding the `.bsp` ephemeris files. Default `data`.
    pub data_dir: PathBuf,
    /// `ASTRO_STATION_TABLE`: station table file. Default `stations.bin` in the data folder.
    pub station_table: PathBuf,
    /// `HOST`: address to listen on. Default `127.0.0.1`.
    pub host: IpAddr,
    /// `PORT`: port to listen on. Default `8087`.
    pub port: u16,
    /// `MAX_SPREADSHEET_UPLOAD_MB`: largest spreadsheet the bulk endpoints accept, in
    /// megabytes; fractions are allowed. Default `2`.
    pub max_spreadsheet_upload_mb: f64,
}

/// The largest spreadsheet accepted unless `MAX_SPREADSHEET_UPLOAD_MB` says otherwise, in megabytes.
pub const DEFAULT_MAX_SPREADSHEET_UPLOAD_MB: f64 = 2.0;
/// The most `MAX_SPREADSHEET_UPLOAD_MB` may be: the whole request must fit the bulk body limit.
pub const MOST_SPREADSHEET_UPLOAD_MB: f64 = 60.0;

impl Config {
    /// Loads `.env` if there is one, then reads the settings from the environment.
    pub fn load() -> Result<Self, String> {
        match dotenvy::dotenv() {
            Ok(_) => {}
            Err(e) if e.not_found() => {}
            Err(e) => return Err(format!("cannot read .env: {e}")),
        }
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Builds the settings from any source of variables; blank values count as unset.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let get = |key: &str| get(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let data_dir = PathBuf::from(get("ASTRO_DATA_DIR").unwrap_or_else(|| "data".into()));
        let station_table = get("ASTRO_STATION_TABLE").map_or_else(|| data_dir.join("stations.bin"), PathBuf::from);
        let host = match get("HOST") {
            Some(h) => h.parse().map_err(|_| format!("HOST is not an IP address: {h}"))?,
            None => IpAddr::V4(Ipv4Addr::LOCALHOST),
        };
        let port = match get("PORT") {
            Some(p) => p.parse().map_err(|_| format!("PORT is not a port number: {p}"))?,
            None => 8087,
        };
        let max_spreadsheet_upload_mb = match get("MAX_SPREADSHEET_UPLOAD_MB") {
            Some(mb) => match mb.parse::<f64>() {
                Ok(size) if size > 0.0 && size <= MOST_SPREADSHEET_UPLOAD_MB => size,
                _ => return Err(format!("MAX_SPREADSHEET_UPLOAD_MB must be a number above 0 and at most {MOST_SPREADSHEET_UPLOAD_MB}: {mb}")),
            },
            None => DEFAULT_MAX_SPREADSHEET_UPLOAD_MB,
        };
        Ok(Self { data_dir, station_table, host, port, max_spreadsheet_upload_mb })
    }

    /// The largest spreadsheet accepted, in bytes.
    pub fn max_spreadsheet_bytes(&self) -> usize {
        (self.max_spreadsheet_upload_mb * 1024.0 * 1024.0) as usize
    }

    pub fn address(&self) -> SocketAddr {
        SocketAddr::new(self.host, self.port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_overrides_and_bad_values() {
        let none = Config::from_lookup(|_| None).unwrap();
        assert_eq!((none.data_dir.to_str(), none.station_table.to_str(), none.port), (Some("data"), Some("data/stations.bin"), 8087));
        assert_eq!(none.address().to_string(), "127.0.0.1:8087");
        assert_eq!((none.max_spreadsheet_upload_mb, none.max_spreadsheet_bytes()), (2.0, 2 * 1024 * 1024));
        let size = |mb: &str| Config::from_lookup(|k| (k == "MAX_SPREADSHEET_UPLOAD_MB").then(|| mb.to_string())).map(|c| c.max_spreadsheet_bytes());
        assert_eq!((size("5"), size(" 0.5 ")), (Ok(5 * 1024 * 1024), Ok(512 * 1024)));
        assert!(size("0").is_err() && size("-1").is_err() && size("big").is_err() && size("500").is_err());
        let set = Config::from_lookup(|k| match k {
            "ASTRO_DATA_DIR" => Some("/srv/eph".into()),
            "HOST" => Some("0.0.0.0".into()),
            "PORT" => Some(" 9000 ".into()),
            _ => Some("  ".into()),
        })
        .unwrap();
        assert_eq!((set.data_dir.to_str(), set.station_table.to_str()), (Some("/srv/eph"), Some("/srv/eph/stations.bin")));
        assert_eq!(set.address().to_string(), "0.0.0.0:9000");
        let table = Config::from_lookup(|k| (k == "ASTRO_STATION_TABLE").then(|| "/tmp/st.bin".to_string())).unwrap();
        assert_eq!(table.station_table.to_str(), Some("/tmp/st.bin"));
        assert!(Config::from_lookup(|k| (k == "PORT").then(|| "eighty".to_string())).is_err());
        assert!(Config::from_lookup(|k| (k == "HOST").then(|| "localhost".to_string())).is_err());
    }
}
