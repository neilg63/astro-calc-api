//! Dashas: planetary periods. A system shares a span of years among a cycle of lords; the
//! nakshatra of a seed point (the Moon, usually) picks the lord in force and how much of its
//! period has passed. Every period divides again among the whole cycle, beginning with its
//! own lord, each lord taking its share of the years, down to [`LEVELS`] levels.
//!
//! Only the seed's sidereal longitude comes from the ephemeris: the rest is arithmetic, and a
//! client can carry it further from the system's definition.

use rotary_add::SeriesNum;
use serde_json::{Value, json};

use crate::models::nakshatra::{NakshatraNum, SPAN};

/// A nakshatra's number among the 28, with Abhijit as the 22nd.
type Nakshatra28Num = SeriesNum<28>;

/// How deep the periods divide.
pub const LEVELS: u8 = 5;
/// The most levels a response carries: beyond this a client divides the periods itself.
pub const MAX_DEPTH: u8 = 3;
/// The shortest and longest span of years a cycle may be scaled to.
pub const YEARS_RANGE: (f64, f64) = (0.5, 120.0);
/// Days in a year, unless the request gives another length.
pub const YEAR_LENGTH: f64 = 365.242_199;

/// Abhijit, the 28th nakshatra, lies between Uttara Ashadha and Shravana.
const ABHIJIT: (f64, f64) = (20.75 * SPAN, (21.0 + 1.0 / 15.0) * SPAN);

