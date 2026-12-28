//! The cache of the review logs: every card's history and schedule as [`crate::log`]
//! works them out, in SQLite, for the app's and command's queries. It belongs to this
//! device, outside the collection, and is rebuilt from the logs when they change.
//! `sync.rs` keeps the two in step.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Transaction, named_params, params};

use crate::log::{EventId, History, Stamp};
use crate::scheduler::{Elapsed, Memory, Rating, ReviewState};

/// Raised when the tables below change; a cache of another version is built again.
const VERSION: i64 = 1;

/// What the logs give, dropped to be built again. A card's rows in `review_log` are in
/// the order they were studied, which is not always that of their times, as when a
/// clock was wrong.
const TABLES: &str = "
DROP TABLE IF EXISTS card_state;
DROP TABLE IF EXISTS review_log;
DROP TABLE IF EXISTS card_head;
DROP TABLE IF EXISTS log_file;
CREATE TABLE card_state (
    card_id        TEXT PRIMARY KEY,
    stability      REAL NOT NULL,
    difficulty     REAL NOT NULL,
    stability_fast REAL NOT NULL,
    due            INTEGER NOT NULL,
    last_review    INTEGER NOT NULL,
    reps           INTEGER NOT NULL,
    lapses         INTEGER NOT NULL,
    interval_secs  INTEGER NOT NULL
);
-- `rating` 0 is a reset: the card became new again. `review_state` is a `ReviewState`,
-- and NULL, as `taken_ms`, when not known.
CREATE TABLE review_log (
    id             INTEGER PRIMARY KEY,
    event          TEXT NOT NULL,
    card_id        TEXT NOT NULL,
    reviewed_at    INTEGER NOT NULL,
    rating         INTEGER NOT NULL,
    elapsed_days   REAL NOT NULL,
    stability      REAL NOT NULL,
    difficulty     REAL NOT NULL,
    stability_fast REAL NOT NULL,
    interval_secs  INTEGER NOT NULL,
    was_new        INTEGER NOT NULL,
    review_state   INTEGER,
    taken_ms       INTEGER
);
CREATE INDEX review_log_card ON review_log (card_id);
CREATE INDEX review_log_event ON review_log (event);
-- With the rating, counting reviews per day reads only the index.
CREATE INDEX review_log_time ON review_log (reviewed_at, rating);
-- The latest events of each card, which its next one comes after.
CREATE TABLE card_head (
    card_id TEXT NOT NULL,
    event   TEXT NOT NULL,
    PRIMARY KEY (card_id, event)
) WITHOUT ROWID;
-- The log files these came from, as they were.
CREATE TABLE log_file (
    path     TEXT PRIMARY KEY,
    size     INTEGER NOT NULL,
    modified INTEGER NOT NULL
);
";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardState {
    pub memory: Memory,
    /// Unix seconds.
    pub due: i64,
    pub last_review: i64,
    pub reps: u32,
    pub lapses: u32,
    /// The interval the latest review scheduled. Under a day while a failed card
    /// waits to come back.
    pub interval_secs: i64,
}

/// One row of the review log.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoggedReview {
    pub reviewed_at: i64,
    pub rating: Rating,
    pub elapsed_days: f64,
    /// Memory state after the review.
    pub memory: Memory,
    pub interval_secs: i64,
    pub was_new: bool,
    /// `None` for reviews logged before amgi recorded it.
    pub state: Option<ReviewState>,
    /// Milliseconds spent on the card before rating it; `None` when not known.
    pub taken_ms: Option<u32>,
}

/// A review in [`Store::histories`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HistoryRow {
    pub rating: Rating,
    /// Since the review before.
    pub elapsed: Elapsed,
    /// Whether it was the card's first review, not one partway through a history
    /// imported without its start.
    pub first: bool,
}

/// An entry to write to the review log.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LogEntry {
    Review(LoggedReview),
    /// The card was reset to new at this time (Unix seconds).
    Reset(i64),
}

/// Average milliseconds spent, from `Store::time_per_card`. `None` without timed reviews.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CardTime {
    /// On a new card the day it was first studied.
    pub new_ms: Option<f64>,
    /// On a card studied before, the day it came back.
    pub seen_ms: Option<f64>,
    /// On one review.
    pub review_ms: Option<f64>,
}

