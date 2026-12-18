//! Nakshatras: the 27 lunar mansions, equal 13°20′ divisions of the sidereal zodiac from
//! 0° Aries, each of four padas of 3°20′.

use rotary_add::{CycleNum, SeriesNum};
use serde_json::{Value, json};

/// A nakshatra's number, 1 (Ashwini) to 27 (Revati).
pub type NakshatraNum = SeriesNum<27>;
/// A pada's number within its nakshatra, 1 to 4.
pub type PadaNum = SeriesNum<4>;

/// Degrees in one nakshatra.
pub const SPAN: f64 = 360.0 / 27.0;

/// The rulers in Vimshottari order, as body keys; the sequence runs three times through the 27.
const LORDS: [&str; 9] = ["ke", "ve", "su", "mo", "ma", "ra", "ju", "sa", "me"];

/// Where a sidereal longitude falls among the nakshatras.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nakshatra {
    /// 1 (Ashwini) to 27 (Revati).
    pub num: NakshatraNum,
    /// The quarter within it, 1 to 4.
    pub pada: PadaNum,
    /// Degrees travelled within it, from 0 up to 13°20′.
    pub degrees: f64,
}

impl Nakshatra {
    pub fn from_sidereal(lng: f64) -> Self {
        let lng = lng.rem_euclid(360.0);
        // Multiplying first keeps the boundaries exact: 180° is quarter 54 of 108, not 53.99….
        // Of the 108 quarters, counted in fours: the rounds are the nakshatras passed, and
        // the place within the round is the pada.
        let quarter = CycleNum::<4>::new(((lng * 108.0 / 360.0) as i64).min(107));
        let num = NakshatraNum::from_index(quarter.rotations());
        let degrees = (lng - num.index() as f64 * SPAN).clamp(0.0, SPAN);
        Self { num, pada: quarter.normalized().to_series_num(), degrees }
    }

    /// The nakshatra with this index, 0 (Ashwini) to 26 (Revati), at its beginning.
    pub fn from_index(index: u32) -> Self {
        Self { num: NakshatraNum::from_index(index as i64).normalized(), pada: PadaNum::new(1), degrees: 0.0 }
    }

    /// `num` and `lord` alone: what identifies it, apart from any position within it.
    pub fn summary_json(self) -> Value {
        json!({ "num": self.num.value(), "lord": self.lord() })
    }

    /// The ruling body's key: the nine lords take the 27 nakshatras in turn.
    pub fn lord(self) -> &'static str {
        LORDS[self.num.in_cycle_of::<9>().index()]
    }

    /// `num`, `pada`, `lord`, and how far through it the longitude is: `degrees`, and
    /// `fraction` from 0 to 1.
    pub fn json(self) -> Value {
        json!({
            "num": self.num.value(), "pada": self.pada.value(), "lord": self.lord(),
            "degrees": self.degrees, "fraction": self.degrees / SPAN,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divisions_and_lords() {
        let at = |lng: f64| Nakshatra::from_sidereal(lng);
        let places = |lng: f64| (at(lng).num.value(), at(lng).pada.value());
        assert_eq!((places(0.0), at(0.0).lord()), ((1, 1), "ke"));
        assert_eq!(places(13.33), (1, 4));
        assert_eq!((places(13.34), at(13.34).lord()), ((2, 1), "ve"));
        // Spica at 180° sidereal is the middle of Chitra.
        let chitra = at(180.0);
        assert_eq!((places(180.0), chitra.lord()), ((14, 3), "ma"));
        assert!((chitra.degrees - SPAN / 2.0).abs() < 1e-9);
        assert_eq!((places(359.999), at(359.999).lord()), ((27, 4), "me"));
        assert_eq!((places(360.0).0, places(-0.001).0, places(246.7).0), (1, 27, 19));
        // Equal whatever the route: the 28th index is Ashwini again, in the same round.
        assert_eq!(Nakshatra::from_index(27), Nakshatra::from_index(0));
    }
}