/// A lord's body key and its years in the unscaled cycle.
type Lord = (&'static str, f64);

/// How a nakshatra leads to a lord of the cycle.
#[derive(Debug, Clone, Copy)]
enum Mapping {
    /// One lord per nakshatra from Ashwini, counted from the nakshatra `offset` after the seed's.
    Repeat { offset: u8 },
    /// One lord per nakshatra counted from the `anchor` nakshatra (1 to 27), forwards or
    /// backwards; the count begins again each time it comes round to the anchor.
    Anchored { anchor: u8, backward: bool },
    /// Each lord, in cycle order, rules a run of the 28 nakshatras: first and last, 1 to 28.
    Grouped(&'static [(u8, u8)]),
}

/// A dasha system.
#[derive(Debug, Clone, Copy)]
pub struct System {
    pub key: &'static str,
    /// The lords in order, with their years.
    lords: &'static [Lord],
    mapping: Mapping,
}

const VIMSHOTTARI: &[Lord] = &[("ke", 7.0), ("ve", 20.0), ("su", 6.0), ("mo", 10.0), ("ma", 7.0), ("ra", 18.0), ("ju", 16.0), ("sa", 19.0), ("me", 17.0)];

const fn vimshottari(key: &'static str, offset: u8) -> System {
    System { key, lords: VIMSHOTTARI, mapping: Mapping::Repeat { offset } }
}

const fn anchored(key: &'static str, lords: &'static [Lord], anchor: u8, backward: bool) -> System {
    System { key, lords, mapping: Mapping::Anchored { anchor, backward } }
}

/// The systems, in the order a menu lists them.
pub const SYSTEMS: &[System] = &[
    vimshottari("vimshottari", 0),
    vimshottari("vimshottari_utpanna", 4),
    vimshottari("vimshottari_kshema", 3),
    vimshottari("vimshottari_adhana", 7),
    System {
        key: "ashtottari",
        lords: &[("su", 6.0), ("mo", 15.0), ("ma", 8.0), ("me", 17.0), ("sa", 10.0), ("ju", 19.0), ("ra", 12.0), ("ve", 21.0)],
        mapping: Mapping::Grouped(&[(6, 9), (10, 12), (13, 16), (17, 19), (20, 23), (24, 26), (27, 2), (3, 5)]),
    },
    anchored(
        "shodshottari",
        &[("su", 11.0), ("ma", 12.0), ("ju", 13.0), ("sa", 14.0), ("ke", 15.0), ("mo", 16.0), ("me", 17.0), ("ve", 18.0)],
        8,
        false,
    ),
    System {
        key: "shashtihayani",
        lords: &[("ju", 10.0), ("su", 10.0), ("ma", 10.0), ("mo", 6.0), ("me", 6.0), ("ve", 6.0), ("sa", 6.0), ("ra", 6.0)],
        mapping: Mapping::Grouped(&[(1, 3), (4, 7), (8, 10), (11, 14), (15, 17), (18, 21), (22, 24), (25, 28)]),
    },
    anchored(
        "dvadashottari",
        &[("su", 7.0), ("ju", 9.0), ("ke", 11.0), ("me", 13.0), ("ra", 15.0), ("ma", 17.0), ("sa", 19.0), ("mo", 21.0)],
        27,
        true,
    ),
    anchored("panchottari", &[("su", 12.0), ("me", 13.0), ("sa", 14.0), ("ma", 15.0), ("ve", 16.0), ("mo", 17.0), ("ju", 18.0)], 17, false),
    anchored("shadabtika", &[("su", 5.0), ("mo", 5.0), ("ve", 10.0), ("me", 10.0), ("ju", 20.0), ("ma", 20.0), ("sa", 30.0)], 27, false),
    anchored(
        "chaturashitisama",
        &[("su", 12.0), ("mo", 12.0), ("ma", 12.0), ("me", 12.0), ("ju", 12.0), ("ve", 12.0), ("sa", 12.0)],
        15,
        false,
    ),
    anchored(
        "dvisaptisama",
        &[("su", 9.0), ("mo", 9.0), ("ma", 9.0), ("me", 9.0), ("ju", 9.0), ("ve", 9.0), ("sa", 9.0), ("ra", 9.0)],
        19,
        false,
    ),
    anchored(
        "shadtrimshasama",
        &[("mo", 1.0), ("su", 2.0), ("ju", 3.0), ("ma", 4.0), ("me", 5.0), ("sa", 6.0), ("ve", 7.0), ("ra", 8.0)],
        22,
        false,
    ),
];

/// The points a cycle may be counted from, as body keys.
pub const SEEDS: &[&str] = &["as", "su", "mo", "ma", "me", "ju", "ve", "sa", "ra", "ke"];

/// Where a seed's longitude puts it in a system.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seed {
    /// The seed's nakshatra in the system's scheme: 1 to 27, or 1 to 28 with Abhijit as 22.
    pub nakshatra: u8,
    /// The lord in force, as an index into the cycle.
    pub lord: usize,
    /// How much of that lord's arc lies behind the seed, 0 to 1.
    pub fraction: f64,
}

/// The nakshatra of a longitude among the 28: Abhijit is 22 and those after it are one more
/// than among the 27.
fn nakshatra28(lng: f64) -> u8 {
    let n = ((lng / SPAN) as u8).min(26) + 1;
    if lng < ABHIJIT.0 {
        n
    } else if lng < ABHIJIT.1 {
        22
    } else {
        n + 1
    }
}

/// Where nakshatra `n` of the 28 begins, in degrees; `n` of 29 is the end of the circle.
fn start28(n: u8) -> f64 {
    match n {
        0..=21 => (n as f64 - 1.0) * SPAN,
        22 => ABHIJIT.0,
        23 => ABHIJIT.1,
        _ => (n as f64 - 2.0) * SPAN,
    }
}

impl System {
    pub fn find(key: &str) -> Option<&'static System> {
        let key = key.trim().to_ascii_lowercase();
        SYSTEMS.iter().find(|s| s.key == key)
    }

    /// The years of one whole cycle, unscaled.
    pub fn base_years(&self) -> f64 {
        self.lords.iter().map(|l| l.1).sum()
    }

    /// 27, or 28 where Abhijit counts.
    pub fn scheme(&self) -> u8 {
        if matches!(self.mapping, Mapping::Grouped(_)) { 28 } else { 27 }
    }

    /// The lord and balance for a seed at a sidereal longitude.
    pub fn seed(&self, lng: f64) -> Seed {
        let lng = lng.rem_euclid(360.0);
        let n = self.lords.len();
        let nakshatra = NakshatraNum::from_index(((lng / SPAN) as i64).min(26));
        let within = (lng - nakshatra.index() as f64 * SPAN).clamp(0.0, SPAN) / SPAN;
        let num = nakshatra.value() as u8;
        match self.mapping {
            Mapping::Repeat { offset } => {
                // The lords take the nakshatras in turn from Ashwini, round after round.
                let counted_from = nakshatra + offset as i64;
                Seed { nakshatra: num, lord: counted_from.raw_index() as usize % n, fraction: within }
            }
            Mapping::Anchored { anchor, backward } => {
                // Counting the anchor as the first: the lord is the one at that count.
                let anchor = NakshatraNum::new(anchor as i64);
                let count = if backward { nakshatra.count_to(anchor) } else { anchor.count_to(nakshatra) };
                Seed { nakshatra: num, lord: (count as usize - 1) % n, fraction: within }
            }
            Mapping::Grouped(groups) => {
                let nak = nakshatra28(lng);
                // A run may pass the 28th and go on from the 1st: counting from its first
                // place, a nakshatra is in the run if it comes no later than the last.
                let place = |n: u8| Nakshatra28Num::new(n as i64);
                let holds = |&(from, to): &(u8, u8)| place(from).count_to(place(nak)) <= place(from).count_to(place(to));
                let lord = groups.iter().position(holds).unwrap_or(0);
                let (from, to) = groups[lord];
                let begin = start28(from);
                let arc = (start28(to + 1) - begin).rem_euclid(360.0);
                Seed { nakshatra: nak, lord, fraction: ((lng - begin).rem_euclid(360.0) / arc).clamp(0.0, 1.0) }
            }
        }
    }

    /// The system as a client needs it to divide periods itself: the lords in order with
    /// their unscaled years.
    pub fn json(&self) -> Value {
        json!({
            "key": self.key, "base_years": self.base_years(), "scheme": self.scheme(), "levels": LEVELS,
            "lords": self.lords.iter().map(|(key, years)| json!({ "key": key, "years": years })).collect::<Vec<_>>(),
        })
    }
}

