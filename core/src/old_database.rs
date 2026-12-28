//! The database that kept reviews before the logs did, `.amgi.sqlite` at the collection
//! root, and moving what's in it to a log. Only a copy is read; the file itself is left
//! as it is, under another name once everything in it is known to have come across.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};

use crate::log::{self, EventId, Kind, REVIEWS_DIR, Review, Writer};
use crate::scheduler::{Memory, Rating, ReviewState, Scheduler};
use crate::store::{CardState, LogEntry, LoggedReview};
use crate::{AmgiError, Result};

pub const DB_FILE: &str = ".amgi.sqlite";

/// Each version's changes to the one before.
const MIGRATIONS: &[&str] = &[r#"
CREATE TABLE card_state (
    card_id     TEXT PRIMARY KEY,
    stability   REAL NOT NULL,
    difficulty  REAL NOT NULL,
    due         INTEGER NOT NULL,
    last_review INTEGER NOT NULL,
    reps        INTEGER NOT NULL,
    lapses      INTEGER NOT NULL
);
CREATE TABLE review_log (
    id            INTEGER PRIMARY KEY,
    card_id       TEXT NOT NULL,
    reviewed_at   INTEGER NOT NULL,
    rating        INTEGER NOT NULL,
    elapsed_days  REAL NOT NULL,
    stability     REAL NOT NULL,
    difficulty    REAL NOT NULL,
    interval_secs INTEGER NOT NULL,
    was_new       INTEGER NOT NULL
);
CREATE INDEX review_log_card ON review_log (card_id, reviewed_at);
CREATE INDEX review_log_time ON review_log (reviewed_at);
"#, r#"
-- No longer used: tag icons and saved views went with the app's browse pane.
CREATE TABLE tag_icon (
    tag  TEXT PRIMARY KEY,
    icon TEXT NOT NULL
);
"#, r#"
-- No longer used: tag icons and saved views went with the app's browse pane.
CREATE TABLE saved_view (
    id    INTEGER PRIMARY KEY,
    name  TEXT NOT NULL,
    query TEXT NOT NULL,
    icon  TEXT
);
INSERT INTO saved_view (name, query, icon) VALUES ('Leeches', 'is:leech', '🐞');
"#, r#"
-- `ReviewState`: 0 New, 1 Learning, 2 Review, 3 Relearning; NULL for reviews logged
-- before this column. A row with rating 0 is a reset: the card became new again.
ALTER TABLE review_log ADD COLUMN review_state INTEGER;
"#, r#"
-- With the rating, counting reviews per day reads only the index.
DROP INDEX review_log_time;
CREATE INDEX review_log_time ON review_log (reviewed_at, rating);
"#, r#"
-- Cards imported from Anki were due at the start of Anki's day, often 2 am, which
-- falls in the previous amgi study day. Make them due whole days after their last
-- review, as amgi schedules: the same calendar day, at the time of that review.
-- Anki's days start on the quarter hour; amgi's own dues are whole days or ten
-- minutes after the review.
UPDATE card_state
SET due = last_review + (due - last_review + 86399) / 86400 * 86400
WHERE due - last_review > 900 AND (due - last_review) % 86400 != 0 AND due % 900 = 0;
"#, r#"
-- Scheduling settings that belong to the collection, such as `desired_retention`.
CREATE TABLE setting (
    key   TEXT PRIMARY KEY,
    value NOT NULL
);
"#, r#"
-- Milliseconds spent on the card before rating it; NULL when not known, as for
-- reviews logged before this column.
ALTER TABLE review_log ADD COLUMN taken_ms INTEGER;
"#, r#"
-- FSRS-7's stability of the part of a memory that fades fast; NULL for states worked
-- out by FSRS-6, whose memories have one stability.
ALTER TABLE card_state ADD COLUMN stability_fast REAL;
ALTER TABLE review_log ADD COLUMN stability_fast REAL;
"#];

/// Cards' reviews and resets, oldest first, and their state, by card id.
type Cards = BTreeMap<String, (Vec<LogEntry>, Option<CardState>)>;

pub struct OldDatabase {
    path: PathBuf,
    conn: Connection,
}

impl OldDatabase {
    /// The collection's old database, if it has one, brought up to its last version in a
    /// copy written to `scratch`.
    pub fn open(root: &Path, scratch: &Path) -> Result<Option<OldDatabase>> {
        let path = root.join(DB_FILE);
        if !path.is_file() {
            return Ok(None);
        }
        let copy = scratch.join("old.sqlite");
        remove_file_if_there(&copy)?;
        // SQLite makes the copy, so a write a crash cut short is undone first.
        Connection::open(&path)?.execute("VACUUM INTO ?1", [copy.to_string_lossy()])?;
        let conn = Connection::open(copy)?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > MIGRATIONS.len() as i64 {
            // It may keep something that would be left behind.
            return Err(AmgiError::Reviews {
                message: format!("{DB_FILE} was written by a newer version of Amgi, so it was left as it is: update Amgi to open this collection"),
            });
        }
        migrate(&conn)?;
        Ok(Some(OldDatabase { path, conn }))
    }

    /// A setting it kept from before `amgi.toml` did.
    pub fn setting(&self, key: &str) -> Result<Option<f64>> {
        Ok(self.conn.query_row("SELECT value FROM setting WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    fn cards(&self) -> Result<Cards> {
        let mut cards = Cards::new();
        let mut stmt = self.conn.prepare(
            "SELECT card_id, reviewed_at, rating, elapsed_days, stability, difficulty, COALESCE(stability_fast, stability),
                    interval_secs, was_new, review_state, taken_ms
             FROM review_log ORDER BY card_id, reviewed_at, id",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let reviewed_at = r.get(1)?;
            let entry = match Rating::from_number(r.get(2)?) {
                None => LogEntry::Reset(reviewed_at),
                Some(rating) => LogEntry::Review(LoggedReview {
                    reviewed_at,
                    rating,
                    elapsed_days: r.get(3)?,
                    memory: Memory { stability: r.get(4)?, difficulty: r.get(5)?, stability_fast: r.get(6)? },
                    interval_secs: r.get(7)?,
                    was_new: r.get(8)?,
                    state: r.get::<_, Option<i64>>(9)?.and_then(ReviewState::from_number),
                    taken_ms: r.get(10)?,
                }),
            };
            cards.entry(r.get(0)?).or_default().0.push(entry);
        }

        let mut stmt = self.conn.prepare(
            "SELECT card_id, stability, difficulty, COALESCE(stability_fast, stability), due, last_review, reps, lapses
             FROM card_state",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let (due, last_review): (i64, i64) = (r.get(4)?, r.get(5)?);
            let (entries, state) = cards.entry(r.get(0)?).or_default();
            // The interval the latest review gave, not always what's left until it's due.
            let latest = entries.iter().rev().find_map(|e| if let LogEntry::Review(r) = e { Some(r.interval_secs) } else { None });
            *state = Some(CardState {
                memory: Memory { stability: r.get(1)?, difficulty: r.get(2)?, stability_fast: r.get(3)? },
                due,
                last_review,
                reps: r.get(6)?,
                lapses: r.get(7)?,
                interval_secs: latest.unwrap_or(due - last_review),
            });
        }
        Ok(cards)
    }

    /// Move each card's history from its first id to its second, as opening the database
    /// did for cards whose id changed. A card with history under both keeps all its
    /// reviews and the state of the latest, where joining them in the logs would
    /// schedule it again.
    pub fn carry_over(&self, moves: &[(String, String)]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let last_review = |id: &str| -> rusqlite::Result<Option<i64>> {
            tx.query_row("SELECT last_review FROM card_state WHERE card_id = ?1", [id], |r| r.get(0)).optional()
        };
        for (old, new) in moves {
            tx.execute("UPDATE review_log SET card_id = ?2 WHERE card_id = ?1", [old, new])?;
            if let Some(old_last) = last_review(old)? {
                let replaced = if last_review(new)?.is_some_and(|new_last| new_last >= old_last) { old } else { new };
                tx.execute("DELETE FROM card_state WHERE card_id = ?1", [replaced])?;
                tx.execute("UPDATE card_state SET card_id = ?2 WHERE card_id = ?1", [old, new])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Move the reviews to a log of their own in the collection at `root`, then rename
    /// the database. Unless every card comes out of that log as it was, nothing in the
    /// collection changes and the error says which cards don't.
    pub fn move_to_log(self, root: &Path, scratch: &Path, scheduler: &Scheduler, rollover_secs: i64) -> Result<()> {
        let cards = self.cards()?;
        if !cards.is_empty() {
            // Named after what's in it, so two devices with the same database write the
            // same log.
            let device = format!("old-{:06x}", contents_hash(&cards) >> 40);
            let staging = scratch.join("moving");
            if staging.exists() {
                fs::remove_dir_all(&staging)?;
            }
            let mut writer = Writer::new(&staging, &device, 0);
            let mut events = Vec::new();
            for (card, (entries, state)) in &cards {
                events.extend(imported(card, Vec::new(), entries, state.as_ref(), |i| writer.id(i), events.len()));
            }
            let latest = events.iter().map(|(at, _)| *at).max().unwrap_or(0);
            let staged = writer.file(latest);
            writer.append(latest, events)?;

            // Read back as any device will.
            let files = log::files(&staging)?;
            let logs = log::read(&staging, files.keys())?;
            let histories = log::replay(&logs.events, scheduler, rollover_secs)?;
            let mut lost: Vec<String> =
                cards.iter().filter(|(card, before)| !same(before, histories.get(*card))).map(|(card, _)| card.clone()).collect();
            lost.extend(histories.keys().filter(|card| !cards.contains_key(*card)).cloned());
            lost.sort();
            lost.dedup();
            if !lost.is_empty() || !logs.warnings.is_empty() {
                let named = lost.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
                let more = if lost.len() > 5 { format!(" and {} more", lost.len() - 5) } else { String::new() };
                return Err(AmgiError::Reviews {
                    message: format!("{DB_FILE} couldn't be moved to review logs and was left as it is: these cards would change: {named}{more}"),
                });
            }

            // Under its name only once it's whole.
            let folder = root.join(REVIEWS_DIR).join(&device);
            fs::create_dir_all(&folder)?;
            let partial = folder.join(".partial");
            fs::copy(&staged, &partial)?;
            File::open(&partial)?.sync_all()?;
            fs::rename(&partial, folder.join(staged.file_name().expect("a file")))?;
            File::open(&folder)?.sync_all()?;
            fs::remove_dir_all(staging)?;
        }

        let OldDatabase { path, conn } = self;
        drop(conn);
        remove_file_if_there(&scratch.join("old.sqlite"))?;
        // One from an older amgi used since keeps the first.
        let kept = (1..)
            .map(|n| root.join(if n == 1 { format!("{DB_FILE}.migrated") } else { format!("{DB_FILE}.migrated-{n}") }))
            .find(|p| !p.exists())
            .expect("some name is free");
        fs::rename(path, kept)?;
        Ok(())
    }
}

fn remove_file_if_there(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Bring a database to its last version.
fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", i as i64 + 1)?;
        tx.commit()?;
    }
    Ok(())
}

/// Whether a card came across: every review, in order, and its schedule. Its memory is
/// left out, being worked out from the reviews with whatever parameters are in use.
fn same((entries, state): &(Vec<LogEntry>, Option<CardState>), after: Option<&log::History>) -> bool {
    let schedule = |s: &CardState| (s.due, s.last_review, s.reps, s.lapses, s.interval_secs);
    let review = |e: &LogEntry| match e {
        LogEntry::Review(r) => Some((r.reviewed_at, r.rating, r.elapsed_days.round().max(0.0) as u32, r.interval_secs, r.state, r.taken_ms)),
        LogEntry::Reset(_) => None,
    };
    let Some(after) = after else { return state.is_none() && entries.iter().all(|e| review(e).is_none()) };
    state.as_ref().map(schedule) == after.state.as_ref().map(schedule)
        && entries.iter().filter_map(review).eq(after.entries.iter().filter_map(|(_, e)| review(e)))
}

fn contents_hash(cards: &Cards) -> u64 {
    crate::parser::stable_hash(&cards.iter().map(|card| format!("{card:?}")).collect::<Vec<_>>().iter().map(String::as_str).collect::<Vec<_>>())
}

/// A card's history from elsewhere as events, with their times, each after the one
/// before and the first after `after`. `state` is how the card should come out, whatever
/// its reviews give. `id` gives the id of each event to be logged, of which `logged` are
/// spoken for.
pub fn imported(
    card: &str,
    mut after: Vec<EventId>,
    entries: &[LogEntry],
    state: Option<&CardState>,
    id: impl Fn(usize) -> EventId,
    logged: usize,
) -> Vec<(i64, Kind)> {
    let card = || card.to_string();
    let mut events: Vec<(i64, Kind)> = Vec::new();
    let mut follow = |events: &Vec<(i64, Kind)>| std::mem::replace(&mut after, vec![id(logged + events.len())]);
    // Its due date, reviews and lapses going by the entries; `None` while it's new.
    let mut gives: Option<(i64, u32, u32)> = None;
    let mut last = 0;
    for entry in entries {
        let after = follow(&events);
        match entry {
            LogEntry::Review(r) => {
                last = r.reviewed_at;
                let (_, reps, lapses) = gives.unwrap_or_default();
                let lapse = u32::from(gives.is_some() && r.rating == Rating::Again);
                gives = Some((last + r.interval_secs, reps + 1, lapses + lapse));
                let review = Review {
                    rating: r.rating,
                    days: r.elapsed_days.round().max(0.0) as u32,
                    stage: r.state,
                    interval: r.interval_secs,
                    ms: r.taken_ms,
                    tz: None,
                    imported: true,
                };
                events.push((last, Kind::Review { card: card(), after, review }));
            }
            LogEntry::Reset(at) => {
                last = *at;
                gives = None;
                events.push((last, Kind::Reset { card: card(), after }));
            }
        }
    }
    match (gives, state) {
        (Some((due, reps, lapses)), Some(s)) if (due, reps, lapses) != (s.due, s.reps, s.lapses) => {
            let after = follow(&events);
            let differs = |a, b| (a != b).then_some(b);
            events.push((last, Kind::Set {
                card: card(),
                after,
                due: (due != s.due).then_some(s.due),
                reps: differs(reps, s.reps),
                lapses: differs(lapses, s.lapses),
            }));
        }
        (Some(_), None) => {
            let after = follow(&events);
            events.push((last, Kind::Reset { card: card(), after }));
        }
        _ => {}
    }
    events
}

#[cfg(test)]
pub(crate) mod tests {
    use rusqlite::params;

    use super::*;

    /// A new old database at `path`.
    pub(crate) fn empty(path: &Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        migrate(&conn).unwrap();
        conn
    }

    #[test]
    fn older_reviews_have_no_state() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.execute(
            "INSERT INTO review_log
               (card_id, reviewed_at, rating, elapsed_days, stability, difficulty, interval_secs, was_new)
             VALUES ('abc', 1000, 3, 0, 2, 5, 86400, 1)",
            [],
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        migrate(&conn).unwrap();
        let cards = OldDatabase { path: PathBuf::new(), conn }.cards().unwrap();
        let LogEntry::Review(review) = cards["abc"].0[0] else { panic!() };
        // FSRS-6 left one stability.
        assert_eq!((review.state, review.memory), (None, Memory::new(2.0, 5.0)));
    }

    #[test]
    fn anki_due_dates_move_to_whole_days() {
        let conn = Connection::open_in_memory().unwrap();
        for sql in &MIGRATIONS[..5] {
            conn.execute_batch(sql).unwrap();
        }
        // Reviewed 2026-10-12 at 16:55 (UTC+5): imported due at the start of Anki's day on
        // the 22nd at 2 am, scheduled by amgi ten days on, and failed ten minutes ago.
        let last = 1_791_806_155;
        for (id, due) in [("anki", 1_792_616_400), ("amgi", last + 10 * 86_400), ("failed", last + 600)] {
            conn.execute(
                "INSERT INTO card_state VALUES (?1, 2, 5, ?2, ?3, 1, 0)",
                params![id, due, last],
            )
            .unwrap();
        }
        conn.pragma_update(None, "user_version", 5).unwrap();
        migrate(&conn).unwrap();
        let old = OldDatabase { path: PathBuf::new(), conn };
        let states: BTreeMap<_, _> = old.cards().unwrap().into_iter().map(|(id, (_, state))| (id, state.unwrap())).collect();
        assert_eq!(states["anki"].due, last + 10 * 86_400);
        assert_eq!(states["amgi"].due, last + 10 * 86_400);
        assert_eq!(states["failed"].due, last + 600);
    }
}
