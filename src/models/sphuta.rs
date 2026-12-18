//! Upagrahas, special lagnas and sphuṭas: points of Indian astrology made from the Sun's
//! day and from sums of sidereal longitudes.
//!
//! The arithmetic is kept apart from the ephemeris: [`Sources`] holds the longitudes and
//! day fractions a chart supplies, and the functions here turn them into points. Every
//! longitude is sidereal, in degrees.

use rotary_add::{CycleNum, SeriesNum};

use crate::models::nakshatra::{Nakshatra, SPAN};

/// A weekday, Sunday = 0 to Saturday = 6.
pub type Weekday = CycleNum<7>;
/// One of the eight parts of a day or night, 0 to 7.
pub type DayPart = CycleNum<8>;
/// A sign's number, 1 (Aries) to 12 (Pisces).
pub type SignNum = SeriesNum<12>;

const ARIES: SignNum = SignNum::new(1);
const PISCES: SignNum = SignNum::new(12);

/// The seven weekday lords in weekday order (Sunday first), then the lordless eighth part.
const PARTS: [&str; 8] = ["su", "mo", "ma", "me", "ju", "ve", "sa", ""];

/// The weekday (Sunday = 0 to Saturday = 6) of the local calendar date of a Julian Day,
/// where `offset_secs` is the local offset from UTC. Valid for any date, before 1970 included.
pub fn weekday(jd: f64, offset_secs: i32) -> Weekday {
    // Julian Day 0 began at noon on a Monday.
    let days = (jd + offset_secs as f64 / 86_400.0 + 0.5).floor() as i64;
    (Weekday::new(1) + days).normalized()
}

/// The part of a day or night that its first lord rules. By day that is the weekday's own
/// lord; by night, the lord of the fifth weekday counted from it.
fn first_part(weekday: Weekday, is_day: bool) -> DayPart {
    let first = if is_day { weekday } else { weekday + 4 };
    first.normalized().in_cycle_of()
}

/// An upagraha: the ascendant at a moment within one planet's eighth of the day or night.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Upagraha {
    pub key: &'static str,
    /// The planet whose eighth it falls in, as a body key.
    pub lord: &'static str,
    /// Where in that eighth: 0.0 for its start, 0.5 for its middle.
    pub position: f64,
}

/// Gulika first, as the sphuṭas use it.
pub const UPAGRAHAS: [Upagraha; 6] = [
    Upagraha { key: "gulika", lord: "sa", position: 0.0 },
    Upagraha { key: "mandi", lord: "sa", position: 0.5 },
    Upagraha { key: "kala", lord: "su", position: 0.5 },
    Upagraha { key: "mrtyu", lord: "ma", position: 0.5 },
    Upagraha { key: "yamaghantaka", lord: "ju", position: 0.5 },
    Upagraha { key: "ardhaprahara", lord: "me", position: 0.5 },
];

impl Upagraha {
    /// Which eighth (0 to 7) of the day or night belongs to its lord on a weekday
    /// (Sunday = 0). By day the first eighth is the weekday lord's; by night it is the lord
    /// of the fifth weekday counted from the day's own.
    pub fn part(&self, weekday: Weekday, is_day: bool) -> usize {
        let lord = PARTS.iter().position(|p| *p == self.lord).unwrap_or(0);
        first_part(weekday, is_day).steps_to(DayPart::new(lord as i64)) as usize
    }

    /// How far through the day or night its moment lies, from 0.0 up to 1.0.
    pub fn fraction(&self, weekday: Weekday, is_day: bool) -> f64 {
        (self.part(weekday, is_day) as f64 + self.position) / 8.0
    }
}

/// The lords of the eight parts of a day or night, in order; the lordless one is `""`.
pub fn part_lords(weekday: Weekday, is_day: bool) -> [&'static str; 8] {
    let first = first_part(weekday, is_day);
    std::array::from_fn(|i| PARTS[(first + i as i64).index()])
}