/// One period: its lord's place in the cycle, and when it runs, as Julian Days.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Period {
    pub lord: usize,
    pub start: f64,
    pub end: f64,
}

/// A cycle of a system from a starting lord and moment, scaled to a span of years.
#[derive(Debug, Clone, Copy)]
pub struct Cycle {
    system: &'static System,
    /// Days in the whole cycle.
    days: f64,
    /// The first period's lord and the moment it began.
    first: usize,
    start: f64,
}

impl Cycle {
    /// The cycle in force at `jd` for a seed: `years` long, of years of `year_length` days.
    /// It began when the lord in force did, before `jd` by the share of its period already past.
    pub fn new(system: &'static System, seed: Seed, jd: f64, years: f64, year_length: f64) -> Self {
        let days = years * year_length;
        let first_days = days * system.lords[seed.lord].1 / system.base_years();
        Self { system, days, first: seed.lord, start: jd - seed.fraction * first_days }
    }

    pub fn start(&self) -> f64 {
        self.start
    }

    pub fn end(&self) -> f64 {
        self.start + self.days
    }

    /// The whole cycle from `lord`, filling `start` to `end`: each lord's share is its years.
    fn divide(&self, lord: usize, start: f64, end: f64) -> Vec<Period> {
        let lords = self.system.lords;
        let (base, n) = (self.system.base_years(), lords.len());
        let mut years = 0.0;
        (0..n)
            .map(|i| {
                let lord = (lord + i) % n;
                let from = start + (end - start) * years / base;
                years += lords[lord].1;
                // The last ends exactly where its parent does, whatever the rounding.
                Period { lord, start: from, end: if i + 1 == n { end } else { start + (end - start) * years / base } }
            })
            .collect()
    }