/// This device's own log, as it left it.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnLog {
    pub device: String,
    /// The number of its next event.
    pub next: u64,
    /// Its latest event's line; `None` before the first.
    pub last: Option<String>,
}

/// What appending to the device's log changed there.
#[derive(Debug)]
pub struct Appended {
    pub own: OwnLog,
    pub file: String,
    pub stamp: Stamp,
}

pub struct Store {
    conn: Connection,
}

/// Keeps the reviews of the cards in `:cards`, or every review when `:all` is set. The
/// array is bound as a pointer, which SQL reads as `NULL`, hence the separate flag.
const IN_CARDS: &str = "(:all OR card_id IN rarray(:cards))";

/// `:all` and `:cards` for `IN_CARDS`; `None` keeps every card.
fn card_list(cards: Option<&[String]>) -> (bool, Rc<Vec<Value>>) {
    let ids = cards.unwrap_or_default().iter().cloned().map(Value::from).collect();
    (cards.is_none(), Rc::new(ids))
}

impl Store {
    /// Open the cache at `path`, empty if it's new or of another version.
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        Self::init(Connection::open(path)?)
    }

    #[cfg(test)]
    fn open_in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        // `rarray(?)`, for queries limited to some cards.
        rusqlite::vtab::array::load_module(&conn)?;
        let tx = conn.unchecked_transaction()?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version != VERSION {
            tx.execute_batch(TABLES)?;
            tx.execute_batch("CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL); DELETE FROM meta WHERE key = 'rules';")?;
            tx.pragma_update(None, "user_version", VERSION)?;
        }
        tx.commit()?;
        Ok(Store { conn })
    }

    /// The log files the cache was built from; it's out of date once they differ.
    pub fn files(&self) -> rusqlite::Result<BTreeMap<String, Stamp>> {
        self.conn
            .prepare("SELECT path, size, modified FROM log_file")?
            .query_map([], |r| Ok((r.get(0)?, Stamp { size: r.get(1)?, modified: r.get(2)? })))?
            .collect()
    }

    fn meta(&self, key: &str) -> rusqlite::Result<Option<String>> {
        self.conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()
    }

    /// The scheduling rules the cache was built with, as `rebuild` was given them.
    pub fn rules(&self) -> rusqlite::Result<Option<String>> {
        self.meta("rules")
    }

    /// Counts the cache's changes, to notice those another process made.
    pub fn revision(&self) -> rusqlite::Result<i64> {
        Ok(self.meta("revision")?.and_then(|v| v.parse().ok()).unwrap_or(0))
    }

    /// Lines of the logs that couldn't be read and the like, as `rebuild` was given them.
    pub fn warnings(&self) -> rusqlite::Result<Option<String>> {
        self.meta("warnings")
    }

    /// This device's log; `None` until it has a name.
    pub fn own_log(&self) -> rusqlite::Result<Option<OwnLog>> {
        let Some(device) = self.meta("device")? else { return Ok(None) };
        let next = self.meta("next")?.and_then(|v| v.parse().ok()).unwrap_or(0);
        Ok(Some(OwnLog { device, next, last: self.meta("last")? }))
    }

    /// Replace everything with `histories`, read from `files`.
    pub fn rebuild(
        &mut self,
        histories: &BTreeMap<String, History>,
        files: &BTreeMap<String, Stamp>,
        own: &OwnLog,
        rules: &str,
        warnings: &str,
    ) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        for table in ["card_state", "review_log", "card_head", "log_file"] {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        for (card_id, history) in histories {
            for (event, entry) in &history.entries {
                match entry {
                    LogEntry::Review(review) => insert_review(&tx, event, card_id, review)?,
                    LogEntry::Reset(at) => insert_reset(&tx, event, card_id, *at)?,
                }
            }
            put_state(&tx, card_id, history.state.as_ref())?;
            put_heads(&tx, card_id, &history.heads)?;
        }
        for (path, stamp) in files {
            put_file(&tx, path, stamp)?;
        }
        put_own(&tx, own)?;
        put_meta(&tx, "rules", rules)?;
        put_meta(&tx, "warnings", warnings)?;
        bump_revision(&tx)?;
        tx.commit()
    }

    /// Keep what appending changed in the device's log, before a `rebuild` takes in the
    /// events themselves.
    pub fn note_appended(&mut self, appended: &Appended) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        put_own(&tx, &appended.own)?;
        tx.commit()
    }

    /// The latest events of a card, none if it has no history.
    pub fn heads(&self, card_id: &str) -> rusqlite::Result<Vec<EventId>> {
        let mut stmt = self.conn.prepare_cached("SELECT event FROM card_head WHERE card_id = ?1 ORDER BY event")?;
        let events = stmt.query_map([card_id], |r| r.get::<_, String>(0))?;
        events.map(|e| e.map(|e| e.try_into().expect("only ids are kept"))).collect()
    }

    /// Those of `ids` that have history.
    pub fn with_history(&self, ids: &[&str]) -> rusqlite::Result<HashSet<String>> {
        let ids = Rc::new(ids.iter().map(|id| Value::from(id.to_string())).collect::<Vec<_>>());
        self.conn
            .prepare("SELECT DISTINCT card_id FROM card_head WHERE card_id IN rarray(?1)")?
            .query_map([ids], |r| r.get(0))?
            .collect()
    }

    /// The events of every review and reset.
    pub fn logged_events(&self) -> rusqlite::Result<Vec<String>> {
        self.conn.prepare("SELECT event FROM review_log")?.query_map([], |r| r.get(0))?.collect()
    }

    pub fn states(&self) -> rusqlite::Result<HashMap<String, CardState>> {
        let mut stmt = self.conn.prepare(
            "SELECT card_id, stability, difficulty, stability_fast, due, last_review, reps, lapses, interval_secs
             FROM card_state",
        )?;
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                CardState {
                    memory: Memory {
                        stability: r.get(1)?,
                        difficulty: r.get(2)?,
                        stability_fast: r.get(3)?,
                    },
                    due: r.get(4)?,
                    last_review: r.get(5)?,
                    reps: r.get(6)?,
                    lapses: r.get(7)?,
                    interval_secs: r.get(8)?,
                },
            ))
        })?
        .collect()
    }

    /// A card's review log, oldest first. Resets are skipped.
    pub fn reviews(&self, card_id: &str) -> rusqlite::Result<Vec<LoggedReview>> {
        let mut stmt = self.conn.prepare(
            "SELECT reviewed_at, rating, elapsed_days, stability, difficulty, interval_secs, was_new, review_state, taken_ms,
               stability_fast
             FROM review_log WHERE card_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([card_id], |r| {
            let Some(rating) = Rating::from_number(r.get(1)?) else { return Ok(None) };
            Ok(Some(LoggedReview {
                reviewed_at: r.get(0)?,
                rating,
                elapsed_days: r.get(2)?,
                memory: Memory {
                    stability: r.get(3)?,
                    difficulty: r.get(4)?,
                    stability_fast: r.get(9)?,
                },
                interval_secs: r.get(5)?,
                was_new: r.get(6)?,
                state: r.get::<_, Option<i64>>(7)?.and_then(ReviewState::from_number),
                taken_ms: r.get(8)?,
            }))
        })?;
        rows.filter_map(Result::transpose).collect()
    }

    /// Every card's reviews since it was last reset to new, oldest first, by card id;
    /// cards with none are left out.
    pub fn histories(&self) -> rusqlite::Result<Vec<(String, Vec<HistoryRow>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT card_id, rating, elapsed_days, was_new, review_state, reviewed_at
             FROM review_log ORDER BY card_id, id",
        )?;
        let mut rows = stmt.query([])?;
        let mut cards: Vec<(String, Vec<HistoryRow>)> = Vec::new();
        // When the review before was, on the same card.
        let mut prev_at = 0;
        while let Some(r) = rows.next()? {
            let card_id: String = r.get(0)?;
            let reviewed_at: i64 = r.get(5)?;
            if cards.last().is_none_or(|(id, _)| *id != card_id) {
                cards.push((card_id, Vec::new()));
                prev_at = reviewed_at;
            }
            let secs = reviewed_at - std::mem::replace(&mut prev_at, reviewed_at);
            let history = &mut cards.last_mut().expect("just pushed").1;
            let Some(rating) = Rating::from_number(r.get(1)?) else {
                // A reset.
                history.clear();
                continue;
            };
            let state = r.get::<_, Option<i64>>(4)?.and_then(ReviewState::from_number);
            history.push(HistoryRow {
                rating,
                elapsed: Elapsed {
                    days: r.get::<_, f64>(2)?.round().max(0.0) as u32,
                    secs: if history.is_empty() { 0 } else { secs },
                },
                // Before the state was logged, the first review of a new card.
                first: state.map_or(r.get(3)?, |s| s == ReviewState::New),
            });
        }
        cards.retain(|(_, h)| !h.is_empty());
        Ok(cards)
    }

    /// Stage of the card's latest review; `None` if it has none or it predates the
    /// `review_state` column.
    pub fn last_review_state(&self, card_id: &str) -> rusqlite::Result<Option<ReviewState>> {
        let state: Option<Option<i64>> = self
            .conn
            .query_row(
                "SELECT review_state FROM review_log WHERE card_id = ?1 AND rating > 0
                 ORDER BY id DESC LIMIT 1",
                [card_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(state.flatten().and_then(ReviewState::from_number))
    }

    /// Add a review this device just logged: its card's latest event, leaving it in `state`.
    pub fn record_review(
        &mut self,
        event: &EventId,
        card_id: &str,
        review: &LoggedReview,
        state: &CardState,
        appended: &Appended,
    ) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        insert_review(&tx, event, card_id, review)?;
        put_state(&tx, card_id, Some(state))?;
        put_heads(&tx, card_id, std::slice::from_ref(event))?;
        put_appended(&tx, appended)?;
        tx.commit()
    }

    /// Take out the review logged as `event`, its card's latest, putting back the state
    /// and heads the card had before it.
    pub fn undo_review(
        &mut self,
        event: &EventId,
        card_id: &str,
        state: Option<&CardState>,
        heads: &[EventId],
        appended: &Appended,
    ) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM review_log WHERE event = ?1", [event.to_string()])?;
        put_state(&tx, card_id, state)?;
        put_heads(&tx, card_id, heads)?;
        put_appended(&tx, appended)?;
        tx.commit()
    }

    /// How many reviews each of `ids` has, resets left out; ids without any are left out.
    pub fn review_counts(&self, ids: &[String]) -> rusqlite::Result<HashMap<String, u32>> {
        let ids = Rc::new(ids.iter().cloned().map(Value::from).collect::<Vec<_>>());
        self.conn
            .prepare("SELECT card_id, COUNT(*) FROM review_log WHERE rating > 0 AND card_id IN rarray(?1) GROUP BY card_id")?
            .query_map([ids], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// Number of new cards first reviewed at or after `since`.
    pub fn new_cards_since(&self, since: i64, cards: Option<&[String]>) -> rusqlite::Result<u32> {
        let (all, ids) = card_list(cards);
        self.conn.query_row(
            &format!("SELECT COUNT(*) FROM review_log WHERE was_new AND reviewed_at >= :since AND {IN_CARDS}"),
            named_params! { ":since": since, ":all": all, ":cards": ids },
            |r| r.get(0),
        )
    }

    /// Ids of the new cards first reviewed at or after `since`.
    pub fn new_card_ids_since(&self, since: i64) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT card_id FROM review_log WHERE was_new AND reviewed_at >= ?1")?;
        let ids = stmt.query_map([since], |r| r.get(0))?;
        ids.collect()
    }

    /// How often each rating was given: on a card's first review, Again to Easy, and on
    /// remembered reviews of cards due after a day or more, Hard to Easy.
    pub fn rating_counts(&self) -> rusqlite::Result<([u32; 4], [u32; 3])> {
        let mut stmt = self.conn.prepare(
            "SELECT was_new, rating, COUNT(*) FROM review_log
             WHERE rating > 0 AND (was_new OR (review_state = ?1 AND rating > 1))
             GROUP BY was_new, rating",
        )?;
        let (mut first, mut passed) = ([0; 4], [0; 3]);
        let rows = stmt.query_map([ReviewState::Review as i64], |r| {
            Ok((r.get::<_, bool>(0)?, r.get::<_, i64>(1)?, r.get::<_, u32>(2)?))
        })?;
        for row in rows {
            match row? {
                (true, rating @ 1..=4, n) => first[rating as usize - 1] += n,
                (false, rating @ 2..=4, n) => passed[rating as usize - 2] += n,
                _ => {}
            }
        }
        Ok((first, passed))
    }

    /// Reviews per day at or after `since`, where day `n` starts at `n * 86400 - shift`
    /// seconds: `(day, count, milliseconds spent)`, counting only the reviews timed.
    /// Days without reviews are absent.
    pub fn reviews_per_day(
        &self,
        since: i64,
        shift: i64,
        cards: Option<&[String]>,
    ) -> rusqlite::Result<Vec<(i64, u32, i64)>> {
        let (all, ids) = card_list(cards);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT (reviewed_at + :shift) / 86400 AS day, COUNT(*), COALESCE(SUM(taken_ms), 0) FROM review_log
             WHERE rating > 0 AND reviewed_at >= :since AND {IN_CARDS} GROUP BY day ORDER BY day"
        ))?;
        stmt.query_map(named_params! { ":since": since, ":shift": shift, ":all": all, ":cards": ids }, |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect()
    }

    /// Milliseconds spent on reviews at or after `since`, counting only the reviews timed.
    pub fn time_since(&self, since: i64, cards: Option<&[String]>) -> rusqlite::Result<i64> {
        let (all, ids) = card_list(cards);
        self.conn.query_row(
            &format!(
                "SELECT COALESCE(SUM(taken_ms), 0) FROM review_log
                 WHERE rating > 0 AND reviewed_at >= :since AND {IN_CARDS}"
            ),
            named_params! { ":since": since, ":all": all, ":cards": ids },
            |r| r.get(0),
        )
    }

    /// Average time spent on a card on a day it was studied, at or after `since`, with
    /// days as in `reviews_per_day`: all of that day's reviews of it, such as again
    /// after forgetting it. Only timed reviews count.
    pub fn time_per_card(&self, since: i64, shift: i64, cards: Option<&[String]>) -> rusqlite::Result<CardTime> {
        let (all, ids) = card_list(cards);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT new, AVG(ms), SUM(ms), SUM(reviews) FROM
               (SELECT MAX(was_new) AS new, SUM(taken_ms) AS ms, COUNT(*) AS reviews FROM review_log
                WHERE rating > 0 AND taken_ms IS NOT NULL AND reviewed_at >= :since AND {IN_CARDS}
                GROUP BY card_id, (reviewed_at + :shift) / 86400)
             GROUP BY new"
        ))?;
        let mut time = CardTime::default();
        let (mut ms, mut reviews) = (0.0, 0.0);
        let rows = stmt.query_map(named_params! { ":since": since, ":shift": shift, ":all": all, ":cards": ids }, |r| {
            Ok((r.get::<_, bool>(0)?, r.get::<_, f64>(1)?, r.get::<_, f64>(2)?, r.get::<_, f64>(3)?))
        })?;
        for row in rows {
            let (new, average, total, count) = row?;
            *(if new { &mut time.new_ms } else { &mut time.seen_ms }) = Some(average);
            ms += total;
            reviews += count;
        }
        time.review_ms = (reviews > 0.0).then(|| ms / reviews);
        Ok(time)
    }

    /// Reviews of cards the review before scheduled a day or more ahead, at or after
    /// `since`, as Anki counts them: per study day (as in `reviews_per_day`) and by
    /// whether the card was mature, scheduled `mature_secs` or more ahead.
    /// `(day, mature, passed, failed)`, where failed is rated Again.
    pub fn recall_per_day(
        &self,
        since: i64,
        shift: i64,
        mature_secs: i64,
        cards: Option<&[String]>,
    ) -> rusqlite::Result<Vec<(i64, bool, u32, u32)>> {
        let (all, ids) = card_list(cards);
        // Only the cards reviewed since, but all their reviews, for the interval before.
        let mut stmt = self.conn.prepare(&format!(
            "SELECT (reviewed_at + :shift) / 86400 AS day, last_interval >= :mature AS mature,
                    SUM(rating > 1), SUM(rating = 1)
             FROM (SELECT reviewed_at, rating, was_new,
                          COALESCE(LAG(interval_secs) OVER (PARTITION BY card_id ORDER BY id),
                                   CAST(elapsed_days * 86400 AS INTEGER)) AS last_interval
                   FROM review_log
                   WHERE rating > 0 AND {IN_CARDS} AND card_id IN
                         (SELECT card_id FROM review_log WHERE reviewed_at >= :since AND rating > 0))
             WHERE NOT was_new AND last_interval >= 86400 AND reviewed_at >= :since
             GROUP BY day, mature ORDER BY day"
        ))?;
        stmt.query_map(
            named_params! { ":since": since, ":shift": shift, ":mature": mature_secs, ":all": all, ":cards": ids },
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?
        .collect()
    }

    /// Reviews of cards that came due after a day or more, at or after `since`: the
    /// ones the daily review limit counts. Not new cards, nor failed ones coming back.
    pub fn due_reviews_since(&self, since: i64) -> rusqlite::Result<u32> {
        self.conn.query_row(
            "SELECT COUNT(*) FROM review_log WHERE rating > 0 AND reviewed_at >= ?1 AND review_state = ?2",
            params![since, ReviewState::Review as i64],
            |r| r.get(0),
        )
    }

    pub fn reviews_since(&self, since: i64, cards: Option<&[String]>) -> rusqlite::Result<u32> {
        let (all, ids) = card_list(cards);
        self.conn.query_row(
            &format!("SELECT COUNT(*) FROM review_log WHERE rating > 0 AND reviewed_at >= :since AND {IN_CARDS}"),
            named_params! { ":since": since, ":all": all, ":cards": ids },
            |r| r.get(0),
        )
    }
}

