//! The harmonic that aspects are sought in.
//!
//! The service itself has no parameter for it: aspects are those of the charts as they are.
//! An application that offers harmonic charts puts an [`AspectHarmonic`] in the request's
//! extensions, from its own middleware, and the aspect handlers go by it, as the bulk
//! handlers go by [`Limits`](crate::limits::Limits).

use std::convert::Infallible;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;

/// The harmonic of a request: every longitude is multiplied by it round the circle before
/// aspects are sought, so that in the 5th harmonic two bodies 72° apart are conjunct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AspectHarmonic(pub u32);

impl AspectHarmonic {
    /// The harmonic as the number longitudes are multiplied by; never less than 1.
    pub fn multiplier(self) -> f64 {
        f64::from(self.0.max(1))
    }

    /// Whether the charts are compared as they are.
    pub fn is_first(self) -> bool {
        self.0 <= 1
    }
}

impl Default for AspectHarmonic {
    fn default() -> Self {
        Self(1)
    }
}

/// The [`AspectHarmonic`] in the request's extensions, or the first without any.
impl<S: Send + Sync> FromRequestParts<S> for AspectHarmonic {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(parts.extensions.get::<Self>().copied().unwrap_or_default())
    }
}
