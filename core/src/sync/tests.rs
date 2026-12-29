use std::sync::Arc;

use rusqlite::params;

use super::*;
use crate::log::tests::Random;
use crate::tests::collection;
use crate::{CardCollection, DB_FILE, HistoryEntry, Import, Rating, ReviewState, StudyScope, old_database};

const T0: i64 = 1_760_000_000;
const DECK: (&str, &str) = ("a.md", "Q: 1\nA: 1\n\nQ: 2\nA: 2\n\nQ: 3\nA: 3\n");

fn open(dir: &Path) -> Arc<CardCollection> {
    CardCollection::open(dir.to_string_lossy().into_owned()).unwrap()
}

fn ids(c: &CardCollection) -> Vec<String> {
    c.cards(StudyScope::All).into_iter().map(|c| c.id).collect()
}

fn answer(c: &CardCollection, card: &str, rating: Rating, at: i64) {
    c.lock().answer(card, rating, Some(1500), at).unwrap();
}

/// The devices with a log in the collection.
fn devices(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        fs::read_dir(dir.join(REVIEWS_DIR)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// Copy the logs in `from` to `to`, as syncing does.
fn sync(from: &Path, to: &Path) {
    for path in log::files(from).unwrap().into_keys() {
        fs::create_dir_all(to.join(&path).parent().unwrap()).unwrap();
        fs::copy(from.join(&path), to.join(&path)).unwrap();
    }
}

/// Everything the cache keeps about cards.
type Kept = (BTreeMap<String, String>, Vec<Vec<crate::store::LoggedReview>>, Vec<Vec<EventId>>);

fn kept(inner: &Inner) -> Kept {
    assert_eq!(inner.states, inner.store.states().unwrap());
    let cards: Vec<&String> = inner.cards.iter().map(|c| &c.parsed.id).collect();
    (
        inner.states.iter().map(|(id, s)| (id.clone(), format!("{s:?}"))).collect(),
        cards.iter().map(|id| inner.store.reviews(id).unwrap()).collect(),
        cards.iter().map(|id| inner.store.heads(id).unwrap()).collect(),
    )
}

/// A cache that followed answers one by one has just what the logs give from scratch.
#[test]
fn the_cache_is_what_the_logs_give() {
    for seed in 0..10 {
        let mut random = Random(seed);
        let (dir, c) = collection(&[DECK]);
        let cards = ids(&c);
        let mut now = T0;
        for _ in 0..30 {
            now += [60, 700, 20_000, DAY_SECS, 9 * DAY_SECS][random.below(5) as usize];
            if random.below(4) == 0 {
                c.lock().undo_answer(now).unwrap();
            } else {
                answer(&c, &cards[random.below(3) as usize], Rating::ALL[random.below(4) as usize], now);
            }
        }
        let followed = kept(&c.lock());
        let own = c.lock().store.own_log().unwrap().unwrap();
        assert_eq!(devices(&dir), [own.device]);
        let mut inner = c.lock();
        inner.rebuild(log::files(&dir).unwrap()).unwrap();
        assert_eq!(kept(&inner), followed, "seed {seed}");
        drop(inner);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn reviews_from_another_device_come_in() {
    let ((mac, a), (phone, b)) = (collection(&[DECK]), collection(&[DECK]));
    let cards = ids(&a);
    answer(&a, &cards[0], Rating::Good, T0);
    sync(&mac, &phone);
    b.reload().unwrap();
    assert_eq!(kept(&a.lock()), kept(&b.lock()));

    // Both study offline, one card on both.
    for (c, at) in [(&a, T0 + 5 * DAY_SECS), (&b, T0 + 5 * DAY_SECS + 3600)] {
        answer(c, &cards[0], Rating::Good, at);
    }
    answer(&a, &cards[1], Rating::Again, T0 + 5 * DAY_SECS + 10);
    answer(&b, &cards[2], Rating::Easy, T0 + 5 * DAY_SECS + 20);
    sync(&mac, &phone);
    sync(&phone, &mac);
    a.reload().unwrap();
    b.reload().unwrap();
    assert_eq!(kept(&a.lock()), kept(&b.lock()));
    assert_eq!(a.lock().states[&cards[0]].reps, 3);
    assert_eq!(devices(&mac), devices(&phone));
    assert_eq!(devices(&mac).len(), 2);
    assert!(a.warnings().is_empty(), "{:?}", a.warnings());

    // An answer from before they came in can still be taken back, on every device, and
    // that leaves the other's.
    assert!(a.can_undo_answer());
    for _ in 0..2 {
        a.lock().undo_answer(T0 + 6 * DAY_SECS).unwrap();
    }
    sync(&mac, &phone);
    b.reload().unwrap();
    assert_eq!(kept(&a.lock()), kept(&b.lock()));
    let state = b.lock().states[&cards[0]];
    assert_eq!((state.reps, state.last_review), (2, T0 + 5 * DAY_SECS + 3600));
    assert!(!b.lock().states.contains_key(&cards[1]));

    // Reviews come in before an answer too, without a reload.
    answer(&b, &cards[1], Rating::Good, T0 + 7 * DAY_SECS);
    sync(&phone, &mac);
    answer(&a, &cards[1], Rating::Good, T0 + 9 * DAY_SECS);
    assert_eq!(a.lock().states[&cards[1]].reps, 2);
    for dir in [mac, phone] {
        fs::remove_dir_all(dir).unwrap();
    }
}

/// The app and the command open the same collection at once.
#[test]
fn two_processes_share_one_log() {
    let (dir, app) = collection(&[DECK]);
    let command = open(&dir);
    let cards = ids(&app);
    answer(&app, &cards[0], Rating::Good, T0);
    answer(&command, &cards[0], Rating::Good, T0 + 3 * DAY_SECS);
    answer(&app, &cards[0], Rating::Good, T0 + 20 * DAY_SECS);
    assert_eq!(app.lock().states[&cards[0]].reps, 3);
    assert_eq!(devices(&dir).len(), 1);
    // Taking back the app's first answer leaves the command's.
    app.lock().undo_answer(T0 + 20 * DAY_SECS).unwrap();
    app.lock().undo_answer(T0 + 20 * DAY_SECS).unwrap();
    command.reload().unwrap();
    assert_eq!(kept(&app.lock()), kept(&command.lock()));
    assert_eq!(app.lock().states[&cards[0]].last_review, T0 + 3 * DAY_SECS);

    // At the same time, too.
    std::thread::scope(|s| {
        for (c, card) in [(&app, &cards[1]), (&command, &cards[2])] {
            s.spawn(move || (0..20).for_each(|i| answer(c, card, Rating::Good, T0 + (30 + i) * DAY_SECS)));
        }
    });
    app.reload().unwrap();
    command.reload().unwrap();
    assert_eq!(kept(&app.lock()), kept(&command.lock()));
    let reps = |card: &String| app.lock().states[card].reps;
    assert_eq!((reps(&cards[1]), reps(&cards[2])), (20, 20));
    assert_eq!(devices(&dir).len(), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_log_not_as_left_is_followed_by_another() {
    let (dir, c) = collection(&[DECK]);
    let cards = ids(&c);
    answer(&c, &cards[0], Rating::Good, T0);
    let first = devices(&dir);
    let file = dir.join(log::files(&dir).unwrap().into_keys().next().unwrap());
    let before = fs::read(&file).unwrap();
    answer(&c, &cards[1], Rating::Good, T0 + 60);
    // Restored from before the second review: the files are believed.
    fs::write(&file, before).unwrap();
    c.reload().unwrap();
    assert_eq!(c.lock().states.len(), 1);
    assert!(c.warnings()[0].message.contains("1 review is no longer"), "{:?}", c.warnings());
    answer(&c, &cards[2], Rating::Good, T0 + 120);
    assert_eq!(devices(&dir).len(), 2);
    assert!(devices(&dir).contains(&first[0]));

    // Without the cache, everything comes back from the logs, and studying goes on.
    let known = kept(&c.lock());
    let cache = c.lock().cache.clone();
    drop(c);
    fs::remove_dir_all(&cache).unwrap();
    let c = open(&dir);
    assert_eq!(kept(&c.lock()), known);
    assert!(c.warnings().is_empty());
    answer(&c, &cards[1], Rating::Good, T0 + 180);
    assert_eq!(devices(&dir).len(), 3);
    // Nor with a damaged one.
    drop(c);
    fs::write(cache.join("cache.sqlite"), "not a database, but as long as the header of one would be, and then some more of it").unwrap();
    assert_eq!(open(&dir).lock().states.len(), 3);

    // All the logs deleted.
    let c = open(&dir);
    fs::remove_dir_all(dir.join(REVIEWS_DIR)).unwrap();
    c.reload().unwrap();
    assert!(c.lock().states.is_empty());
    assert!(c.warnings()[0].message.contains("3 reviews are"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_copy_of_a_collection_logs_under_its_own_name() {
    let (dir, c) = collection(&[DECK]);
    let cards = ids(&c);
    answer(&c, &cards[0], Rating::Good, T0);
    let (copy, d) = collection(&[DECK]);
    sync(&dir, &copy);
    d.reload().unwrap();
    answer(&d, &cards[0], Rating::Good, T0 + 60);
    assert_eq!((devices(&dir).len(), devices(&copy).len()), (1, 2));
    for dir in [dir, copy] {
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn problems_in_logs_are_warnings() {
    let (dir, c) = collection(&[DECK]);
    let cards = ids(&c);
    let folder = dir.join("reviews/phone-000000");
    fs::create_dir_all(&folder).unwrap();
    let late = unix_now() + 30 * DAY_SECS;
    let review = format!(r#"{{"n":0,"at":{late},"t":"review","card":"{}","after":[],"rating":3,"days":0,"interval":86400}}"#, cards[0]);
    fs::write(folder.join("2030-01.jsonl"), format!("{{\"amgi-log\":1}}\nnonsense\n{review}\n")).unwrap();
    c.reload().unwrap();
    let warnings = |c: &CardCollection| c.warnings().into_iter().map(|w| (w.path, w.line)).collect::<Vec<_>>();
    let expected = [("reviews/phone-000000/2030-01.jsonl".to_string(), 2), ("reviews/phone-000000".to_string(), 0)];
    // They stay when the cache is opened again as it is.
    assert_eq!((warnings(&c), warnings(&open(&dir))), (expected.to_vec(), expected.to_vec()));
    assert_eq!(c.lock().states.len(), 1);

    fs::write(folder.join("2030-02.jsonl"), "{\"amgi-log\":2}\n").unwrap();
    assert!(c.reload().unwrap_err().to_string().contains("newer version"));
    assert!(CardCollection::open(dir.to_string_lossy().into_owned()).is_err());
    // Nothing is logged that the newer version may read differently.
    assert!(c.lock().answer(&cards[0], Rating::Good, None, T0).is_err());
    assert_eq!(devices(&dir), ["phone-000000"]);
    // Once it's gone, the cards are back.
    fs::remove_file(folder.join("2030-02.jsonl")).unwrap();
    c.reload().unwrap();
    assert_eq!(ids(&c).len(), 3);
    fs::remove_dir_all(dir).unwrap();
}

/// Write the reviews of `c` to an old database in `dir`, as amgi kept them there.
fn write_old_database(c: &CardCollection, dir: &Path) {
    let inner = c.lock();
    let conn = old_database::tests::empty(&dir.join(DB_FILE));
    for (card, s) in &inner.states {
        for r in inner.store.reviews(card).unwrap() {
            conn.execute(
                "INSERT INTO review_log (card_id, reviewed_at, rating, elapsed_days, stability, difficulty, interval_secs,
                   was_new, review_state, taken_ms, stability_fast) VALUES (?1, ?2, ?3, ?4, 1, 5, ?5, ?6, ?7, ?8, 1)",
                params![card, r.reviewed_at, r.rating as i64, r.elapsed_days, r.interval_secs, r.was_new, r.state.map(|s| s as i64), r.taken_ms],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO card_state VALUES (?1, 1, 5, ?2, ?3, ?4, ?5, 1)",
            params![card, s.due, s.last_review, s.reps, s.lapses],
        )
        .unwrap();
    }
}

#[test]
fn an_old_database_moves_to_a_log() {
    let (from, c) = collection(&[DECK]);
    let cards = ids(&c);
    let mut random = Random(1);
    for i in 0..40 {
        answer(&c, &cards[random.below(2) as usize], Rating::ALL[random.below(4) as usize], T0 + i * 100_000);
    }
    let (mac, phone) = (collection(&[DECK]).0, collection(&[DECK]).0);
    for dir in [&mac, &phone] {
        write_old_database(&c, dir);
        // Rescheduled in Anki, which only the state shows; with history from under
        // another id, whose reviews its state doesn't count; reset since; and the same
        // review twice.
        let conn = rusqlite::Connection::open(dir.join(DB_FILE)).unwrap();
        conn.execute_batch(&format!(
            "UPDATE card_state SET due = due + 777, reps = 5, lapses = 1 WHERE card_id = '{}';
             INSERT INTO review_log (card_id, reviewed_at, rating, elapsed_days, stability, difficulty, interval_secs, was_new)
             VALUES ('gone', 5, 3, 0, 1, 5, 86400, 1), ('gone', 9, 0, 0, 0, 0, 0, 0),
                    ('twice', 5, 1, 0, 1, 5, 600, 1), ('twice', 5, 1, 0, 1, 5, 600, 0);
             INSERT INTO card_state VALUES ('twice', 1, 5, 605, 5, 2, 1, NULL);",
            cards[0]
        ))
        .unwrap();
    }
    let a = open(&mac);
    let (before, after) = (c.lock(), a.lock());
    let (s, t) = (before.states[&cards[0]], after.states[&cards[0]]);
    assert_eq!((t.due, t.reps, t.lapses, t.last_review, t.interval_secs), (s.due + 777, 5, 1, s.last_review, s.interval_secs));
    // The same reviews with the same parameters give the same memory.
    assert_eq!(after.states[&cards[1]], before.states[&cards[1]]);
    assert_eq!(after.store.reviews(&cards[0]).unwrap(), before.store.reviews(&cards[0]).unwrap());
    assert_eq!((after.states["twice"].reps, after.states.contains_key("gone")), (2, false));
    drop((before, after));
    assert!(a.warnings().is_empty());
    assert!(!mac.join(DB_FILE).exists() && mac.join(".amgi.sqlite.migrated").exists());

    // The same database moved on another device is the same log.
    let b = open(&phone);
    assert_eq!(devices(&mac), devices(&phone));
    let log = |dir: &Path| fs::read(dir.join(log::files(dir).unwrap().into_keys().next().unwrap())).unwrap();
    assert_eq!(log(&mac), log(&phone));
    assert_eq!(kept(&a.lock()), kept(&b.lock()));

    // An old copy turning up again, or an older amgi's fresh one, only adds.
    let known = kept(&a.lock()).0;
    fs::copy(mac.join(".amgi.sqlite.migrated"), mac.join(DB_FILE)).unwrap();
    rusqlite::Connection::open(mac.join(DB_FILE)).unwrap().execute("DELETE FROM card_state WHERE card_id = 'twice'", []).unwrap();
    rusqlite::Connection::open(mac.join(DB_FILE)).unwrap().execute("DELETE FROM review_log WHERE card_id = 'twice'", []).unwrap();
    let a = open(&mac);
    assert_eq!(devices(&mac).len(), 2);
    assert_eq!(kept(&a.lock()).0, known);
    assert!(mac.join(".amgi.sqlite.migrated-2").exists());

    // Studying goes on from it.
    answer(&a, &cards[1], Rating::Good, T0 + 9_000_000);
    assert_eq!(devices(&mac).len(), 3);
    for dir in [from, mac, phone] {
        fs::remove_dir_all(dir).unwrap();
    }
}

/// History still under a card's id from before media links were resolved for ids joins
/// the card's as it used to, keeping the later due date.
#[test]
fn an_old_database_with_changed_ids_keeps_due_dates() {
    let (dir, c) = collection(&[("Places.md", "Q: Which city? ![](../media/eiffel.jpg)\nA: Paris\n")]);
    let (new, old) = {
        let card = &c.lock().cards[0].parsed;
        (card.id.clone(), card.old_id.clone().unwrap())
    };
    for (first, second) in [(&old, &new), (&new, &old)] {
        let conn = old_database::tests::empty(&dir.join(DB_FILE));
        for (card, at) in [(first, T0), (second, T0 + 9 * DAY_SECS)] {
            conn.execute(
                "INSERT INTO review_log (card_id, reviewed_at, rating, elapsed_days, stability, difficulty, interval_secs, was_new)
                 VALUES (?1, ?2, 3, 0, 1, 5, 1234567, 1)",
                params![card, at],
            )
            .unwrap();
            conn.execute("INSERT INTO card_state VALUES (?1, 1, 5, ?2 + 1234567, ?2, 1, 0, 1)", params![card, at]).unwrap();
        }
        drop(conn);
        fs::remove_dir_all(dir.join(REVIEWS_DIR)).unwrap();
        let c = open(&dir);
        let state = c.lock().states[&new];
        assert_eq!((state.due, state.reps), (T0 + 9 * DAY_SECS + 1_234_567, 1));
        assert_eq!(c.lock().store.reviews(&new).unwrap().len(), 2);
        assert_eq!(c.lock().states.len(), 1);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_database_that_wont_come_across_is_left_alone() {
    let (dir, c) = collection(&[DECK]);
    drop(c);
    fs::remove_dir_all(dir.join(REVIEWS_DIR)).unwrap();
    let conn = old_database::tests::empty(&dir.join(DB_FILE));
    // Studied, with no reviews to show for it.
    conn.execute("INSERT INTO card_state VALUES ('odd', 1, 5, 100, 50, 1, 0, 1)", []).unwrap();
    drop(conn);
    let before = fs::read(dir.join(DB_FILE)).unwrap();
    let error = CardCollection::open(dir.to_string_lossy().into_owned()).err().unwrap().to_string();
    assert!(error.contains("these cards would change: odd"), "{error}");
    assert_eq!(fs::read(dir.join(DB_FILE)).unwrap(), before);
    assert!(!dir.join(REVIEWS_DIR).exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_database_from_a_newer_version_is_left_alone() {
    let (dir, c) = collection(&[DECK]);
    drop(c);
    let conn = old_database::tests::empty(&dir.join(DB_FILE));
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    conn.pragma_update(None, "user_version", version + 1).unwrap();
    drop(conn);
    let error = CardCollection::open(dir.to_string_lossy().into_owned()).err().unwrap().to_string();
    assert!(error.contains("newer version"), "{error}");
    assert!(dir.join(DB_FILE).exists() && !dir.join(".amgi.sqlite.migrated").exists());
    fs::remove_dir_all(dir).unwrap();
}

/// The same package imported on two devices before they sync.
#[test]
fn an_import_on_two_devices_counts_once() {
    let import = || Import {
        decks: vec![],
        note_types: vec![],
        histories: vec![(
            "c".into(),
            vec![
                HistoryEntry::Review { time: T0, rating: Rating::Good, state: Some(ReviewState::Learning), interval_secs: Some(DAY_SECS), taken_ms: None },
                HistoryEntry::Review { time: T0 + DAY_SECS, rating: Rating::Again, state: None, interval_secs: Some(600), taken_ms: None },
                HistoryEntry::Reschedule { time: T0 + DAY_SECS, interval_secs: 9 * DAY_SECS },
            ],
        )],
    };
    let ((mac, a), (phone, b)) = (collection(&[DECK]), collection(&[DECK]));
    a.import(import()).unwrap();
    b.import(import()).unwrap();
    let state = a.lock().states["c"];
    assert_eq!((state.due, state.reps, state.lapses), (T0 + 10 * DAY_SECS, 2, 1));
    sync(&mac, &phone);
    b.reload().unwrap();
    assert_eq!(b.lock().states["c"], state);
    for dir in [mac, phone] {
        fs::remove_dir_all(dir).unwrap();
    }
}

/// An app can keep the cache where its sandbox lets it, and it's the same each time.
#[test]
fn a_cache_can_go_in_a_folder_of_the_apps() {
    let (dir, _) = collection(&[DECK]);
    let data = dir.join("app-data");
    let card = {
        let c = CardCollection::open_in(dir.to_string_lossy().into_owned(), data.to_string_lossy().into_owned()).unwrap();
        let card = ids(&c)[0].clone();
        answer(&c, &card, Rating::Good, T0);
        card
    };
    let caches: Vec<_> = fs::read_dir(data.join("collections")).unwrap().collect();
    assert_eq!(caches.len(), 1);
    let c = CardCollection::open_in(dir.to_string_lossy().into_owned(), data.to_string_lossy().into_owned()).unwrap();
    assert_eq!(c.lock().states[&card].reps, 1);
    assert_eq!(fs::read_dir(data.join("collections")).unwrap().count(), 1);
    assert_eq!(devices(&dir).len(), 1);
}

/// Files iCloud has yet to download are named by the paths they'll have.
#[test]
fn placeholders_name_the_files_to_come() {
    let (dir, _) = collection(&[DECK]);
    fs::create_dir_all(dir.join("reviews/phone-000001")).unwrap();
    fs::write(dir.join("reviews/phone-000001/.2027-01.jsonl.icloud"), "").unwrap();
    fs::write(dir.join("cards/.b.md.icloud"), "").unwrap();
    fs::create_dir_all(dir.join(".git")).unwrap();
    fs::write(dir.join(".git/.c.icloud"), "").unwrap();
    fs::write(dir.join("cards/.icloud"), "").unwrap();
    let found = icloud_placeholders(dir.to_string_lossy().into_owned()).unwrap();
    assert_eq!(found, ["cards/b.md", "reviews/phone-000001/2027-01.jsonl"]);
}
