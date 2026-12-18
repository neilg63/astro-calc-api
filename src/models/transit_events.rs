//! A body's daily round as a run of events: its meridian transits, its rising and setting,
//! and even steps between them.

/// A rising, a setting or a meridian transit: what opens a period of the round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mc,
    Set,
    Ic,
    Rise,
}

impl Kind {
    /// The `type` of the event itself.
    pub fn key(self) -> &'static str {
        match self {
            Self::Mc => "mc",
            Self::Set => "set",
            Self::Ic => "ic",
            Self::Rise => "rise",
        }
    }

    /// The `type` of a step within the period it opens.
    pub fn step_key(self) -> &'static str {
        match self {
            Self::Mc => "mc_progress",
            Self::Set => "set_progress",
            Self::Ic => "ic_progress",
            Self::Rise => "rise_progress",
        }
    }
}

/// One moment of the round.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    pub jd: f64,
    /// What opened the period it is in.
    pub kind: Kind,
    /// True for the event itself, false for a step after it.
    pub event: bool,
    /// How far through the period it is: 0 at the event, short of 1 at the last step.
    pub progress: f64,
}

/// Shares `total` subdivisions among periods by their lengths, at least one each, so that
/// the steps are as near even as the events between them allow.
pub fn apportion(lengths: &[f64], total: usize) -> Vec<usize> {
    let whole: f64 = lengths.iter().sum();
    let total = total.max(lengths.len());
    if whole <= 0.0 || whole.is_nan() {
        return vec![1; lengths.len()];
    }
    let exact: Vec<f64> = lengths.iter().map(|l| l / whole * total as f64).collect();
    let mut shares: Vec<usize> = exact.iter().map(|e| (e.floor() as usize).max(1)).collect();
    // Hand out, or take back, what rounding left over, where it distorts the steps least.
    loop {
        let given: usize = shares.iter().sum();
        if given == total {
            break;
        }
        let pick = |want_more: bool| {
            (0..shares.len())
                .filter(|&i| want_more || shares[i] > 1)
                .max_by(|&a, &b| {
                    let gap = |i: usize| if want_more { exact[i] - shares[i] as f64 } else { shares[i] as f64 - exact[i] };
                    gap(a).total_cmp(&gap(b))
                })
                .unwrap_or(0)
        };
        if given < total {
            let i = pick(true);
            shares[i] += 1;
        } else {
            let i = pick(false);
            shares[i] -= 1;
        }
    }
    shares
}

/// How the steps between events are spaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interval {
    /// As near even in time as the events allow, every event on a step.
    Even,
    /// Sixtieths of the day from one rising to the next.
    Ghati,
    /// Fifteenths of the time from rising to setting, and of the time from setting to rising.
    Muhurta,
}

impl Interval {
    pub fn parse(key: Option<&str>) -> Option<Self> {
        match key.map(|k| k.trim().to_ascii_lowercase()).as_deref() {
            None | Some("" | "even") => Some(Self::Even),
            Some("ghati") => Some(Self::Ghati),
            Some("muhurta") => Some(Self::Muhurta),
            Some(_) => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Even => "even",
            Self::Ghati => "ghati",
            Self::Muhurta => "muhurta",
        }
    }

    /// Steps to a day unless the request says otherwise.
    pub fn default_steps(self) -> u32 {
        match self {
            Self::Even => 120,
            Self::Ghati => 60,
            Self::Muhurta => 30,
        }
    }

    /// Whether an event of this kind opens one of the periods the steps divide.
    pub fn divides_at(self, kind: Kind) -> bool {
        match self {
            Self::Even => true,
            Self::Ghati => kind == Kind::Rise,
            Self::Muhurta => matches!(kind, Kind::Rise | Kind::Set),
        }
    }

    /// Steps in each period, of which a day has `per_day`: all of them from one rising to
    /// the next, or half in each of day and night.
    fn steps_in_period(self, per_day: usize) -> usize {
        if self == Self::Muhurta { per_day / 2 } else { per_day }
    }
}

/// The steps of a body's path through `events` (each with its time, in order), from the
/// last divider at or before `from` to the first at or after `to`, `per_day` to a day.
///
/// With [`Interval::Even`] every event divides. With the others only risings (and
/// settings) do; the events between them keep their places among the steps, each with how
/// far through its period it falls. Returns nothing where the path has fewer than two
/// dividers: a body that never rises has no ghatis.
pub fn path(events: &[(Kind, f64)], interval: Interval, from: f64, to: f64, per_day: usize) -> Vec<Step> {
    let dividers: Vec<(Kind, f64)> = events.iter().copied().filter(|(kind, _)| interval.divides_at(*kind)).collect();
    if dividers.len() < 2 {
        return Vec::new();
    }
    let opens = dividers.iter().rposition(|(_, at)| *at <= from).unwrap_or(0);
    let closes = dividers.iter().position(|(_, at)| *at >= to).unwrap_or(dividers.len() - 1).max(opens + 1);
    let anchors = &dividers[opens..=closes];
    if interval == Interval::Even {
        let days = anchors[anchors.len() - 1].1 - anchors[0].1;
        return steps(anchors, (days * per_day as f64).round() as usize);
    }
    let mut out = steps_shared(anchors, &vec![interval.steps_in_period(per_day).max(1); anchors.len() - 1]);
    for &(kind, at) in events.iter().filter(|(kind, _)| !interval.divides_at(*kind)) {
        if let Some(pair) = anchors.windows(2).find(|w| w[0].1 < at && at < w[1].1) {
            out.push(Step { jd: at, kind, event: true, progress: (at - pair[0].1) / (pair[1].1 - pair[0].1) });
        }
    }
    out.sort_by(|a, b| a.jd.total_cmp(&b.jd));
    out
}