/// What a chart supplies. Longitudes are sidereal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sources {
    pub ascendant: f64,
    pub sun: f64,
    pub moon: f64,
    pub mars: f64,
    pub venus: f64,
    pub jupiter: f64,
    pub rahu: f64,
    pub gulika: f64,
    /// The sum of the Sun's and the Moon's longitudes, which the yogas divide.
    pub yoga_sum: f64,
    /// The Sun's longitude at the sunrise that began the day.
    pub sun_at_sunrise: f64,
    /// The part of the sunrise-to-sunrise day that has passed, from 0.0 up to 1.0.
    pub progress: f64,
}

/// A sidereal longitude worked out from others: a special lagna or a sphuṭa.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AstroPoint {
    pub key: &'static str,
    /// Degrees, from 0 up to 360.
    pub lng: f64,
    /// The ruler of the point's nakshatra, where that is the purpose of the point.
    pub lord: Option<&'static str>,
}

impl AstroPoint {
    /// A point with no lord. The longitude is brought within the circle.
    pub fn simple(key: &'static str, lng: f64) -> Self {
        Self { key, lng: lng.rem_euclid(360.0), lord: None }
    }

    /// A point with the lord of the nakshatra it falls in.
    pub fn new(key: &'static str, lng: f64) -> Self {
        let lng = lng.rem_euclid(360.0);
        Self { key, lng, lord: Some(Nakshatra::from_sidereal(lng).lord()) }
    }

    /// Indu lagna: the values of the ninth lords from the ascendant and from the Moon are
    /// added, the sum is counted in signs from the Moon's own (inclusively, going round the
    /// twelve as often as it takes), and the Moon's degree within its sign is kept.
    pub fn indu_lagna(ascendant: f64, moon: f64) -> Self {
        let moon = moon.rem_euclid(360.0);
        let sum = indu_of_ninth(sign_num(ascendant)) + indu_of_ninth(sign_num(moon));
        let sign = sign_num(moon).nth(sum);
        Self::simple("indu_lagna", sign.index() as f64 * 30.0 + moon % 30.0)
    }

    /// Varṇada lagna from the ascendant and horā lagna. A sign's number counts from Aries
    /// when odd and back from Pisces when even; the two are added if both signs are odd or
    /// both even, and otherwise the horā lagna's is taken from the ascendant's. The
    /// ascendant's degree within its sign is kept.
    pub fn varnada_lagna(ascendant: f64, hora_lagna: f64) -> Self {
        let number = |lng: f64| {
            let sign = sign_num(lng);
            let even = sign.value().is_multiple_of(2);
            (even, if even { sign.count_to(PISCES) } else { ARIES.count_to(sign) } as i64)
        };
        let ((asc_even, asc), (hora_even, hora)) = (number(ascendant), number(hora_lagna));
        let sign = if asc_even == hora_even { SignNum::new(asc + hora) } else { SignNum::new(asc - hora) };
        Self::simple("varnada_lagna", sign.index() as f64 * 30.0 + ascendant.rem_euclid(360.0) % 30.0)
    }
}

/// The sign a longitude falls in.
fn sign_num(lng: f64) -> SignNum {
    SignNum::from_index(((lng.rem_euclid(360.0) / 30.0) as i64).min(11))
}

/// The lords of the signs from Aries, as indexes into [`INDU_VALUES`].
const SIGN_LORDS: [usize; 12] = [2, 5, 3, 1, 0, 3, 5, 2, 4, 6, 6, 4];
/// The Indu values of the Sun, Moon, Mars, Mercury, Jupiter, Venus and Saturn.
const INDU_VALUES: [i64; 7] = [30, 16, 6, 8, 10, 12, 1];

/// The Indu value of the lord of the ninth sign counted from this one.
fn indu_of_ninth(sign: SignNum) -> i64 {
    INDU_VALUES[SIGN_LORDS[sign.nth(9).index()]]
}

/// What the yogi sphuṭa adds to the sum of the Sun's and the Moon's longitudes: 93°20′.
pub const YOGI_OFFSET: f64 = 280.0 / 3.0;