fn insert_review(tx: &Transaction, event: &EventId, card_id: &str, r: &LoggedReview) -> rusqlite::Result<()> {
    tx.prepare_cached(
        "INSERT INTO review_log
           (event, card_id, reviewed_at, rating, elapsed_days, stability, difficulty, stability_fast, interval_secs, was_new,
            review_state, taken_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )?
    .execute(params![
        event.to_string(),
        card_id,
        r.reviewed_at,
        r.rating as i64,
        r.elapsed_days,
        r.memory.stability,
        r.memory.difficulty,
        r.memory.stability_fast,
        r.interval_secs,
        r.was_new,
        r.state.map(|s| s as i64),
        r.taken_ms,
    ])?;
    Ok(())
}

fn insert_reset(tx: &Transaction, event: &EventId, card_id: &str, at: i64) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO review_log
           (event, card_id, reviewed_at, rating, elapsed_days, stability, difficulty, stability_fast, interval_secs, was_new)
         VALUES (?1, ?2, ?3, 0, 0, 0, 0, 0, 0, 0)",
        params![event.to_string(), card_id, at],
    )?;
    Ok(())
}

/// Set a card's state, or make it new.
fn put_state(tx: &Transaction, card_id: &str, state: Option<&CardState>) -> rusqlite::Result<()> {
    let Some(state) = state else {
        tx.execute("DELETE FROM card_state WHERE card_id = ?1", [card_id])?;
        return Ok(());
    };
    tx.prepare_cached(
        "INSERT OR REPLACE INTO card_state
           (card_id, stability, difficulty, stability_fast, due, last_review, reps, lapses, interval_secs)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?
    .execute(params![
        card_id,
        state.memory.stability,
        state.memory.difficulty,
        state.memory.stability_fast,
        state.due,
        state.last_review,
        state.reps,
        state.lapses,
        state.interval_secs,
    ])?;
    Ok(())
}

fn put_heads(tx: &Transaction, card_id: &str, heads: &[EventId]) -> rusqlite::Result<()> {
    tx.prepare_cached("DELETE FROM card_head WHERE card_id = ?1")?.execute([card_id])?;
    for event in heads {
        tx.prepare_cached("INSERT INTO card_head (card_id, event) VALUES (?1, ?2)")?.execute([card_id, &event.to_string()])?;
    }
    Ok(())
}

fn put_file(tx: &Transaction, path: &str, stamp: &Stamp) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO log_file (path, size, modified) VALUES (?1, ?2, ?3)",
        params![path, stamp.size, stamp.modified],
    )?;
    Ok(())
}

