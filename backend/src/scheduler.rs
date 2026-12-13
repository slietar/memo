//! Thin wrapper around the `fsrs` crate.

use chrono::{DateTime, Duration, Utc};
use fsrs::{FSRS, MemoryState, NextStates};
use serde::Serialize;

/// How soon a card rated "Again" comes back, so it is relearned in the same
/// session rather than tomorrow.
const RELEARN_DELAY_MINUTES: i64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rating {
    Again = 1,
    Hard = 2,
    Good = 3,
    Easy = 4,
}

impl Rating {
    pub fn from_u8(value: u8) -> Option<Self> {
        Some(match value {
            1 => Rating::Again,
            2 => Rating::Hard,
            3 => Rating::Good,
            4 => Rating::Easy,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
pub struct CardState {
    pub stability: f32,
    pub difficulty: f32,
    pub stability_fast: f32,
    pub due: DateTime<Utc>,
    pub last_review: DateTime<Utc>,
    pub first_review: DateTime<Utc>,
    pub reps: i64,
    pub lapses: i64,
}

impl CardState {
    fn memory(&self) -> MemoryState {
        MemoryState {
            stability: self.stability,
            difficulty: self.difficulty,
            stability_fast: self.stability_fast,
        }
    }
}

/// Interval, in days, that each rating would produce if pressed now.
#[derive(Debug, Clone, Serialize)]
pub struct Previews {
    pub again: f64,
    pub hard: f64,
    pub good: f64,
    pub easy: f64,
}

pub struct Outcome {
    pub state: CardState,
    pub elapsed_days: f64,
    pub scheduled_days: f64,
}

pub struct Scheduler {
    fsrs: FSRS,
}

impl Scheduler {
    pub fn new() -> Self {
        // Default parameters for now; per-user optimisation from review_log
        // can plug in here later via `FSRS::new(&params)`.
        Self {
            fsrs: FSRS::default(),
        }
    }

    fn next_states(
        &self,
        prev: Option<&CardState>,
        at: DateTime<Utc>,
        retention: f32,
    ) -> anyhow::Result<(NextStates, f64)> {
        let elapsed = prev
            .map(|s| ((at - s.last_review).num_seconds().max(0) as f64) / 86_400.0)
            .unwrap_or(0.0);
        let states = self.fsrs.next_states_with_elapsed_days(
            prev.map(CardState::memory),
            retention,
            elapsed as f32,
        )?;
        Ok((states, elapsed))
    }

    pub fn review(
        &self,
        prev: Option<&CardState>,
        rating: Rating,
        at: DateTime<Utc>,
        retention: f32,
    ) -> anyhow::Result<Outcome> {
        let (states, elapsed_days) = self.next_states(prev, at, retention)?;
        let scheduled_days = Previews::from_states(&states).get(rating);
        let chosen = match rating {
            Rating::Again => states.again,
            Rating::Hard => states.hard,
            Rating::Good => states.good,
            Rating::Easy => states.easy,
        };
        let due = at + Duration::seconds((scheduled_days * 86_400.0).round() as i64);
        let lapse = rating == Rating::Again && prev.is_some();
        let state = CardState {
            stability: chosen.memory.stability,
            difficulty: chosen.memory.difficulty,
            stability_fast: chosen.memory.stability_fast,
            due,
            last_review: at,
            first_review: prev.map(|p| p.first_review).unwrap_or(at),
            reps: prev.map(|p| p.reps).unwrap_or(0) + 1,
            lapses: prev.map(|p| p.lapses).unwrap_or(0) + i64::from(lapse),
        };
        Ok(Outcome {
            state,
            elapsed_days,
            scheduled_days,
        })
    }

    /// Chance, from 0 to 1, that the card is remembered at `at`.
    pub fn retrievability(&self, state: &CardState, at: DateTime<Utc>) -> f64 {
        let elapsed = ((at - state.last_review).num_seconds().max(0) as f32) / 86_400.0;
        f64::from(self.fsrs.current_retrievability(state.memory(), elapsed))
    }

    pub fn previews(
        &self,
        prev: Option<&CardState>,
        at: DateTime<Utc>,
        retention: f32,
    ) -> anyhow::Result<Previews> {
        let (s, _) = self.next_states(prev, at, retention)?;
        Ok(Previews::from_states(&s))
    }
}

impl Previews {
    /// Turn FSRS's raw intervals into what each button schedules. "Again"
    /// comes back in a few minutes; the others are whole days, at least one,
    /// and each strictly longer than the button before it. Without that last
    /// rule, a card with low stability (e.g. just relearned after "Again")
    /// gets sub-day intervals for all three, which all round up to one day.
    fn from_states(s: &NextStates) -> Self {
        let days = |i: f32| f64::from(i.round().max(1.0));
        let hard = days(s.hard.interval);
        let good = days(s.good.interval).max(hard + 1.0);
        let easy = days(s.easy.interval).max(good + 1.0);
        Previews {
            again: RELEARN_DELAY_MINUTES as f64 / 1440.0,
            hard,
            good,
            easy,
        }
    }

    fn get(&self, rating: Rating) -> f64 {
        match rating {
            Rating::Again => self.again,
            Rating::Hard => self.hard,
            Rating::Good => self.good,
            Rating::Easy => self.easy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intervals_grow_with_good_reviews() {
        let s = Scheduler::new();
        let t0 = Utc::now();
        let first = s.review(None, Rating::Good, t0, 0.9).unwrap();
        assert_eq!(first.state.reps, 1);
        let t1 = first.state.due;
        let second = s.review(Some(&first.state), Rating::Good, t1, 0.9).unwrap();
        assert!(second.scheduled_days > first.scheduled_days);

        let again = s
            .review(Some(&second.state), Rating::Again, second.state.due, 0.9)
            .unwrap();
        assert_eq!(again.state.lapses, 1);
        assert!(again.state.due - second.state.due < Duration::hours(1));
    }

    #[test]
    fn previews_are_ordered() {
        let p = Scheduler::new().previews(None, Utc::now(), 0.9).unwrap();
        assert!(p.again < p.hard && p.hard < p.good && p.good < p.easy);
    }

    #[test]
    fn previews_are_distinct_after_a_lapse() {
        // A new card rated "Again" has very low stability; reviewing it again
        // used to show "1 day" on Hard, Good and Easy alike.
        let s = Scheduler::new();
        let t0 = Utc::now();
        let lapsed = s.review(None, Rating::Again, t0, 0.9).unwrap();
        let t1 = lapsed.state.due;
        let p = s.previews(Some(&lapsed.state), t1, 0.9).unwrap();
        assert!(p.again < p.hard && p.hard < p.good && p.good < p.easy);

        let good = s
            .review(Some(&lapsed.state), Rating::Good, t1, 0.9)
            .unwrap();
        assert_eq!(good.scheduled_days, p.good);
        assert_eq!(good.state.due - t1, Duration::days(p.good as i64));
    }
}
