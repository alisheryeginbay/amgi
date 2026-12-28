use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::scheduler::Scheduler;
use crate::store::{LogEntry, LoggedReview};
use crate::{CardCollection, DAY_SECS};

const T0: i64 = 1_798_448_400;
const HOUR: i64 = 3600;
const ROLLOVER: i64 = 4 * HOUR;

fn temp_dir() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("amgi-log-test-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn id(s: &str) -> EventId {
    s.to_string().try_into().unwrap()
}

fn ids(after: &[&str]) -> Vec<EventId> {
    after.iter().map(|s| id(s)).collect()
}

fn good(interval_days: i64) -> Review {
    Review { rating: Rating::Good, days: 0, stage: Some(ReviewState::Review), interval: interval_days * DAY_SECS, ms: None, tz: Some(0), imported: false }
}

fn review(card: &str, after: &[&str], review: Review) -> Kind {
    Kind::Review { card: card.into(), after: ids(after), review }
}

fn events(list: Vec<(&str, i64, Kind)>) -> BTreeMap<EventId, Event> {
    list.into_iter().map(|(i, at, kind)| (id(i), Event { id: id(i), at, kind })).collect()
}

fn histories(events: &BTreeMap<EventId, Event>) -> BTreeMap<String, History> {
    replay(events, &Scheduler::default(), ROLLOVER).unwrap()
}

/// The ids of a history's entries.
fn order(history: &History) -> Vec<String> {
    history.entries.iter().map(|(id, _)| id.to_string()).collect()
}

fn reviews(history: &History) -> Vec<LoggedReview> {
    history.entries.iter().filter_map(|(_, e)| if let LogEntry::Review(r) = e { Some(*r) } else { None }).collect()
}

fn every_kind() -> Vec<(i64, Kind)> {
    let full = Review { rating: Rating::Good, days: 4, stage: Some(ReviewState::Review), interval: 864_000, ms: Some(5200), tz: Some(18_000), imported: false };
    let bare = Review { stage: None, ms: None, tz: None, imported: true, ..full };
    vec![
        (T0, review("9f86d081884c7d65", &["mac-7f3a9c:12"], full)),
        (T0 + 1, review("9f86d081884c7d65", &[], bare)),
        (T0 + 5, Kind::Undo { event: id("mac-7f3a9c:1") }),
        (T0 + 6, Kind::Move { card: "a".into(), after: ids(&["mac-7f3a9c:2", "iphone-b2e410:7"]), to: "b".into() }),
        (T0 + 7, Kind::Reset { card: "b".into(), after: ids(&["mac-7f3a9c:4"]) }),
        (T0 + 8, Kind::Set { card: "b".into(), after: vec![], due: Some(T0), reps: None, lapses: Some(2) }),
    ]
}