impl Sources {
    /// The special lagnas. Bhāva, horā and ghaṭī lagna start from the Sun at sunrise and go
    /// round the zodiac once, twice and five times in a sunrise-to-sunrise day.
    pub fn lagnas(&self) -> Vec<AstroPoint> {
        let moon_fraction = Nakshatra::from_sidereal(self.moon).degrees / SPAN;
        let hora = self.sun_at_sunrise + self.progress * 720.0;
        vec![
            AstroPoint::simple("sri_lagna", moon_fraction * 360.0 + self.ascendant),
            AstroPoint::indu_lagna(self.ascendant, self.moon),
            AstroPoint::simple("ghati_lagna", self.sun_at_sunrise + self.progress * 1800.0),
            AstroPoint::simple("bhava_lagna", self.sun_at_sunrise + self.progress * 360.0),
            AstroPoint::simple("hora_lagna", hora),
            AstroPoint::varnada_lagna(self.ascendant, hora),
        ]
    }

    /// The sphuṭas, in the order they are usually listed.
    pub fn sphutas(&self) -> Vec<AstroPoint> {
        let yogi = self.yoga_sum + YOGI_OFFSET;
        let tri = self.ascendant + self.moon + self.gulika;
        let catu = tri + self.sun;
        vec![
            AstroPoint::new("yogi_sphuta", yogi),
            AstroPoint::new("avayogi_sphuta", yogi + 560.0 / 3.0),
            AstroPoint::simple("bija_sphuta", self.sun + self.venus + self.jupiter),
            AstroPoint::simple("ksetra_sphuta", self.moon + self.mars + self.jupiter),
            AstroPoint::simple("prana_sphuta", self.ascendant * 5.0 + self.gulika),
            AstroPoint::simple("deha_sphuta", self.moon * 8.0 + self.gulika),
            AstroPoint::simple("mrtyu_sphuta", self.gulika * 7.0 + self.sun),
            AstroPoint::simple("tri_sphuta", tri),
            AstroPoint::simple("catu_sphuta", catu),
            AstroPoint::simple("panca_sphuta", catu + self.rahu),
            AstroPoint::simple("bhrgu_bindu", (self.moon.rem_euclid(360.0) + self.rahu.rem_euclid(360.0)) / 2.0),
        ]
    }