    /// The first level: one period for each lord.
    pub fn periods(&self) -> Vec<Period> {
        self.divide(self.first, self.start, self.end())
    }

    /// The periods a period divides into.
    pub fn children(&self, period: Period) -> Vec<Period> {
        self.divide(period.lord, period.start, period.end)
    }

    /// The period in force at `jd` on each level, the first level first; none outside the cycle.
    pub fn active(&self, jd: f64) -> Vec<Period> {
        let mut chain = Vec::with_capacity(LEVELS as usize);
        let mut list = self.periods();
        for _ in 0..LEVELS {
            let Some(period) = list.iter().copied().find(|p| jd >= p.start && jd < p.end) else { break };
            chain.push(period);
            list = self.children(period);
        }
        chain
    }

    pub fn key(&self, period: Period) -> &'static str {
        self.system.lords[period.lord].0
    }

    /// A period with those below it, to `depth` levels in all.
    pub fn period_json(&self, period: Period, depth: u8) -> Value {
        let mut v = json!({ "key": self.key(period), "start_jd": period.start, "end_jd": period.end });
        if depth > 1 {
            v["children"] = self.children(period).into_iter().map(|p| self.period_json(p, depth - 1)).collect();
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system(key: &str) -> &'static System {
        System::find(key).unwrap()
    }

    #[test]
    fn totals_match_the_names() {
        let years: Vec<f64> = SYSTEMS.iter().map(System::base_years).collect();
        assert_eq!(years, [120.0, 120.0, 120.0, 120.0, 108.0, 116.0, 60.0, 112.0, 105.0, 100.0, 84.0, 72.0, 36.0]);
    }

    #[test]
    fn first_lords() {
        let lord = |key: &str, nak: f64| {
            let s = system(key);
            s.lords[s.seed((nak - 0.5) * SPAN).lord].0
        };
        // Pushya is Saturn's; the variants count from the 5th, 4th and 8th from it: Uttara
        // Phalguni (Sun), Purva Phalguni (Venus) and Swati (Rahu).
        assert_eq!(lord("vimshottari", 8.0), "sa");
        assert_eq!((lord("vimshottari_utpanna", 8.0), lord("vimshottari_kshema", 8.0), lord("vimshottari_adhana", 8.0)), ("su", "ve", "ra"));
        // Counted from the anchor, with a fresh count each time it comes round.
        assert_eq!((lord("shodshottari", 8.0), lord("shodshottari", 7.0), lord("shodshottari", 1.0)), ("su", "ju", "ke"));
        assert_eq!((lord("panchottari", 17.0), lord("panchottari", 16.0), lord("panchottari", 1.0)), ("su", "mo", "ve"));
        assert_eq!((lord("shadabtika", 27.0), lord("shadabtika", 26.0), lord("shadabtika", 1.0)), ("su", "ma", "mo"));
        assert_eq!((lord("chaturashitisama", 15.0), lord("chaturashitisama", 14.0), lord("chaturashitisama", 1.0)), ("su", "ve", "sa"));
        assert_eq!((lord("dvisaptisama", 19.0), lord("dvisaptisama", 18.0), lord("dvisaptisama", 1.0)), ("su", "ma", "mo"));
        assert_eq!((lord("shadtrimshasama", 22.0), lord("shadtrimshasama", 21.0), lord("shadtrimshasama", 1.0)), ("mo", "ju", "ve"));
        // Backwards from Revati.
        assert_eq!((lord("dvadashottari", 27.0), lord("dvadashottari", 26.0), lord("dvadashottari", 1.0)), ("su", "ju", "ke"));
    }

    #[test]
    fn abhijit_and_the_groups() {
        assert_eq!((nakshatra28(0.0), nakshatra28(276.0), nakshatra28(277.0), nakshatra28(281.0), nakshatra28(359.9)), (1, 21, 22, 23, 28));
        let ashtottari = system("ashtottari");
        let at = |lng: f64| {
            let seed = ashtottari.seed(lng);
            (ashtottari.lords[seed.lord].0, seed.fraction)
        };
        // Saturn's four include Abhijit: from Purva Ashadha (253°20′) to the end of Shravana (293°20′).
        assert_eq!(at(253.5).0, "sa");
        assert_eq!(at(278.0).0, "sa");
        assert!((at(273.333_333_333_333_3).1 - 0.5).abs() < 1e-9);
        // Rahu's run crosses 0°: Uttara Bhadrapada, Revati, Ashwini, Bharani.
        assert_eq!((at(334.0).0, at(10.0).0, at(26.0).0, at(27.0).0), ("ra", "ra", "ra", "ve"));
        assert!((at(0.0).1 - 0.5).abs() < 1e-9);
        // Every longitude has a lord, and the fraction runs from 0 to 1.
        for system in SYSTEMS {
            for step in 0..3600 {
                let seed = system.seed(step as f64 / 10.0);
                assert!(seed.lord < system.lords.len() && (0.0..=1.0).contains(&seed.fraction), "{} {step}", system.key);
            }
        }
    }

    #[test]
    fn periods_fill_their_parents() {
        for system in SYSTEMS {
            let years = system.base_years();
            let cycle = Cycle::new(system, system.seed(100.0), 2_438_000.0, years, YEAR_LENGTH);
            let top = cycle.periods();
            assert_eq!(top.len(), system.lords.len());
            assert!((cycle.end() - cycle.start() - years * YEAR_LENGTH).abs() < 1e-6);
            let mut level = top;
            for _ in 1..LEVELS {
                let parent = level[level.len() / 2];
                let children = cycle.children(parent);
                assert_eq!((children[0].lord, children[0].start), (parent.lord, parent.start));
                assert_eq!(children.last().unwrap().end, parent.end);
                assert!(children.windows(2).all(|w| w[0].end == w[1].start));
                level = children;
            }
        }
    }

    #[test]
    fn vimshottari_subdivision_and_scaling() {
        let v = system("vimshottari");
        // A seed at the very start of Pushya: Saturn's 19 years begin at the moment itself.
        let seed = v.seed(7.0 * SPAN);
        assert_eq!((v.lords[seed.lord].0, seed.fraction), ("sa", 0.0));
        let cycle = Cycle::new(v, seed, 2_432_411.0, 120.0, YEAR_LENGTH);
        let mut period = cycle.periods()[0];
        for _ in 0..3 {
            period = cycle.children(period)[0];
        }
        // Saturn at the fourth level: 19 × (19/120)³ years, 27.5 days.
        assert!((period.end - period.start - 19.0 * (19.0f64 / 120.0).powi(3) * YEAR_LENGTH).abs() < 1e-6);
        assert!((period.end - period.start - 27.55).abs() < 0.01);
        // Half the span halves every period and the time already past.
        let mid = v.seed(7.5 * SPAN);
        let (full, half) = (Cycle::new(v, mid, 2_432_411.0, 120.0, YEAR_LENGTH), Cycle::new(v, mid, 2_432_411.0, 60.0, YEAR_LENGTH));
        assert!(((2_432_411.0 - half.start()) * 2.0 - (2_432_411.0 - full.start())).abs() < 1e-6);
        assert!((full.periods()[3].end - full.start() - 2.0 * (half.periods()[3].end - half.start())).abs() < 1e-6);
        // The chain in force at a moment is one period per level, each inside the last.
        let chain = full.active(2_432_411.0);
        assert_eq!(chain.len(), LEVELS as usize);
        assert!(chain.windows(2).all(|w| w[1].start >= w[0].start && w[1].end <= w[0].end));
        assert!(full.active(full.end() + 1.0).is_empty());
    }
}