/// The steps of a round that runs through `anchors` (each event with its time, in order),
/// in `total` subdivisions: every event, the steps after it, and the closing event last.
pub fn steps(anchors: &[(Kind, f64)], total: usize) -> Vec<Step> {
    let lengths: Vec<f64> = anchors.windows(2).map(|w| w[1].1 - w[0].1).collect();
    steps_shared(anchors, &apportion(&lengths, total))
}

/// The same, with the subdivisions of each period given.
fn steps_shared(anchors: &[(Kind, f64)], shares: &[usize]) -> Vec<Step> {
    let Some((&(last_kind, last_jd), _)) = anchors.split_last() else { return Vec::new() };
    let mut out = Vec::with_capacity(shares.iter().sum::<usize>() + 1);
    for (pair, &n) in anchors.windows(2).zip(shares) {
        let ((kind, from), (_, to)) = (pair[0], pair[1]);
        for i in 0..n {
            let progress = i as f64 / n as f64;
            out.push(Step { jd: from + (to - from) * progress, kind, event: i == 0, progress });
        }
    }
    out.push(Step { jd: last_jd, kind: last_kind, event: true, progress: 0.0 });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_follow_the_lengths() {
        assert_eq!(apportion(&[0.25, 0.25, 0.25, 0.25], 120), [30, 30, 30, 30]);
        assert_eq!(apportion(&[0.3, 0.2, 0.2, 0.3], 120), [36, 24, 24, 36]);
        // Rounding never loses a subdivision, and no period goes without one.
        let odd = apportion(&[0.301, 0.199, 0.0001, 0.4999], 120);
        assert_eq!(odd.iter().sum::<usize>(), 120);
        assert!(odd.iter().all(|&n| n >= 1));
        assert_eq!(apportion(&[0.5, 0.5], 120), [60, 60]);
    }

    #[test]
    fn ghatis_and_muhurtas() {
        // Two days: a rising at .25 and a setting at .75, transits at 0 and .5.
        let events: Vec<(Kind, f64)> = (0..3)
            .flat_map(|d| [(Kind::Ic, d as f64), (Kind::Rise, d as f64 + 0.25), (Kind::Mc, d as f64 + 0.52), (Kind::Set, d as f64 + 0.65)])
            .collect();
        let ghatis = path(&events, Interval::Ghati, 0.5, 1.5, 60);
        // From the rising before the span to the one after it: two days of 60, and the closing rising.
        let steps: Vec<&Step> = ghatis.iter().filter(|s| s.kind == Kind::Rise).collect();
        assert_eq!((steps.len(), steps[0].jd, steps[120].jd), (121, 0.25, 2.25));
        assert!(steps.windows(2).all(|w| (w[1].jd - w[0].jd - 1.0 / 60.0).abs() < 1e-12));
        // The setting keeps its place: 24 ghatis into the day.
        let set = ghatis.iter().find(|s| s.kind == Kind::Set).unwrap();
        assert!(set.event && (set.progress - 0.4).abs() < 1e-12 && set.jd == 0.65);
        assert_eq!(ghatis.iter().filter(|s| s.event).count(), 3 + 2 + 2 + 2);

        let muhurtas = path(&events, Interval::Muhurta, 0.5, 1.5, 30);
        // Fifteen to a day of 0.4 and fifteen to a night of 0.6.
        let day: Vec<&Step> = muhurtas.iter().filter(|s| s.kind == Kind::Rise && s.jd < 0.65).collect();
        let night: Vec<&Step> = muhurtas.iter().filter(|s| s.kind == Kind::Set && s.jd < 1.25).collect();
        assert_eq!((day.len(), night.len()), (15, 15));
        assert!((day[1].jd - day[0].jd - 0.4 / 15.0).abs() < 1e-12 && (night[1].jd - night[0].jd - 0.6 / 15.0).abs() < 1e-12);
        // A body that never rises has neither.
        assert!(path(&[(Kind::Mc, 0.0), (Kind::Ic, 0.5), (Kind::Mc, 1.0)], Interval::Ghati, 0.2, 0.8, 60).is_empty());
        assert_eq!(path(&[(Kind::Mc, 0.0), (Kind::Ic, 0.5), (Kind::Mc, 1.0)], Interval::Even, 0.2, 0.8, 120).len(), 121);
    }

    #[test]
    fn steps_land_on_the_events() {
        let anchors = [(Kind::Mc, 10.0), (Kind::Set, 10.3), (Kind::Ic, 10.5), (Kind::Rise, 10.7), (Kind::Mc, 11.0)];
        let list = steps(&anchors, 120);
        assert_eq!(list.len(), 121);
        let events: Vec<(Kind, f64)> = list.iter().filter(|s| s.event).map(|s| (s.kind, s.jd)).collect();
        assert_eq!(events, anchors);
        assert!(list.windows(2).all(|w| w[1].jd > w[0].jd));
        let second = list[1];
        assert_eq!((second.kind, second.event), (Kind::Mc, false));
        assert!((second.progress - 1.0 / 36.0).abs() < 1e-12);
    }
}