    /// Santāna tithi: the tithi (1 to 30) of five times the Moon's elongation from the Sun.
    pub fn santana_tithi(&self) -> u8 {
        ((((self.moon - self.sun) * 5.0).rem_euclid(360.0) / 12.0) as u8).min(29) + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn weekdays_before_and_after_1970() {
        // 1970-01-01 was a Thursday, 1966-07-18 a Monday, 2024-03-01 a Friday, 1900-01-01 a Monday.
        let weekday = |jd: f64, offset_secs: i32| super::weekday(jd, offset_secs).value();
        assert_eq!((weekday(2_440_587.5, 0), weekday(2_439_325.125, 0), weekday(2_460_370.5, 0), weekday(2_415_020.5, 0)), (4, 1, 5, 1));
        // The local date decides: 23:00 UTC on Thursday is Friday five hours east.
        assert_eq!((weekday(2_440_588.458, 0), weekday(2_440_588.458, 18_000), weekday(2_440_587.6, -18_000)), (4, 5, 3));
    }

    #[test]
    fn eighths_follow_the_weekday() {
        let (sunday, wednesday, saturday) = (Weekday::new(0), Weekday::new(3), Weekday::new(6));
        assert_eq!(part_lords(sunday, true), ["su", "mo", "ma", "me", "ju", "ve", "sa", ""]);
        assert_eq!(part_lords(saturday, true), ["sa", "", "su", "mo", "ma", "me", "ju", "ve"]);
        assert_eq!(part_lords(sunday, false), ["ju", "ve", "sa", "", "su", "mo", "ma", "me"]);
        assert_eq!(part_lords(wednesday, false), ["su", "mo", "ma", "me", "ju", "ve", "sa", ""]);
        assert_eq!(part_lords(saturday, false), ["me", "ju", "ve", "sa", "", "su", "mo", "ma"]);
        // Each upagraha lies in its own lord's part, on every weekday, by day and by night.
        for weekday in (0..7).map(Weekday::new) {
            for is_day in [true, false] {
                for u in UPAGRAHAS {
                    assert_eq!(part_lords(weekday, is_day)[u.part(weekday, is_day)], u.lord);
                }
            }
        }
        let [gulika, mandi, ..] = UPAGRAHAS;
        // Sunday by day: Saturn's is the seventh part. Gulika begins it, Mandi is at its middle.
        assert!(close(gulika.fraction(sunday, true), 6.0 / 8.0) && close(mandi.fraction(sunday, true), 6.5 / 8.0));
        // Saturday: the first part by day; Sunday night: the third.
        assert!(close(gulika.fraction(saturday, true), 0.0) && close(gulika.fraction(sunday, false), 2.0 / 8.0));
    }

    #[test]
    fn lagnas_and_sphutas() {
        let s = Sources {
            ascendant: 100.0,
            sun: 40.0,
            moon: 130.0,
            mars: 200.0,
            venus: 300.0,
            jupiter: 350.0,
            rahu: 10.0,
            gulika: 250.0,
            yoga_sum: 170.0,
            sun_at_sunrise: 39.5,
            progress: 0.25,
        };
        let lagna = |key: &str| s.lagnas().into_iter().find(|p| p.key == key).unwrap().lng;
        // The Moon at 130° is 10° into Magha (120° to 133°20′): three quarters of it.
        assert!(close(lagna("sri_lagna"), (0.75 * 360.0 + 100.0) % 360.0));
        // A quarter of the day: 90°, 180° and 450° on from the Sun at sunrise.
        assert!(close(lagna("bhava_lagna"), 129.5) && close(lagna("hora_lagna"), 219.5) && close(lagna("ghati_lagna"), 129.5));
        // Ascendant in Cancer (4, even: 9), horā lagna in Scorpio (8, even: 5): 5 + 9 = 14, so the second sign.
        assert!(close(lagna("varnada_lagna"), 40.0));
        // Ninth from Cancer is Pisces (Jupiter, 10); ninth from Leo is Aries (Mars, 6): 16, remainder 4,
        // the fourth sign from Leo inclusively: Scorpio, with the Moon's 10° within its sign.
        assert!(close(lagna("indu_lagna"), 220.0));

        let all = s.sphutas();
        let sphuta = |key: &str| all.iter().find(|p| p.key == key).unwrap();
        assert!(close(sphuta("yogi_sphuta").lng, 170.0 + 280.0 / 3.0));
        // 263°20′ is in Purva Ashadha (253°20′ to 266°40′), ruled by Venus; 90° is in Punarvasu.
        assert_eq!(sphuta("yogi_sphuta").lord, Some("ve"));
        assert!(close(sphuta("avayogi_sphuta").lng, 90.0) && sphuta("avayogi_sphuta").lord == Some("ju"));
        assert!(close(sphuta("bija_sphuta").lng, 330.0) && close(sphuta("ksetra_sphuta").lng, 320.0));
        assert!(close(sphuta("prana_sphuta").lng, 30.0) && close(sphuta("deha_sphuta").lng, 210.0) && close(sphuta("mrtyu_sphuta").lng, 350.0));
        assert!(close(sphuta("tri_sphuta").lng, 120.0) && close(sphuta("catu_sphuta").lng, 160.0) && close(sphuta("panca_sphuta").lng, 170.0));
        // The plain mean of the Moon and Rahu, not the middle of the shorter arc between them.
        assert!(close(sphuta("bhrgu_bindu").lng, 70.0) && sphuta("bija_sphuta").lord.is_none());
        // Five times 90° is 90° again: the eighth tithi.
        let tithi = |sun, moon| Sources { sun, moon, ..s }.santana_tithi();
        assert_eq!((tithi(40.0, 130.0), tithi(10.0, 10.0), tithi(0.0, 71.99)), (8, 1, 30));
    }
}
