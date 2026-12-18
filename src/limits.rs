//! How much one bulk request may carry.
//!
//! The service has limits of its own, the same for everyone. An application that sets lower
//! ones for some callers puts a [`Limits`] in the request's extensions, from the same
//! middleware that checks who is calling, and the bulk handlers go by it. They never learn
//! who the caller is.

use std::convert::Infallible;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;

/// Most records one request may carry.
pub const MAX_RECORDS: usize = 100_000;
/// Most records for the many-to-many search, whose work grows with the square of the list.
pub const MAX_MANY_TO_MANY: usize = 5_000;
/// Largest request body accepted by the bulk endpoints, in bytes.
pub const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

/// The limits of one request. They can only lower the service's own: a higher value has no
/// effect, and neither does `None`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Limits {
    /// Most records in a bulk request. A pair counts as two, and the rows of a spreadsheet
    /// as records.
    pub max_records: Option<usize>,
    /// Most records in a many-to-many search, which [`max_records`](Self::max_records)
    /// limits too.
    pub max_many_to_many: Option<usize>,
    /// Largest spreadsheet, in bytes.
    pub max_upload_bytes: Option<usize>,
}

impl Limits {
    /// The most records this request may carry.
    pub fn records(&self) -> usize {
        lower(MAX_RECORDS, self.max_records)
    }

    /// The most records this request may compare with each other.
    pub fn many_to_many(&self) -> usize {
        lower(lower(MAX_MANY_TO_MANY, self.max_many_to_many), self.max_records)
    }

    /// The largest spreadsheet this request may send, where the service accepts `most` bytes.
    pub fn upload_bytes(&self, most: usize) -> usize {
        lower(most, self.max_upload_bytes)
    }
}

fn lower(most: usize, wanted: Option<usize>) -> usize {
    wanted.map_or(most, |w| w.min(most))
}

/// The [`Limits`] in the request's extensions, or the service's own without any.
impl<S: Send + Sync> FromRequestParts<S> for Limits {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(parts.extensions.get::<Self>().copied().unwrap_or_default())
    }
}