#[test]
fn lines_are_as_documented() {
    let dir = temp_dir();
    Writer::new(&dir, "mac-7f3a9c", 41).append(T0, every_kind()).unwrap();
    let text = fs::read_to_string(dir.join("reviews/mac-7f3a9c/2026-12.jsonl")).unwrap();
    assert_eq!(
        text.lines().take(4).collect::<Vec<_>>(),
        [
            r#"{"amgi-log":1}"#,
            r#"{"n":41,"at":1798448400,"t":"review","card":"9f86d081884c7d65","after":["mac-7f3a9c:12"],"rating":3,"days":4,"stage":2,"interval":864000,"ms":5200,"tz":18000}"#,
            r#"{"n":42,"at":1798448401,"t":"review","card":"9f86d081884c7d65","after":[],"rating":3,"days":4,"interval":864000,"imported":true}"#,
            r#"{"n":43,"at":1798448405,"t":"undo","event":"mac-7f3a9c:1"}"#,
        ]
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn events_read_back_from_monthly_files() {
    let dir = temp_dir();
    let mut mac = Writer::new(&dir, "mac-7f3a9c", 0);
    let mut written = mac.append(T0, every_kind()).unwrap();
    written.extend(mac.append(T0 + 60, every_kind()).unwrap());
    // 2027-01-01T00:00:00Z.
    written.extend(mac.append(1_798_761_600, every_kind()).unwrap());
    written.extend(Writer::new(&dir, "iphone-b2e410", 0).append(T0, every_kind()).unwrap());
    let folder = dir.join("reviews/mac-7f3a9c");
    assert!(folder.join("2027-01.jsonl").is_file());
    // A conflict copy, and files that aren't logs.
    fs::copy(folder.join("2026-12.jsonl"), folder.join("2026-12 2.jsonl")).unwrap();
    fs::write(folder.join(".hidden.jsonl"), "no").unwrap();
    fs::write(dir.join("reviews/README.md"), "no").unwrap();

    let logs = read(&dir).unwrap();
    assert!(logs.warnings.is_empty(), "{:?}", logs.warnings);
    assert_eq!(logs.events, written.into_iter().map(|e| (e.id.clone(), e)).collect());
    fs::remove_dir_all(&dir).unwrap();
    assert!(read(&dir).unwrap().events.is_empty());
}

#[test]
fn a_log_cut_anywhere_loses_only_its_last_line() {
    let dir = temp_dir();
    let path = dir.join("reviews/mac/2026-12.jsonl");
    let first = Writer::new(&dir, "mac", 0).append(T0, every_kind()).unwrap();
    let whole = fs::read(&path).unwrap();
    let last_line = whole_lines(&whole[..whole.len() - 1]);
    for cut in (0..=14).chain(last_line..whole.len()) {
        fs::write(&path, &whole[..cut]).unwrap();
        let logs = read(&dir).unwrap();
        assert!(logs.warnings.is_empty());
        let kept = if cut < last_line { 0 } else { first.len() - 1 };
        assert_eq!(logs.events.len(), kept, "cut at {cut}");
        // Writing goes on as if the half line had never been.
        Writer::new(&dir, "mac", kept as u64).append(T0, vec![(T0, first[0].kind.clone())]).unwrap();
        let logs = read(&dir).unwrap();
        assert!(logs.warnings.is_empty(), "cut at {cut}: {:?}", logs.warnings);
        assert_eq!(logs.events.len(), kept + 1);
        assert!(fs::read_to_string(&path).unwrap().starts_with("{\"amgi-log\":1}\n"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn damaged_lines_are_reported_and_newer_logs_refused() {
    let dir = temp_dir();
    let folder = dir.join("reviews/mac");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("2026-12.jsonl");
    let undo = r#"{"n":1,"at":5,"t":"undo","event":"mac:0"}"#;
    fs::write(&file, format!("{{\"amgi-log\":1}}\nnonsense\n\n{undo}\n{{\"n\":2,\"at\":5,\"t\":\"dance\"}}\n")).unwrap();
    let logs = read(&dir).unwrap();
    assert_eq!(logs.events.len(), 1);
    assert_eq!(logs.warnings.iter().map(|w| (w.path.as_str(), w.line)).collect::<Vec<_>>(), [
        ("reviews/mac/2026-12.jsonl", 2),
        ("reviews/mac/2026-12.jsonl", 5),
    ]);

    // Two events under one number: the same one is kept whichever file has it.
    let other = undo.replace("mac:0", "mac:9");
    let mut kept = Vec::new();
    for (a, b) in [(undo, &*other), (&*other, undo)] {
        fs::write(&file, format!("{a}\n")).unwrap();
        fs::write(folder.join("copy.jsonl"), format!("{b}\n")).unwrap();
        let logs = read(&dir).unwrap();
        assert_eq!((logs.events.len(), logs.warnings.len()), (1, 1));
        kept.push(logs.events);
    }
    assert_eq!(kept[0], kept[1]);

    fs::write(&file, "{\"amgi-log\":2}\n").unwrap();
    assert!(matches!(read(&dir), Err(ReadError::Newer)));
    fs::remove_dir_all(dir).unwrap();
}

/// The design's example: a card reviewed on both devices while offline.
#[test]
fn a_review_that_missed_another_is_scheduled_again() {
    let mut all = events(vec![
        ("mac:0", T0, review("c", &[], Review { stage: Some(ReviewState::New), ..good(10) })),
        ("mac:1", T0 + 10 * DAY_SECS, review("c", &["mac:0"], Review { days: 10, ..good(24) })),
        ("phone:0", T0 + 10 * DAY_SECS + 3 * HOUR, review("c", &["mac:0"], Review { days: 10, ..good(25) })),
    ]);
    let c = &histories(&all)["c"];
    assert_eq!(order(c), ["mac:0", "mac:1", "phone:0"]);
    let [_, mac, phone] = reviews(c)[..] else { panic!() };
    assert_eq!((mac.interval_secs, mac.elapsed_days), (24 * DAY_SECS, 10.0));
    assert_eq!((phone.elapsed_days, phone.state), (0.0, Some(ReviewState::Relearning)));
    let anew = Scheduler::default()
        .schedule(Some(mac.memory), crate::scheduler::Elapsed { days: 0, secs: 3 * HOUR }, Rating::Good)
        .unwrap();
    assert_eq!((phone.interval_secs, phone.memory), (anew.interval_secs, anew.memory));
    assert_eq!(c.state.unwrap().reps, 3);
    // Neither knew of the other, so the next review names both.
    assert_eq!(c.heads, ids(&["mac:1", "phone:0"]));

    // The next review, on a device with both, is as it was logged.
    let at = T0 + 40 * DAY_SECS;
    all.extend(events(vec![("mac:2", at, review("c", &["phone:0", "mac:1"], Review { days: 30, ..good(77) }))]));
    assert_eq!(histories(&all)["c"].state.unwrap().due, at + 77 * DAY_SECS);
}

#[test]
fn undone_reviews_are_gone() {
    let mut all = events(vec![
        ("mac:0", T0, review("c", &[], good(10))),
        ("mac:1", T0 + DAY_SECS, review("c", &["mac:0"], good(20))),
    ]);
    let before = histories(&events(vec![("mac:0", T0, review("c", &[], good(10)))]));
    all.extend(events(vec![("mac:2", T0 + DAY_SECS + 5, Kind::Undo { event: id("mac:1") })]));
    assert_eq!(histories(&all), before);

    // One given instead follows the review before, and is as logged.
    all.extend(events(vec![("mac:3", T0 + DAY_SECS + 9, review("c", &["mac:0"], Review { days: 1, ..good(33) }))]));
    let c = &histories(&all)["c"];
    assert_eq!(order(c), ["mac:0", "mac:3"]);
    assert_eq!(c.state.unwrap().interval_secs, 33 * DAY_SECS);

    // One that followed the review since undone is scheduled again.
    all.extend(events(vec![("phone:0", T0 + 2 * DAY_SECS, review("c", &["mac:1"], good(999)))]));
    let c = &histories(&all)["c"];
    assert_eq!(order(c), ["mac:0", "mac:3", "phone:0"]);
    assert_ne!(c.state.unwrap().interval_secs, 999 * DAY_SECS);

    // Taking back a card's only review makes it new again.
    let only = events(vec![("mac:0", T0, review("c", &[], good(10))), ("mac:1", T0, Kind::Undo { event: id("mac:0") })]);
    assert!(histories(&only).is_empty());
}

#[test]
fn history_follows_a_card_whose_text_changes() {
    let step = |after: &[&str], to: &str, card: &str| Kind::Move { card: card.into(), after: ids(after), to: to.into() };
    let mut all = events(vec![
        ("mac:0", T0, review("old", &[], good(10))),
        ("mac:1", T0 + 10, step(&["mac:0"], "new", "old")),
        // On a phone without the edit.
        ("phone:0", T0 + DAY_SECS, review("old", &["mac:0"], Review { days: 1, ..good(12) })),
    ]);
    let now = histories(&all);
    assert_eq!(now.keys().collect::<Vec<_>>(), ["new"]);
    assert_eq!(order(&now["new"]), ["mac:0", "phone:0"]);
    // It knew every review there was; a move doesn't change the schedule.
    assert_eq!(now["new"].state.unwrap().interval_secs, 12 * DAY_SECS);
    assert_eq!(now["new"].heads, ids(&["mac:1", "phone:0"]));

    // A new card with the old text is its own.
    all.extend(events(vec![("mac:2", T0 + 2 * DAY_SECS, review("old", &[], good(3)))]));
    let now = histories(&all);
    assert_eq!((order(&now["old"]), order(&now["new"])), (vec!["mac:2".into()], vec!["mac:0".into(), "phone:0".into()]));

    // Changing the text back takes the history back, joining that card's.
    all.extend(events(vec![("mac:3", T0 + 3 * DAY_SECS, step(&["mac:1", "phone:0"], "old", "new"))]));
    let now = histories(&all);
    assert_eq!(now.keys().collect::<Vec<_>>(), ["old"]);
    assert_eq!(order(&now["old"]), ["mac:0", "phone:0", "mac:2"]);
}

#[test]
fn a_new_card_first_studied_on_two_devices_is_one_card() {
    let new = Review { stage: Some(ReviewState::New), ..good(5) };
    let c = &histories(&events(vec![("mac:0", T0 + HOUR, review("c", &[], new)), ("phone:0", T0, review("c", &[], new))]))["c"];
    assert_eq!(order(c), ["phone:0", "mac:0"]);
    let r = reviews(c);
    assert_eq!((r[0].was_new, r[1].was_new, r[1].state), (true, false, Some(ReviewState::Learning)));
}

#[test]
fn a_history_imported_twice_counts_once() {
    let old = |rating| Review { rating, imported: true, tz: None, ..good(9) };
    let import = |device: &str| {
        let e = |n: u64| format!("{device}:{n}");
        [
            (e(0), T0, review("c", &[], old(Rating::Good))),
            (e(1), T0 + DAY_SECS, Kind::Reset { card: "c".into(), after: ids(&[&e(0)]) }),
            (e(2), T0 + 2 * DAY_SECS, review("c", &[&e(1)], old(Rating::Again))),
            (e(3), T0 + 2 * DAY_SECS, Kind::Set { card: "c".into(), after: ids(&[&e(2)]), due: Some(T0 + 99 * DAY_SECS), reps: Some(8), lapses: Some(3) }),
        ]
    };
    let (mac, phone) = (import("mac"), import("phone"));
    let as_events = |list: &[(String, i64, Kind)]| events(list.iter().map(|(i, at, k)| (i.as_str(), *at, k.clone())).collect());
    let once = histories(&as_events(&mac));
    let twice = histories(&as_events(&[mac, phone].concat()));
    assert_eq!(once["c"].entries, twice["c"].entries);
    assert_eq!(once["c"].state, twice["c"].state);
    let state = once["c"].state.unwrap();
    assert_eq!((state.due, state.reps, state.lapses, state.interval_secs), (T0 + 99 * DAY_SECS, 8, 3, 9 * DAY_SECS));
    assert!(matches!(once["c"].entries[1].1, LogEntry::Reset(_)));
}

#[test]
fn a_clock_set_back_keeps_a_devices_order() {
    let c = &histories(&events(vec![
        ("mac:0", T0, review("c", &[], good(10))),
        ("mac:1", T0 - 5 * DAY_SECS, review("c", &["mac:0"], good(20))),
    ]))["c"];
    assert_eq!(order(c), ["mac:0", "mac:1"]);
    assert_eq!(c.state.unwrap().interval_secs, 20 * DAY_SECS);

    // Events each after the other, as only a damaged log has, still all count.
    let c = &histories(&events(vec![
        ("mac:0", T0, review("c", &["mac:1"], good(10))),
        ("mac:1", T0 + 1, review("c", &["mac:0"], good(20))),
    ]))["c"];
    assert_eq!(order(c), ["mac:0", "mac:1"]);
}

/// Pseudo-random numbers, the same on every run.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % n
    }

    fn rating(&mut self) -> Rating {
        Rating::ALL[self.below(4) as usize]
    }
}

/// On one device, a log gives exactly what the database has now.
#[test]
fn one_device_schedules_as_the_database_does() {
    for seed in 0..12 {
        let mut random = Random(seed);
        let dir = temp_dir();
        fs::create_dir_all(dir.join("cards")).unwrap();
        fs::write(dir.join("cards/a.md"), "Q: one\nA: 1\n\nQ: two\nA: 2\n\nQ: three\nA: 3\n").unwrap();
        let c = CardCollection::open(dir.to_string_lossy().into_owned()).unwrap();
        let tz = 5 * 3600;
        c.set_utc_offset(tz);
        let cards: Vec<String> = c.lock().cards.iter().map(|c| c.parsed.id.clone()).collect();
        let mut writer = Writer::new(&dir, "mac", 0);
        let mut answered = Vec::new();
        let mut now = T0;
        for _ in 0..40 {
            now += [60, 700, 5 * HOUR, DAY_SECS, 9 * DAY_SECS][random.below(5) as usize];
            let mut inner = c.lock();
            if random.below(5) == 0 {
                inner.undo_answer(now).unwrap();
                if let Some(event) = answered.pop() {
                    writer.append(now, vec![(now, Kind::Undo { event })]).unwrap();
                }
                continue;
            }
            let card = cards[random.below(3) as usize].clone();
            let after = histories(&read(&dir).unwrap().events).remove(&card).unwrap_or_default().heads;
            inner.answer(&card, random.rating(), Some(1000), now).unwrap();
            let r = *inner.store.reviews(&card).unwrap().last().unwrap();
            let review = Review { rating: r.rating, days: r.elapsed_days as u32, stage: r.state, interval: r.interval_secs, ms: r.taken_ms, tz: Some(tz), imported: false };
            answered.push(writer.append(now, vec![(now, Kind::Review { card, after, review })]).unwrap().remove(0).id);
        }
        let inner = c.lock();
        let from_log = replay(&read(&dir).unwrap().events, &inner.scheduler, inner.rollover_secs).unwrap();
        assert_eq!(from_log.len(), inner.states.len());
        for (card, history) in &from_log {
            assert_eq!(history.state.as_ref(), inner.states.get(card), "seed {seed}");
            assert_eq!(reviews(history), inner.store.reviews(card).unwrap(), "seed {seed}");
        }
        drop(inner);
        fs::remove_dir_all(dir).unwrap();
    }
}

/// A device in [`devices_agree_however_logs_arrive`]: what it has seen and its own log.
struct Device {
    name: &'static str,
    clock: i64,
    seen: BTreeMap<EventId, Event>,
    n: u64,
    /// The latest answer, to take back.
    last: Option<EventId>,
}

impl Device {
    fn log(&mut self, at: i64, kind: Kind) -> EventId {
        let id = EventId { device: self.name.into(), n: self.n };
        self.n += 1;
        self.seen.insert(id.clone(), Event { id: id.clone(), at, kind });
        id
    }
}

/// Devices study, undo and edit the same cards, now and then syncing part of each
/// other's logs, some with wrong clocks.
#[test]
fn devices_agree_however_logs_arrive() {
    // Two cards, each with a text it's changed to and back.
    const CARDS: [[&str; 2]; 2] = [["a", "a2"], ["b", "b2"]];
    let scheduler = Scheduler::default();
    for seed in 0..60 {
        let mut random = Random(seed);
        let mut devices: Vec<Device> = [("ipad", 0), ("mac", 0), ("phone", random.below(3) as i64 * -DAY_SECS)]
            .map(|(name, clock)| Device { name, clock, seen: BTreeMap::new(), n: 0, last: None })
            .into();
        let mut now = T0;
        for _ in 0..50 {
            now += [30, 900, 6 * HOUR, 2 * DAY_SECS][random.below(4) as usize];
            let d = random.below(3) as usize;
            if random.below(4) == 0 {
                // The start of another device's log, as it was synced then.
                let from = &devices[random.below(3) as usize];
                let upto = random.below(from.n + 1);
                let part: Vec<_> = from.seen.values().filter(|e| e.id.device == from.name && e.id.n < upto).cloned().collect();
                devices[d].seen.extend(part.into_iter().map(|e| (e.id.clone(), e)));
                continue;
            }
            let device = &mut devices[d];
            let at = now + device.clock;
            let known = replay(&device.seen, &scheduler, ROLLOVER).unwrap();
            let texts = CARDS[random.below(2) as usize];
            let (card, other) = if random.below(2) == 0 { (texts[0], texts[1]) } else { (texts[1], texts[0]) };
            let after = known.get(card).map(|h| h.heads.clone()).unwrap_or_default();
            match random.below(8) {
                0 => {
                    if let Some(event) = device.last.take() {
                        device.log(at, Kind::Undo { event });
                    }
                }
                1 if !after.is_empty() => {
                    device.log(at, Kind::Move { card: card.into(), after, to: other.into() });
                }
                _ => {
                    let interval = (1 + random.below(50) as i64) * DAY_SECS;
                    let review = Review { rating: random.rating(), interval, ..good(0) };
                    device.last = Some(device.log(at, Kind::Review { card: card.into(), after, review }));
                }
            }
        }

        let mut all = BTreeMap::new();
        devices.iter().for_each(|d| all.extend(d.seen.clone()));
        let merged = histories(&all);

        // Every review not taken back is in one history, after those it knew of.
        let undone: Vec<&EventId> = all.values().filter_map(|e| if let Kind::Undo { event } = &e.kind { Some(event) } else { None }).collect();
        let mut expected: Vec<&EventId> =
            all.values().filter(|e| matches!(e.kind, Kind::Review { .. }) && !undone.contains(&&e.id)).map(|e| &e.id).collect();
        let mut found: Vec<&EventId> = merged.values().flat_map(|h| h.entries.iter().map(|(id, _)| id)).collect();
        for history in merged.values() {
            let place = |id: &EventId| history.entries.iter().position(|(e, _)| e == id);
            for (i, (e, _)) in history.entries.iter().enumerate() {
                let Kind::Review { after, .. } = &all[e].kind else { panic!() };
                assert!(after.iter().filter_map(place).all(|p| p < i), "seed {seed}");
            }
            assert_eq!(history.state.is_some(), !history.entries.is_empty());
        }
        expected.sort();
        found.sort();
        assert_eq!(expected, found, "seed {seed}");

        // The files give the same, with each device's log in any order, cut into files
        // anywhere, and partly there twice.
        let dir = temp_dir();
        for d in &devices {
            let folder = dir.join(REVIEWS_DIR).join(d.name);
            fs::create_dir_all(&folder).unwrap();
            let mut own: Vec<&Event> = d.seen.values().filter(|e| e.id.device == d.name).collect();
            for i in (1..own.len()).rev() {
                own.swap(i, random.below(i as u64 + 1) as usize);
            }
            let cut = random.below(own.len() as u64 + 1) as usize;
            for (name, part) in [("1.jsonl", &own[..cut]), ("2.jsonl", &own[cut..]), ("1 copy.jsonl", &own[..cut / 2])] {
                fs::write(folder.join(name), part.iter().map(|e| e.line()).collect::<String>()).unwrap();
            }
        }
        let logs = read(&dir).unwrap();
        assert!(logs.warnings.is_empty());
        assert_eq!(histories(&logs.events), merged, "seed {seed}");
        fs::remove_dir_all(dir).unwrap();

        // A review by a device that has everything is as it logs it.
        for (card, history) in &merged {
            let mut next = all.clone();
            let at = now + 100 * DAY_SECS;
            let event = Event { id: id("mac:999"), at, kind: Kind::Review { card: card.clone(), after: history.heads.clone(), review: good(123) } };
            next.insert(event.id.clone(), event);
            let after = &histories(&next)[card];
            assert_eq!(after.state.unwrap().due, at + 123 * DAY_SECS, "seed {seed}");
            assert_eq!(after.heads, ids(&["mac:999"]));
            assert_eq!(after.entries[..history.entries.len()], history.entries);
        }
    }
}

/// `cargo test --release -p amgi-core -- --ignored --nocapture log_speed`
#[test]
#[ignore = "a measurement"]
fn log_speed() {
    let dir = temp_dir();
    let mut list = Vec::new();
    for i in 0..100_000u64 {
        let (card, round) = (i % 5000, i / 5000);
        let after = if round == 0 { vec![] } else { vec![EventId { device: "mac".into(), n: i - 5000 }] };
        let at = T0 + round as i64 * 10 * DAY_SECS + card as i64;
        list.push((at, Kind::Review { card: format!("{card:016x}"), after, review: Review { days: 10, ..good(10) } }));
    }
    Writer::new(&dir, "mac", 0).append(T0, list).unwrap();
    let start = std::time::Instant::now();
    let logs = read(&dir).unwrap();
    let read_in = start.elapsed();
    assert_eq!(histories(&logs.events).len(), 5000);
    println!("100,000 reviews of 5,000 cards: read in {read_in:?}, replayed in {:?}", start.elapsed() - read_in);
    fs::remove_dir_all(dir).unwrap();
}
