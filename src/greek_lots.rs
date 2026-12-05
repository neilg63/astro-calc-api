//! Greek lots (Hellenistic lots, or Arabic parts): points made by casting the arc between
//! two places of a chart from the ascendant.
//!
//! The arithmetic is kept apart from the ephemeris: [`Sources`] holds the longitudes a chart
//! supplies, and [`lots`] turns them into points. Every longitude is in degrees, in one
//! zodiac throughout, tropical or sidereal. Most lots swap their two places between a day
//! chart (the Sun above the horizon) and a night chart.

/// What a chart supplies for its lots.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sources {
    pub ascendant: f64,
    pub sun: f64,
    pub moon: f64,
    pub mercury: f64,
    pub venus: f64,
    pub mars: f64,
    pub jupiter: f64,
    pub saturn: f64,
    /// Whether the Sun is above the horizon.
    pub is_day: bool,
}

/// A lot: its key, its name and its longitude.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lot {
    pub key: &'static str,
    pub name: &'static str,
    pub lng: f64,
}

/// The Sun's degree of exaltation (19° Aries) and the Moon's (3° Taurus), as longitudes.
const SUN_EXALTATION: f64 = 19.0;
const MOON_EXALTATION: f64 = 33.0;

/// The lots of a chart, Fortune and Spirit first: the others are built on them.
pub fn lots(s: &Sources) -> Vec<Lot> {
    // The arc from `from` to `to`, cast from the ascendant.
    let cast = |to: f64, from: f64| (s.ascendant + to - from).rem_euclid(360.0);
    // The same, with the two places swapped by night.
    let by_sect = |to: f64, from: f64| if s.is_day { cast(to, from) } else { cast(from, to) };
    let fortune = by_sect(s.moon, s.sun);
    let spirit = by_sect(s.sun, s.moon);
    // The shorter of the two arcs between Fortune and Spirit.
    let between = (fortune - spirit).rem_euclid(360.0);
    let basis = (s.ascendant + between.min(360.0 - between)).rem_euclid(360.0);
    let exaltation = if s.is_day { cast(SUN_EXALTATION, s.sun) } else { cast(MOON_EXALTATION, s.moon) };
    [
        ("fortune", "Fortune", fortune),
        ("spirit", "Spirit", spirit),
        ("eros", "Eros", by_sect(s.venus, spirit)),
        ("necessity", "Necessity", by_sect(fortune, s.mercury)),
        ("courage", "Courage", by_sect(fortune, s.mars)),
        ("victory", "Victory", by_sect(s.jupiter, spirit)),
        ("nemesis", "Nemesis", by_sect(fortune, s.saturn)),
        // These two are the same by day and by night.
        ("sex_female", "Sex (Female)", cast(s.mars, s.moon)),
        ("sex_male", "Sex (Male)", cast(s.venus, s.sun)),
        ("marriage", "Marriage", by_sect(s.venus, s.jupiter)),
        ("children", "Children", by_sect(s.saturn, s.jupiter)),
        ("basis", "Basis", basis),
        ("exaltation", "Exaltation", exaltation),
    ]
    .into_iter()
    .map(|(key, name, lng)| Lot { key, name, lng })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chart(is_day: bool) -> Sources {
        Sources { ascendant: 100.0, sun: 10.0, moon: 250.0, mercury: 20.0, venus: 40.0, mars: 300.0, jupiter: 130.0, saturn: 200.0, is_day }
    }

    fn lng(list: &[Lot], key: &str) -> f64 {
        list.iter().find(|l| l.key == key).unwrap_or_else(|| panic!("no {key}")).lng
    }

    #[test]
    fn day_and_night_charts() {
        let (day, night) = (lots(&chart(true)), lots(&chart(false)));
        assert_eq!(day.len(), 13);
        // Fortune by day is the ascendant plus the Moon less the Sun; by night it is Spirit's.
        assert_eq!(lng(&day, "fortune"), 340.0);
        assert_eq!(lng(&day, "spirit"), 220.0);
        assert_eq!((lng(&night, "fortune"), lng(&night, "spirit")), (220.0, 340.0));
        // By day: Venus from Spirit, Fortune from Mercury, Mars and Saturn, Jupiter from Spirit.
        assert_eq!(lng(&day, "eros"), (100.0 + 40.0 - 220.0f64).rem_euclid(360.0));
        assert_eq!(lng(&day, "necessity"), 100.0 + 340.0 - 20.0 - 360.0);
        assert_eq!(lng(&day, "courage"), 100.0 + 340.0 - 300.0);
        assert_eq!(lng(&day, "victory"), 100.0 + 130.0 - 220.0);
        assert_eq!(lng(&day, "nemesis"), 100.0 + 340.0 - 200.0);
        // By night each is reversed, against that chart's own Fortune and Spirit.
        assert_eq!(lng(&night, "eros"), 100.0 + 340.0 - 40.0 - 360.0);
        assert_eq!(lng(&night, "necessity"), (100.0 + 20.0 - 220.0f64).rem_euclid(360.0));
        assert_eq!(lng(&day, "marriage"), 100.0 + 40.0 - 130.0);
        assert_eq!(lng(&night, "marriage"), 100.0 + 130.0 - 40.0);
        assert_eq!(lng(&day, "children"), 100.0 + 200.0 - 130.0);
        assert_eq!(lng(&night, "children"), 100.0 + 130.0 - 200.0);
        for list in [&day, &night] {
            assert_eq!(lng(list, "sex_female"), 100.0 + 300.0 - 250.0);
            assert_eq!(lng(list, "sex_male"), 100.0 + 40.0 - 10.0);
            // Fortune and Spirit are 120° apart the short way.
            assert_eq!(lng(list, "basis"), 220.0);
        }
        assert_eq!(lng(&day, "exaltation"), 100.0 + 19.0 - 10.0);
        assert_eq!(lng(&night, "exaltation"), 100.0 + 33.0 - 250.0 + 360.0);
    }
}