fn put_meta(tx: &Transaction, key: &str, value: &str) -> rusqlite::Result<()> {
    tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", [key, value])?;
    Ok(())
}

fn put_own(tx: &Transaction, own: &OwnLog) -> rusqlite::Result<()> {
    put_meta(tx, "device", &own.device)?;
    put_meta(tx, "next", &own.next.to_string())?;
    match &own.last {
        Some(line) => put_meta(tx, "last", line),
        None => tx.execute("DELETE FROM meta WHERE key = 'last'", []).map(|_| ()),
    }
}

fn put_appended(tx: &Transaction, appended: &Appended) -> rusqlite::Result<()> {
    put_own(tx, &appended.own)?;
    put_file(tx, &appended.file, &appended.stamp)?;
    bump_revision(tx)
}

fn bump_revision(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO meta (key, value) VALUES ('revision', '1')
         ON CONFLICT (key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT)",
        [],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn appended() -> Appended {
        Appended {
            own: OwnLog { device: "mac".into(), next: 1, last: None },
            file: "reviews/mac/1970-01.jsonl".into(),
            stamp: Stamp { size: 1, modified: 1 },
        }
    }

    /// Record a review that leaves an interval of `interval_secs`.
    #[allow(clippy::too_many_arguments)]
    fn study(
        store: &mut Store,
        card: &str,
        at: i64,
        rating: Rating,
        elapsed_days: f64,
        stage: ReviewState,
        taken_ms: Option<u32>,
        prev: Option<CardState>,
        interval_secs: i64,
    ) -> (CardState, EventId) {
        let memory = Memory { stability: 2.0, difficulty: 5.0, stability_fast: 1.5 };
        let review = LoggedReview {
            reviewed_at: at,
            rating,
            elapsed_days,
            memory,
            interval_secs,
            was_new: prev.is_none(),
            state: Some(stage),
            taken_ms,
        };
        let state = CardState {
            memory,
            due: at + interval_secs,
            last_review: at,
            reps: prev.map_or(0, |p| p.reps) + 1,
            lapses: 0,
            interval_secs,
        };
        let event = EventId { device: "mac".into(), n: at as u64 };
        store.record_review(&event, card, &review, &state, &appended()).unwrap();
        (state, event)
    }

    #[test]
    fn record_and_reload() {
        let mut store = Store::open_in_memory().unwrap();
        let (s1, _) = study(&mut store, "abc", 1000, Rating::Good, 0.0, ReviewState::New, Some(4000), None, 86_400);
        assert_eq!((s1.reps, s1.lapses, s1.due), (1, 0, 87_400));

        let (s2, _) = study(&mut store, "abc", 90_000, Rating::Again, 1.0, ReviewState::Review, Some(2500), Some(s1), 86_400);
        assert_eq!(s2.reps, 2);
        assert_eq!(store.states().unwrap()["abc"], s2);
        assert_eq!(store.states().unwrap().len(), 1);
        assert_eq!(store.new_cards_since(0, None).unwrap(), 1);
        assert_eq!(store.reviews_since(0, None).unwrap(), 2);
        assert_eq!(store.reviews_since(5000, None).unwrap(), 1);
        let log = store.reviews("abc").unwrap();
        assert_eq!(log.iter().map(|r| r.rating).collect::<Vec<_>>(), [Rating::Good, Rating::Again]);
        assert!(log[0].was_new && !log[1].was_new);
        assert_eq!(log.iter().map(|r| r.state).collect::<Vec<_>>(), [Some(ReviewState::New), Some(ReviewState::Review)]);
        assert_eq!(store.last_review_state("abc").unwrap(), Some(ReviewState::Review));
        assert_eq!(store.last_review_state("other").unwrap(), None);
        assert!(store.reviews("other").unwrap().is_empty());
    }

    #[test]
    fn review_time() {
        let mut store = Store::open_in_memory().unwrap();
        // A new card, failed and passed on day 0; a seen one on day 1; one not timed.
        let (a, _) = study(&mut store, "a", 1000, Rating::Again, 0.0, ReviewState::New, Some(4000), None, 600);
        study(&mut store, "a", 1600, Rating::Good, 0.0, ReviewState::Learning, Some(2000), Some(a), 600);
        study(&mut store, "b", 90_000, Rating::Good, 1.0, ReviewState::Review, Some(3000), Some(a), 600);
        study(&mut store, "c", 90_100, Rating::Good, 0.0, ReviewState::New, None, None, 600);

        assert_eq!(store.reviews("a").unwrap().iter().map(|r| r.taken_ms).collect::<Vec<_>>(), [Some(4000), Some(2000)]);
        assert_eq!(store.reviews_per_day(0, 0, None).unwrap(), [(0, 2, 6000), (1, 2, 3000)]);
        assert_eq!(store.time_since(86_400, None).unwrap(), 3000);
        assert_eq!(store.time_since(0, Some(&["a".into()])).unwrap(), 6000);
        let time = store.time_per_card(0, 0, None).unwrap();
        assert_eq!(time, CardTime { new_ms: Some(6000.0), seen_ms: Some(3000.0), review_ms: Some(3000.0) });
        assert_eq!(store.time_per_card(86_400, 0, Some(&["c".into()])).unwrap(), CardTime::default());
    }

    #[test]
    fn undo_reviews() {
        let mut store = Store::open_in_memory().unwrap();
        let (s1, r1) = study(&mut store, "abc", 1000, Rating::Good, 0.0, ReviewState::New, None, None, 86_400);
        let (_, r2) = study(&mut store, "abc", 90_000, Rating::Again, 1.0, ReviewState::Review, None, Some(s1), 600);
        assert_eq!(store.heads("abc").unwrap(), std::slice::from_ref(&r2));

        let revision = store.revision().unwrap();
        store.undo_review(&r2, "abc", Some(&s1), std::slice::from_ref(&r1), &appended()).unwrap();
        assert_eq!(store.revision().unwrap(), revision + 1);
        assert_eq!(store.states().unwrap()["abc"], s1);
        assert_eq!(store.reviews_since(0, None).unwrap(), 1);
        assert_eq!(store.last_review_state("abc").unwrap(), Some(ReviewState::New));
        assert_eq!(store.heads("abc").unwrap(), std::slice::from_ref(&r1));

        store.undo_review(&r1, "abc", None, &[], &appended()).unwrap();
        assert!(store.states().unwrap().is_empty());
        assert!(store.reviews("abc").unwrap().is_empty());
        assert!(store.with_history(&["abc"]).unwrap().is_empty());
    }

    #[test]
    fn resets_are_logged_but_not_counted() {
        let mut store = Store::open_in_memory().unwrap();
        let review = LoggedReview {
            reviewed_at: 1000,
            rating: Rating::Good,
            elapsed_days: 0.0,
            memory: Memory { stability: 2.0, difficulty: 5.0, stability_fast: 1.5 },
            interval_secs: 86_400,
            was_new: true,
            state: Some(ReviewState::New),
            taken_ms: Some(1500),
        };
        let relearned = LoggedReview { reviewed_at: 3000, ..review };
        let state = CardState { memory: review.memory, due: 89_400, last_review: 3000, reps: 1, lapses: 0, interval_secs: 86_400 };
        let entries = vec![LogEntry::Review(review), LogEntry::Reset(2000), LogEntry::Review(relearned)];
        let event = |n| EventId { device: "mac".into(), n };
        let history = History {
            entries: entries.into_iter().enumerate().map(|(n, e)| (event(n as u64), e)).collect(),
            state: Some(state),
            heads: vec![event(2)],
        };
        let files = BTreeMap::from([(appended().file, appended().stamp)]);
        store.rebuild(&BTreeMap::from([("abc".into(), history)]), &files, &appended().own, "rules", "[]").unwrap();
        assert_eq!((store.files().unwrap(), store.own_log().unwrap()), (files, Some(appended().own)));
        assert_eq!((store.rules().unwrap().as_deref(), store.states().unwrap()["abc"]), (Some("rules"), state));

        let rows: i64 = store.conn.query_row("SELECT COUNT(*) FROM review_log", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 3);
        assert_eq!(store.reviews("abc").unwrap(), [review, relearned]);
        assert_eq!(store.reviews_since(0, None).unwrap(), 2);
        assert_eq!(store.new_cards_since(0, None).unwrap(), 2);
        assert_eq!(store.reviews_per_day(0, 0, None).unwrap(), [(0, 2, 3000)]);
        assert_eq!(store.last_review_state("abc").unwrap(), Some(ReviewState::New));
    }

    #[test]
    fn histories_count_days_and_seconds() {
        let mut store = Store::open_in_memory().unwrap();
        let (s1, _) = study(&mut store, "a", 1000, Rating::Again, 0.0, ReviewState::New, None, None, 600);
        let (s2, _) = study(&mut store, "a", 1600, Rating::Good, 0.0, ReviewState::Learning, None, Some(s1), 600);
        study(&mut store, "a", 200_000, Rating::Good, 2.0, ReviewState::Review, None, Some(s2), 600);
        study(&mut store, "b", 5000, Rating::Good, 0.0, ReviewState::New, None, None, 600);
        let histories = store.histories().unwrap();
        let elapsed = |card: usize| histories[card].1.iter().map(|r| (r.elapsed.days, r.elapsed.secs)).collect::<Vec<_>>();
        assert_eq!(elapsed(0), [(0, 0), (0, 600), (2, 198_400)]);
        assert_eq!(elapsed(1), [(0, 0)]);
    }
}
