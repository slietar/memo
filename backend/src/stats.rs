//! The Stats page: everything is computed from `review_log` and
//! `review_state`, so nothing extra is tracked to show it.
//!
//! Days are the user's local days (`users.timezone`), so a review at 23:30
//! counts for the day it was made on, wherever the server runs.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use crate::auth::AuthUser;
use crate::collections::{enabled_sql, within_sql};
use crate::error::AppResult;
use crate::scheduler::CardState;
use crate::state::AppState;

/// Interval, in days, from which a card counts as mature.
pub const MATURE_DAYS: f64 = 21.0;
/// Days of activity sent for the heatmap: 53 full weeks.
pub const ACTIVITY_DAYS: i64 = 53 * 7;
/// Days of upcoming reviews, starting today.
pub const FORECAST_DAYS: usize = 30;
/// Months in the retention chart, ending with the current one.
pub const RETENTION_MONTHS: usize = 12;
/// Cards listed as hardest.
pub const HARDEST: usize = 5;
/// Longest period asked for, in days; anything longer is all time anyway.
pub const MAX_DAYS: i64 = 100 * 366;

#[derive(Deserialize)]
pub struct StatsQuery {
    /// A folder; every collection when absent or empty.
    collection: Option<String>,
    /// Only reviews from the last N local days, today included, count for
    /// the period figures. Absent or 0 for all time.
    days: Option<i64>,
}

/// One row of `review_log`, with the collection its entry is in now.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct LogRow {
    pub entry_id: String,
    pub rating: i64,
    pub reviewed_at: DateTime<Utc>,
    pub scheduled_days: Option<f64>,
    pub applied: bool,
    /// False when the entry isn't in `entries` at all: then `collection`
    /// is unknown rather than the repo root.
    pub known: bool,
    pub collection: Option<String>,
}

/// An entry with its review state, if it has been reviewed.
#[derive(Debug, Clone)]
pub struct CardRow {
    pub id: String,
    pub title: String,
    pub collection: Option<String>,
    pub suspended: bool,
    pub state: Option<CardState>,
    /// Chance of remembering it right now, for reviewed cards.
    pub recall: Option<f64>,
}

