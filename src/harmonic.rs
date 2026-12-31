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
///
/// It need not be a whole number: the 7.5th harmonic is as good as the 7th.
///
/// An answer gives each longitude as it stands in the harmonic. With
/// [`with_rotations`](Self::with_rotations) it also gives the multiplication in full: the
/// whole product and the turns of the circle within it, which only a detailed analysis or
/// a drawing of the harmonic needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AspectHarmonic {
    multiple: f64,
    rotations: bool,
}

impl AspectHarmonic {
    /// The harmonic longitudes are multiplied by. One that is not a number above nought
    /// counts as the first.
    pub fn new(multiple: f64) -> Self {
        Self { multiple: if multiple.is_finite() && multiple > 0.0 { multiple } else { 1.0 }, rotations: false }
    }

    /// Has answers show the product and the rotations beside each harmonic longitude.
    pub fn with_rotations(mut self) -> Self {
        self.rotations = true;
        self
    }

    /// The harmonic as the number longitudes are multiplied by.
    pub fn multiplier(self) -> f64 {
        self.multiple
    }

    /// Whether the charts are compared as they are.
    pub fn is_first(self) -> bool {
        self.multiple == 1.0
    }

    /// Whether answers show the product and the rotations.
    pub fn shows_rotations(self) -> bool {
        self.rotations
    }
}

impl Default for AspectHarmonic {
    fn default() -> Self {
        Self::new(1.0)
    }
}

/// The [`AspectHarmonic`] in the request's extensions, or the first without any.
impl<S: Send + Sync> FromRequestParts<S> for AspectHarmonic {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(parts.extensions.get::<Self>().copied().unwrap_or_default())
    }
}
