//! N-ladder search: geometric probe, binary refinement, monotonicity check.
//!
//! The search is a pure function of a pass/fail oracle, so it is tested against
//! synthetic failure curves without a Soroban host.

use serde::{Deserialize, Serialize};

use crate::scenario::Ladder;

/// Why a rung was run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Probe,
    Refine,
    Confirm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visit {
    pub n: u32,
    pub phase: Phase,
    pub passed: bool,
}

/// How the search ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    /// A failing rung was found and the interval refined to `resolution`.
    Boundary,
    /// Every rung up to `max` passed.
    NoCliffBelowMax,
    /// The first rung already failed.
    FailsAtStart,
    /// `max_steps` ran out before the interval reached `resolution`.
    StepLimit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Search {
    pub visits: Vec<Visit>,
    /// Largest passing N found (0 when the first rung fails).
    pub n_star: u32,
    /// Smallest failing N above `n_star`, if any.
    pub first_failure: Option<u32>,
    pub stop: Stop,
    /// Rungs above the boundary that passed: failure is not monotonic in N.
    pub non_monotonic: Vec<u32>,
}

/// Search for the boundary. `max` is the effective last rung.
pub fn search(ladder: &Ladder, max: u32, mut passes: impl FnMut(u32, Phase) -> bool) -> Search {
    let mut visits = Vec::new();
    let mut run = |n: u32, phase: Phase, visits: &mut Vec<Visit>| {
        let passed = passes(n, phase);
        visits.push(Visit { n, phase, passed });
        passed
    };
    let budget = ladder.max_steps as usize;

    // 1. Probe geometrically.
    let mut n = ladder.start.min(max);
    let mut last_pass: Option<u32> = None;
    let first_fail = loop {
        if run(n, Phase::Probe, &mut visits) {
            last_pass = Some(n);
            if n >= max {
                return Search {
                    visits,
                    n_star: n,
                    first_failure: None,
                    stop: Stop::NoCliffBelowMax,
                    non_monotonic: Vec::new(),
                };
            }
            if visits.len() >= budget {
                return Search {
                    visits,
                    n_star: n,
                    first_failure: None,
                    stop: Stop::StepLimit,
                    non_monotonic: Vec::new(),
                };
            }
            let next = (f64::from(n) * ladder.growth).ceil() as u64;
            n = next.max(u64::from(n) + 1).min(u64::from(max)) as u32;
        } else {
            break n;
        }
    };

    let Some(mut lo) = last_pass else {
        return Search {
            visits,
            n_star: 0,
            first_failure: Some(first_fail),
            stop: Stop::FailsAtStart,
            non_monotonic: Vec::new(),
        };
    };
    let mut hi = first_fail;

    // 2. Refine by bisection.
    let mut stop = Stop::Boundary;
    while hi - lo > ladder.resolution {
        if visits.len() >= budget {
            stop = Stop::StepLimit;
            break;
        }
        let mid = lo + (hi - lo) / 2;
        if run(mid, Phase::Refine, &mut visits) {
            lo = mid;
        } else {
            hi = mid;
        }
    }

    // 3. Confirm monotonicity: rungs above the first failure must also fail.
    let mut non_monotonic = Vec::new();
    if ladder.confirm {
        let mut probe = hi;
        for _ in 0..2 {
            if visits.len() >= budget {
                break;
            }
            let next =
                ((f64::from(probe) * ladder.growth).ceil() as u64).min(u64::from(max)) as u32;
            if next <= probe || visits.iter().any(|v| v.n == next) {
                break;
            }
            probe = next;
            if run(probe, Phase::Confirm, &mut visits) {
                non_monotonic.push(probe);
            }
        }
        // Earlier probe rungs above the boundary count too.
        for v in &visits {
            if v.passed && v.n > hi && !non_monotonic.contains(&v.n) {
                non_monotonic.push(v.n);
            }
        }
        non_monotonic.sort_unstable();
    }

    Search {
        visits,
        n_star: lo,
        first_failure: Some(hi),
        stop,
        non_monotonic,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ladder(start: u32, growth: f64) -> Ladder {
        Ladder {
            start,
            growth,
            max: None,
            resolution: 1,
            max_steps: 40,
            confirm: true,
        }
    }

    #[test]
    fn finds_an_exact_boundary() {
        for cliff in [1, 37, 100, 1_361, 1_362, 9_999] {
            let s = search(&ladder(10, 1.6), 20_000, |n, _| n <= cliff);
            if cliff < 10 {
                assert_eq!(s.stop, Stop::FailsAtStart);
                continue;
            }
            assert_eq!(s.n_star, cliff, "cliff {cliff}");
            assert_eq!(s.first_failure, Some(cliff + 1));
            assert_eq!(s.stop, Stop::Boundary);
            assert!(s.non_monotonic.is_empty());
        }
    }

    #[test]
    fn reports_no_cliff_when_max_passes() {
        let s = search(&ladder(100, 2.0), 5_000, |_, _| true);
        assert_eq!(s.stop, Stop::NoCliffBelowMax);
        assert_eq!(s.n_star, 5_000);
        assert_eq!(s.visits.last().unwrap().n, 5_000);
    }

    #[test]
    fn reports_failure_at_start() {
        let s = search(&ladder(100, 2.0), 5_000, |_, _| false);
        assert_eq!(s.stop, Stop::FailsAtStart);
        assert_eq!(s.n_star, 0);
        assert_eq!(s.first_failure, Some(100));
    }

    #[test]
    fn coarse_resolution_reports_an_interval() {
        let mut l = ladder(10, 1.6);
        l.resolution = 50;
        let s = search(&l, 20_000, |n, _| n <= 1_362);
        assert!(s.n_star <= 1_362 && s.first_failure.unwrap() > 1_362);
        assert!(s.first_failure.unwrap() - s.n_star <= 50);
    }

    #[test]
    fn step_limit_stops_early_with_a_wider_interval() {
        let mut l = ladder(10, 1.6);
        l.max_steps = 12;
        let s = search(&l, 20_000, |n, _| n <= 1_362);
        assert_eq!(s.stop, Stop::StepLimit);
        assert!(s.visits.len() <= 12);
        assert!(s.n_star <= 1_362 && s.first_failure.unwrap() > 1_362);
    }

    #[test]
    fn flags_non_monotonic_failure() {
        // Fails only between 500 and 700: a bucket fills, then a new one opens.
        let s = search(&ladder(100, 1.6), 20_000, |n, _| !(500..700).contains(&n));
        assert!(!s.non_monotonic.is_empty(), "{s:?}");
        assert!(s.non_monotonic.iter().all(|&n| n > s.n_star));
    }

    #[test]
    fn never_exceeds_max() {
        let s = search(&ladder(10, 3.0), 1_000, |n, _| n <= 999);
        assert!(s.visits.iter().all(|v| v.n <= 1_000));
        assert_eq!(s.n_star, 999);
    }
}