#[derive(sqlx::FromRow)]
struct CardSql {
    id: String,
    title: String,
    collection: Option<String>,
    suspended: bool,
    stability: Option<f64>,
    difficulty: Option<f64>,
    stability_fast: Option<f64>,
    due: Option<DateTime<Utc>>,
    last_review: Option<DateTime<Utc>>,
    first_review: Option<DateTime<Utc>>,
    reps: Option<i64>,
    lapses: Option<i64>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Stats {
    pub days: Option<i64>,
    pub target_retention: f64,
    pub today: Today,
    pub streak: Streak,
    pub period: Period,
    pub retention: Retention,
    pub retention_by_month: Vec<Month>,
    /// Reviews per local day, oldest first, ending today.
    pub activity: Vec<Day>,
    /// Cards due each day from today on; today includes overdue cards.
    pub forecast: Vec<i64>,
    pub cards: Cards,
    pub by_collection: Vec<CollectionStats>,
    pub hardest: Vec<Hard>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Today {
    pub reviews: i64,
    /// Cards reviewed for the first time today.
    pub new: i64,
    pub due_tomorrow: i64,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Streak {
    /// Days in a row with a review, up to today (or yesterday, while today
    /// can still be saved).
    pub current: i64,
    pub best: i64,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Period {
    pub reviews: i64,
    pub active_days: i64,
    /// Days in the period: `days`, or since the first review for all time.
    pub days: i64,
    /// Again, Hard, Good, Easy.
    pub ratings: [i64; 4],
}

/// Share of due cards remembered (rated anything but Again). Only reviews
/// that come after an interval of at least a day count: first sightings and
/// the 10-minute relearning step after Again don't test memory over time.
#[derive(Debug, Serialize, PartialEq)]
pub struct Retention {
    pub rate: Option<f64>,
    pub count: i64,
    pub young: Option<f64>,
    pub mature: Option<f64>,
    /// Average chance of remembering each reviewed card right now.
    pub predicted: Option<f64>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Month {
    /// `YYYY-MM`.
    pub month: String,
    pub rate: Option<f64>,
    pub count: i64,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Day {
    pub date: NaiveDate,
    pub count: i64,
}

#[derive(Debug, Default, Serialize, PartialEq)]
pub struct Cards {
    pub total: i64,
    pub unseen: i64,
    /// Interval under a day: new or relearning after Again.
    pub learning: i64,
    pub young: i64,
    pub mature: i64,
    pub suspended: i64,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct CollectionStats {
    /// The folder, or empty for files at the repo root.
    pub name: String,
    pub cards: i64,
    pub mature: i64,
    pub retention: Option<f64>,
    pub reviews: i64,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Hard {
    pub id: String,
    pub title: String,
    pub collection: Option<String>,
    pub lapses: i64,
    pub recall: Option<f64>,
}

pub async fn handler(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<StatsQuery>,
) -> AppResult<Json<Stats>> {
    let now = Utc::now();
    let tz: Tz = user.timezone.parse().unwrap_or(Tz::UTC);
    let collection = query.collection.filter(|c| !c.is_empty());
    let days = query.days.filter(|d| *d > 0).map(|d| d.min(MAX_DAYS));

    // Every review, whatever folder the entry is in now: history stays
    // history even if a folder was switched off since.
    let logs: Vec<LogRow> = sqlx::query_as(concat!(
        r#"SELECT l.entry_id, l.rating, l.reviewed_at, l.scheduled_days, l.applied,
                  e.id IS NOT NULL AS known, e.collection
           FROM review_log l
           LEFT JOIN entries e ON e.user_id = l.user_id AND e.id = l.entry_id
           WHERE l.user_id = ? AND "#,
        within_sql!(),
        " ORDER BY l.reviewed_at"
    ))
    .bind(user.id)
    .bind(&collection)
    .bind(&collection)
    .bind(&collection)
    .bind(&collection)
    .fetch_all(&state.db)
    .await?;

    // Cards as Review sees them: present, in enabled folders.
    let rows: Vec<CardSql> = sqlx::query_as(concat!(
        r#"SELECT e.id, e.title, e.collection, e.suspended,
                  r.stability, r.difficulty, r.stability_fast, r.due,
                  r.last_review, r.first_review, r.reps, r.lapses
           FROM entries e
           LEFT JOIN review_state r ON r.user_id = e.user_id AND r.entry_id = e.id
           WHERE e.user_id = ? AND e.deleted_at IS NULL AND "#,
        enabled_sql!(),
        " AND ",
        within_sql!()
    ))
    .bind(user.id)
    .bind(&collection)
    .bind(&collection)
    .bind(&collection)
    .bind(&collection)
    .fetch_all(&state.db)
    .await?;

    let cards: Vec<CardRow> = rows
        .into_iter()
        .map(|r| {
            let card_state = match (r.due, r.last_review, r.first_review) {
                (Some(due), Some(last_review), Some(first_review)) => Some(CardState {
                    stability: r.stability.unwrap_or_default() as f32,
                    difficulty: r.difficulty.unwrap_or_default() as f32,
                    stability_fast: r.stability_fast.unwrap_or_default() as f32,
                    due,
                    last_review,
                    first_review,
                    reps: r.reps.unwrap_or_default(),
                    lapses: r.lapses.unwrap_or_default(),
                }),
                _ => None,
            };
            let recall = card_state
                .as_ref()
                .map(|s| state.scheduler.retrievability(s, now));
            CardRow {
                id: r.id,
                title: r.title,
                collection: r.collection,
                suspended: r.suspended,
                state: card_state,
                recall,
            }
        })
        .collect();

    Ok(Json(compute(
        &logs,
        &cards,
        now,
        tz,
        days,
        user.desired_retention,
    )))
}

/// Remembered / tested, or None when nothing was tested.
fn rate(hits: i64, count: i64) -> Option<f64> {
    (count > 0).then(|| hits as f64 / count as f64)
}

#[derive(Default, Clone, Copy)]
struct Tally {
    hits: i64,
    count: i64,
}

impl Tally {
    fn add(&mut self, remembered: bool) {
        self.count += 1;
        self.hits += i64::from(remembered);
    }
    fn rate(self) -> Option<f64> {
        rate(self.hits, self.count)
    }
}

pub fn compute(
    logs: &[LogRow],
    cards: &[CardRow],
    now: DateTime<Utc>,
    tz: Tz,
    days: Option<i64>,
    target_retention: f64,
) -> Stats {
    let local = |t: DateTime<Utc>| t.with_timezone(&tz).date_naive();
    let today = local(now);
    // Whole local days: "7 days" is today and the 6 before it.
    let start = days.map(|d| today - Duration::days(d - 1));
    let in_period = |day: NaiveDate| start.is_none_or(|s| day >= s);

    // The interval each entry was on before a review: the last applied
    // review's scheduled_days. Logs are in time order.
    let mut interval: HashMap<&str, f64> = HashMap::new();
    let mut seen: HashSet<&str> = HashSet::new();

    let mut per_day: BTreeMap<NaiveDate, i64> = BTreeMap::new();
    let mut today_stats = Today {
        reviews: 0,
        new: 0,
        due_tomorrow: 0,
    };
    let mut ratings = [0i64; 4];
    let mut period_reviews = 0;
    let mut period_days: HashSet<NaiveDate> = HashSet::new();
    let (mut all, mut young, mut mature) = (Tally::default(), Tally::default(), Tally::default());
    let mut by_month: BTreeMap<(i32, u32), Tally> = BTreeMap::new();
    let mut col_retention: HashMap<&str, Tally> = HashMap::new();
    let mut col_reviews: HashMap<&str, i64> = HashMap::new();

    for l in logs {
        let day = local(l.reviewed_at);
        *per_day.entry(day).or_default() += 1;
        let first = seen.insert(&l.entry_id);
        if day == today {
            today_stats.reviews += 1;
            today_stats.new += i64::from(first);
        }

        let before = interval.get(l.entry_id.as_str()).copied();
        if l.applied
            && let Some(s) = l.scheduled_days
        {
            interval.insert(&l.entry_id, s);
        }

        let remembered = l.rating > 1;
        let tested = before.is_some_and(|i| i >= 1.0);
        if tested {
            by_month
                .entry((day.year(), day.month()))
                .or_default()
                .add(remembered);
        }

        if !in_period(day) {
            continue;
        }
        // Reviews of entries that are gone count in the totals, not in a folder.
        let col = l.known.then(|| l.collection.as_deref().unwrap_or(""));
        period_reviews += 1;
        period_days.insert(day);
        if let Some(col) = col {
            *col_reviews.entry(col).or_default() += 1;
        }
        if (1..=4).contains(&l.rating) {
            ratings[(l.rating - 1) as usize] += 1;
        }
        if let Some(i) = before.filter(|i| *i >= 1.0) {
            all.add(remembered);
            if let Some(col) = col {
                col_retention.entry(col).or_default().add(remembered);
            }
            if i >= MATURE_DAYS {
                mature.add(remembered);
            } else {
                young.add(remembered);
            }
        }
    }

    // Streaks over every day with a review.
    let mut best = 0;
    let mut run = 0;
    let mut prev: Option<NaiveDate> = None;
    for &d in per_day.keys() {
        run = if prev.is_some_and(|p| d - p == Duration::days(1)) {
            run + 1
        } else {
            1
        };
        best = best.max(run);
        prev = Some(d);
    }
    let mut current = 0;
    let mut d = if per_day.contains_key(&today) {
        today
    } else {
        today - Duration::days(1)
    };
    while per_day.contains_key(&d) {
        current += 1;
        d -= Duration::days(1);
    }

    let activity = (0..ACTIVITY_DAYS)
        .rev()
        .map(|back| {
            let date = today - Duration::days(back);
            Day {
                date,
                count: per_day.get(&date).copied().unwrap_or(0),
            }
        })
        .collect();

    let mut months = Vec::with_capacity(RETENTION_MONTHS);
    let (mut y, mut m) = (today.year(), today.month());
    for _ in 0..RETENTION_MONTHS {
        let t = by_month.get(&(y, m)).copied().unwrap_or_default();
        months.push(Month {
            month: format!("{y:04}-{m:02}"),
            rate: t.rate(),
            count: t.count,
        });
        (y, m) = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
    }
    months.reverse();

    // Cards.
    let mut counts = Cards::default();
    let mut forecast = vec![0i64; FORECAST_DAYS];
    let mut recall_sum = 0.0;
    let mut recall_n = 0;
    let mut col_cards: BTreeMap<&str, (i64, i64)> = BTreeMap::new();
    for c in cards {
        counts.total += 1;
        let col = col_cards
            .entry(c.collection.as_deref().unwrap_or(""))
            .or_default();
        col.0 += 1;
        if c.suspended {
            counts.suspended += 1;
            continue;
        }
        let ivl = c
            .state
            .as_ref()
            .map(|s| (s.due - s.last_review).num_seconds() as f64 / 86_400.0);
        if ivl.is_some_and(|i| i >= MATURE_DAYS) {
            col.1 += 1;
        }
        let (Some(s), Some(ivl)) = (&c.state, ivl) else {
            counts.unseen += 1;
            continue;
        };
        if ivl < 1.0 {
            counts.learning += 1;
        } else if ivl < MATURE_DAYS {
            counts.young += 1;
        } else {
            counts.mature += 1;
        }
        let ahead = (local(s.due) - today).num_days().max(0) as usize;
        if ahead < FORECAST_DAYS {
            forecast[ahead] += 1;
        }
        if let Some(r) = c.recall {
            recall_sum += r;
            recall_n += 1;
        }
    }
    today_stats.due_tomorrow = forecast[1];

    let mut hardest: Vec<&CardRow> = cards
        .iter()
        .filter(|c| !c.suspended && c.state.as_ref().is_some_and(|s| s.lapses > 0))
        .collect();
    hardest.sort_by(|a, b| {
        let lapses = |c: &CardRow| c.state.as_ref().map_or(0, |s| s.lapses);
        lapses(b).cmp(&lapses(a)).then(
            a.recall
                .partial_cmp(&b.recall)
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
    let hardest = hardest
        .into_iter()
        .take(HARDEST)
        .map(|c| Hard {
            id: c.id.clone(),
            title: c.title.clone(),
            collection: c.collection.clone(),
            lapses: c.state.as_ref().map_or(0, |s| s.lapses),
            recall: c.recall,
        })
        .collect();

    // Folders with entries now, and folders reviewed in the period whose
    // entries have since moved, been switched off or been deleted.
    for name in col_reviews.keys() {
        col_cards.entry(name).or_default();
    }
    let by_collection = col_cards
        .into_iter()
        .map(|(name, (n, mature))| CollectionStats {
            name: name.to_string(),
            cards: n,
            mature,
            retention: col_retention.get(name).and_then(|t| t.rate()),
            reviews: col_reviews.get(name).copied().unwrap_or(0),
        })
        .collect();

    let span = match days {
        Some(d) => d,
        None => per_day
            .keys()
            .next()
            .map_or(0, |first| (today - *first).num_days() + 1),
    };

    Stats {
        days,
        target_retention,
        today: today_stats,
        streak: Streak { current, best },
        period: Period {
            reviews: period_reviews,
            active_days: period_days.len() as i64,
            days: span,
            ratings,
        },
        retention: Retention {
            rate: all.rate(),
            count: all.count,
            young: young.rate(),
            mature: mature.rate(),
            predicted: (recall_n > 0).then(|| recall_sum / recall_n as f64),
        },
        retention_by_month: months,
        activity,
        forecast,
        cards: counts,
        by_collection,
        hardest,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn log(entry: &str, rating: i64, t: &str, scheduled: f64) -> LogRow {
        LogRow {
            entry_id: entry.into(),
            rating,
            reviewed_at: at(t),
            scheduled_days: Some(scheduled),
            applied: true,
            known: true,
            collection: Some("geo".into()),
        }
    }

    fn card(id: &str, due: &str, last: &str, lapses: i64) -> CardRow {
        CardRow {
            id: id.into(),
            title: id.into(),
            collection: Some("geo".into()),
            suspended: false,
            state: Some(CardState {
                stability: 1.0,
                difficulty: 5.0,
                stability_fast: 1.0,
                due: at(due),
                last_review: at(last),
                first_review: at(last),
                reps: 1,
                lapses,
            }),
            recall: Some(0.9),
        }
    }

    #[test]
    fn retention_skips_first_reviews_and_relearning() {
        let logs = vec![
            log("a", 3, "2026-12-01T10:00:00Z", 3.0),   // first sighting
            log("a", 1, "2026-12-04T10:00:00Z", 0.007), // tested: forgot
            log("a", 3, "2026-12-04T10:10:00Z", 2.0),   // relearning step
            log("a", 3, "2026-12-06T10:00:00Z", 30.0),  // tested: remembered
            log("a", 4, "2027-01-05T10:00:00Z", 60.0),  // mature: remembered
        ];
        let s = compute(&logs, &[], at("2027-01-06T12:00:00Z"), Tz::UTC, None, 0.9);
        assert_eq!(s.retention.count, 3);
        assert_eq!(s.retention.rate, Some(2.0 / 3.0));
        assert_eq!(s.retention.young, Some(0.5));
        assert_eq!(s.retention.mature, Some(1.0));
        assert_eq!(s.period.ratings, [1, 0, 3, 1]);
        assert_eq!(s.period.days, 37);
        let dec = s
            .retention_by_month
            .iter()
            .find(|m| m.month == "2026-12")
            .unwrap();
        assert_eq!(dec.count, 2);
    }

    #[test]
    fn period_limits_figures_but_not_streaks() {
        let logs = vec![
            log("a", 3, "2026-12-01T10:00:00Z", 3.0),
            log("a", 3, "2026-12-04T10:00:00Z", 8.0),
            log("b", 3, "2026-12-12T10:00:00Z", 1.0),
            log("b", 1, "2026-12-13T10:00:00Z", 0.007),
        ];
        let s = compute(
            &logs,
            &[],
            at("2026-12-13T12:00:00Z"),
            Tz::UTC,
            Some(7),
            0.9,
        );
        assert_eq!(s.period.reviews, 2);
        assert_eq!(s.period.active_days, 2);
        assert_eq!(s.retention.count, 1);
        assert_eq!(
            s.streak,
            Streak {
                current: 2,
                best: 2
            }
        );
        assert_eq!(s.today.reviews, 1);
        assert_eq!(s.today.new, 0);
        assert_eq!(s.activity.len() as i64, ACTIVITY_DAYS);
        assert_eq!(s.activity.last().unwrap().count, 1);
    }

    #[test]
    fn period_is_whole_local_days() {
        // Now is midday on the 13th: a week is the 7th to the 13th, so a
        // review in the afternoon of the 6th is out, though within 168 hours.
        let logs = vec![
            log("a", 3, "2026-12-06T15:00:00Z", 1.0),
            log("a", 3, "2026-12-07T08:00:00Z", 1.0),
            log("a", 3, "2026-12-13T08:00:00Z", 1.0),
        ];
        let s = compute(
            &logs,
            &[],
            at("2026-12-13T12:00:00Z"),
            Tz::UTC,
            Some(7),
            0.9,
        );
        assert_eq!(s.period.reviews, 2);
        assert_eq!(s.period.active_days, 2);
        assert_eq!(s.period.days, 7);
    }

    #[test]
    fn folders_cover_reviews_of_moved_and_missing_entries() {
        let mut moved = log("a", 3, "2026-12-12T10:00:00Z", 1.0);
        moved.collection = Some("old".into());
        let mut missing = log("b", 3, "2026-12-12T11:00:00Z", 1.0);
        missing.known = false;
        missing.collection = None;
        let mut suspended = card("s", "2027-03-01T00:00:00Z", "2026-12-01T00:00:00Z", 0);
        suspended.suspended = true;
        let s = compute(
            &[moved, missing],
            &[suspended],
            at("2026-12-13T12:00:00Z"),
            Tz::UTC,
            None,
            0.9,
        );
        assert_eq!(s.period.reviews, 2);
        let names: Vec<_> = s
            .by_collection
            .iter()
            .map(|c| (c.name.as_str(), c.reviews, c.mature))
            .collect();
        assert_eq!(names, [("geo", 0, 0), ("old", 1, 0)]);
    }

    #[test]
    fn streak_survives_until_today_ends() {
        let logs = vec![
            log("a", 3, "2026-12-10T10:00:00Z", 1.0),
            log("a", 3, "2026-12-11T10:00:00Z", 1.0),
            log("a", 3, "2026-12-12T10:00:00Z", 1.0),
        ];
        let s = compute(&logs, &[], at("2026-12-13T08:00:00Z"), Tz::UTC, None, 0.9);
        assert_eq!(
            s.streak,
            Streak {
                current: 3,
                best: 3
            }
        );
        let s = compute(&logs, &[], at("2026-12-14T08:00:00Z"), Tz::UTC, None, 0.9);
        assert_eq!(s.streak.current, 0);
    }

    #[test]
    fn days_follow_the_users_time_zone() {
        // 23:30 in Paris on the 12th is 22:30 UTC; 00:30 on the 13th is
        // 23:30 UTC on the 12th.
        let logs = vec![
            log("a", 3, "2026-12-12T22:30:00Z", 1.0),
            log("b", 3, "2026-12-12T23:30:00Z", 1.0),
        ];
        let paris: Tz = "Europe/Paris".parse().unwrap();
        let s = compute(&logs, &[], at("2026-12-13T09:00:00Z"), paris, None, 0.9);
        assert_eq!(s.today.reviews, 1);
        assert_eq!(s.streak.current, 2);
    }

    #[test]
    fn cards_by_state_and_forecast() {
        let now = Utc.with_ymd_and_hms(2026, 12, 13, 12, 0, 0).unwrap();
        let mut suspended = card("s", "2026-12-14T00:00:00Z", "2026-12-01T00:00:00Z", 0);
        suspended.suspended = true;
        let unseen = CardRow {
            state: None,
            recall: None,
            ..card("u", "2026-12-14T00:00:00Z", "2026-12-01T00:00:00Z", 0)
        };
        let cards = vec![
            card(
                "learning",
                "2026-12-13T12:10:00Z",
                "2026-12-13T12:00:00Z",
                1,
            ),
            card("overdue", "2026-12-10T00:00:00Z", "2026-12-05T00:00:00Z", 3),
            card("young", "2026-12-14T09:00:00Z", "2026-12-04T09:00:00Z", 0),
            card("mature", "2027-03-01T00:00:00Z", "2026-12-01T00:00:00Z", 0),
            suspended,
            unseen,
        ];
        let s = compute(&[], &cards, now, Tz::UTC, None, 0.9);
        assert_eq!(
            s.cards,
            Cards {
                total: 6,
                unseen: 1,
                learning: 1,
                young: 2,
                mature: 1,
                suspended: 1
            }
        );
        assert_eq!(s.forecast[0], 2);
        assert_eq!(s.today.due_tomorrow, 1);
        assert_eq!(s.forecast.iter().sum::<i64>(), 3);
        assert_eq!(
            s.hardest.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
            ["overdue", "learning"]
        );
        assert_eq!(s.by_collection.len(), 1);
        assert_eq!(s.by_collection[0].cards, 6);
        assert_eq!(s.by_collection[0].mature, 1);
        assert!((s.retention.predicted.unwrap() - 0.9).abs() < 1e-9);
    }
}
