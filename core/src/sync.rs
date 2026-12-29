//! Keeping reviews: what a device does goes to its own log in the collection, and the
//! cache of all the logs, in `store.rs`, follows. `docs/sync.md` describes the design.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};

use crate::log::{self, Event, EventId, Kind, REVIEWS_DIR, ReadError, Stamp, Writer};
use crate::old_database::imported;
use crate::store::{Appended, CardState, LogEntry, OwnLog, Store};
use crate::{AmgiError, CollectionWarning, DAY_SECS, Inner, Result, parser, unix_now};

impl From<ReadError> for AmgiError {
    fn from(e: ReadError) -> Self {
        match e {
            ReadError::Io(e) => e.into(),
            ReadError::Newer => AmgiError::Reviews { message: e.to_string() },
        }
    }
}

/// This device's folder for the cache of the collection at `root`, made if needed. It
/// goes by the collection's path, so a copy of a collection has a cache, and with it a
/// log, of its own. `data` is where amgi keeps its own data, `data_folder()` unless the
/// app chose another.
pub fn cache_folder(data: &Path, root: &Path) -> Result<PathBuf> {
    let path = fs::canonicalize(root)?;
    let name = format!("{:016x}", parser::stable_hash(&[&cache_key(&path)]));
    let folder = data.join("collections").join(name);
    fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// What names the collection at the canonical `path` for its cache.
#[cfg(not(target_os = "ios"))]
fn cache_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// On iOS the app's own container, and so a collection kept in it, may be at another
/// path after an update, so such a collection goes by its path within the container.
/// Elsewhere, as in the iCloud container, the path is kept.
#[cfg(target_os = "ios")]
fn cache_key(path: &Path) -> String {
    let home = std::env::var_os("HOME").and_then(|home| fs::canonicalize(home).ok());
    match home.as_deref().and_then(|home| path.strip_prefix(home).ok()) {
        Some(inside) => format!("~/{}", inside.to_string_lossy()),
        None => path.to_string_lossy().into_owned(),
    }
}

/// Where amgi keeps its own data on this device. On iOS `HOME` is the app's container,
/// so this is inside its sandbox.
#[cfg(not(test))]
pub fn data_folder() -> Result<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = || var("HOME").ok_or_else(|| AmgiError::Io { message: "HOME isn't set".into() });
    if cfg!(target_vendor = "apple") {
        Ok(home()?.join("Library/Application Support/io.github.alisheryeginbay.amgi"))
    } else {
        Ok(var("XDG_DATA_HOME").map_or_else(|| home().map(|h| h.join(".local/share")), Ok)?.join("amgi"))
    }
}

/// Tests keep theirs with their collections, away from the real ones.
#[cfg(test)]
pub fn data_folder() -> Result<PathBuf> {
    Ok(std::env::temp_dir().join(format!("amgi-test-data-{}", std::process::id())))
}

/// Files in the collection at `root` that iCloud hasn't downloaded yet, by the paths
/// they will have, such as `reviews/mac-7f3a9c/2027-01.jsonl`. iCloud leaves a
/// placeholder, `.2027-01.jsonl.icloud`, in a file's place until it arrives. An app
/// should open or reload the collection once none are left under `reviews/`, or cards
/// studied elsewhere would look new. Hidden folders, such as `.git`, aren't looked in.
#[uniffi::export]
pub fn icloud_placeholders(root: String) -> Result<Vec<String>> {
    fn walk(root: &Path, dir: &Path, found: &mut Vec<String>) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type()?.is_dir() {
                if !name.starts_with('.') {
                    walk(root, &entry.path(), found)?;
                }
            } else if let Some(original) = name.strip_prefix('.').and_then(|n| n.strip_suffix(".icloud"))
                && !original.is_empty()
            {
                found.push(crate::relative(root, &dir.join(original)));
            }
        }
        Ok(())
    }
    let root = PathBuf::from(root);
    let mut found = Vec::new();
    walk(&root, &root, &mut found)?;
    found.sort();
    Ok(found)
}

/// Held while reading the logs into the cache or writing to them, so that the app and
/// the command, which share both, take turns. Let go when dropped; taking it twice
/// waits forever.
pub struct Lock(#[allow(dead_code)] File);

impl Lock {
    pub fn take(cache: &Path) -> Result<Lock> {
        let file = File::options().write(true).create(true).truncate(false).open(cache.join("lock"))?;
        file.lock()?;
        Ok(Lock(file))
    }
}

/// A name for this device's log that no folder has yet: its kind and some random digits,
/// as the computer's own name may be private and collections published.
fn new_device(root: &Path) -> String {
    let kind = match std::env::consts::OS {
        "macos" => "mac",
        "ios" => "iphone",
        other => other,
    };
    loop {
        let random = std::hash::RandomState::new().build_hasher().finish() >> 40;
        let name = format!("{kind}-{random:06x}");
        if !root.join(REVIEWS_DIR).join(&name).exists() {
            return name;
        }
    }
}

impl Inner {
    /// Bring the cache and `states` in line with the logs, whoever wrote to them, and
    /// with the scheduling rules in use. The logs stay as they are until the lock
    /// returned is dropped.
    pub(crate) fn catch_up(&mut self) -> Result<Lock> {
        let lock = Lock::take(&self.cache)?;
        let files = log::files(&self.root)?;
        if self.store.files()? != files || self.store.rules()? != Some(self.rules()) {
            self.rebuild(files)?;
        } else if self.revision != Some(self.store.revision()?) {
            self.follow_store()?;
        }
        Ok(lock)
    }

    /// What schedules depend on besides the logs.
    fn rules(&self) -> String {
        let parameters: Vec<String> = self.scheduler.parameters().iter().map(|p| p.to_bits().to_string()).collect();
        let retention = self.scheduler.desired_retention.to_bits();
        format!("{:016x}", parser::stable_hash(&[&parameters.join(","), &retention.to_string(), &self.rollover_secs.to_string()]))
    }

    /// Work everything out again from the log `files`. The caller holds the lock.
    fn rebuild(&mut self, files: BTreeMap<String, Stamp>) -> Result<()> {
        let logs = log::read(&self.root, files.keys())?;
        let histories = log::replay(&logs.events, &self.scheduler, self.rollover_secs)?;

        let gone = self
            .store
            .logged_events()?
            .into_iter()
            .filter(|id| EventId::try_from(id.clone()).is_ok_and(|id| !logs.events.contains_key(&id)))
            .count();
        if gone > 0 {
            let reviews = if gone == 1 { "1 review is".to_string() } else { format!("{gone} reviews are") };
            let message = format!("{reviews} no longer in the review logs, which were deleted or replaced on disk.");
            self.store_notice = Some(CollectionWarning { path: REVIEWS_DIR.into(), line: 0, message });
        }

        // The log must end as this device left it. Otherwise, as after a restore, or
        // with this cache copied to another computer, going on could number two events
        // the same, so it starts a log under another name.
        let last_line = |device: &str| {
            let own = |n| EventId { device: device.to_string(), n };
            logs.events.range(own(0)..=own(u64::MAX)).next_back().map(|(_, e)| e.line())
        };
        let own = match self.store.own_log()? {
            Some(own) if last_line(&own.device) == own.last => own,
            _ => OwnLog { device: new_device(&self.root), next: 0, last: None },
        };

        let mut warnings: Vec<(String, u32, String)> = logs.warnings.into_iter().map(|w| (w.path, w.line, w.message)).collect();
        let tomorrow = self.clock.unwrap_or_else(unix_now).max(unix_now()) + DAY_SECS;
        let mut ahead: Vec<&str> = logs.events.values().filter(|e| e.at > tomorrow).map(|e| e.id.device.as_str()).collect();
        ahead.dedup();
        warnings.extend(ahead.into_iter().map(|device| {
            let message = "this log has reviews from the future: the clock of the device that wrote it was wrong".to_string();
            (format!("{REVIEWS_DIR}/{device}"), 0, message)
        }));
        let warnings = serde_json::to_string(&warnings).expect("strings and numbers");
        self.store.rebuild(&histories, &files, &own, &self.rules(), &warnings)?;
        self.follow_store()
    }

    /// Read what's kept in memory from the cache again.
    fn follow_store(&mut self) -> Result<()> {
        self.states = self.store.states()?;
        let warnings: Vec<(String, u32, String)> =
            self.store.warnings()?.and_then(|w| serde_json::from_str(&w).ok()).unwrap_or_default();
        self.log_warnings =
            warnings.into_iter().map(|(path, line, message)| CollectionWarning { path, line, message }).collect();
        self.revision = Some(self.store.revision()?);
        // Other events may have come in since, so what these had before no longer holds.
        for answered in &mut self.answered {
            answered.before = None;
        }
        Ok(())
    }

    /// Append to this device's log. The caller holds the lock, and tells the cache.
    pub(crate) fn log_events(&mut self, now: i64, events: Vec<(i64, Kind)>) -> Result<(Vec<Event>, Appended)> {
        let own = self.own_log()?;
        let mut writer = Writer::new(&self.root, &own.device, own.next);
        let file = writer.file(now);
        let events = writer.append(now, events)?;
        let last = events.last().map(Event::line).or(own.last);
        let own = OwnLog { device: own.device, next: own.next + events.len() as u64, last };
        Ok((events, Appended { own, stamp: log::stamp(&file)?, file: crate::relative(&self.root, &file) }))
    }

    fn own_log(&self) -> Result<OwnLog> {
        self.store.own_log()?.ok_or_else(|| AmgiError::Database { message: "the review cache isn't ready".into() })
    }

    /// Log events that the cache takes in by being built again. The caller holds the lock.
    fn append_and_rebuild(&mut self, now: i64, events: Vec<(i64, Kind)>) -> Result<()> {
        let (_, appended) = self.log_events(now, events)?;
        self.store.note_appended(&appended)?;
        self.rebuild(log::files(&self.root)?)
    }

    /// Take back the review `event`, whose card had `before` it that state and those
    /// heads, if that still holds. The caller holds the lock.
    pub(crate) fn log_undo(&mut self, event: &EventId, card_id: &str, before: Option<&Before>, now: i64) -> Result<()> {
        let undo = vec![(now, Kind::Undo { event: event.clone() })];
        let Some(before) = before else { return self.append_and_rebuild(now, undo) };
        let (_, appended) = self.log_events(now, undo)?;
        // Now it's logged, a cache that missed it is built again.
        if self.store.undo_review(event, card_id, before.state.as_ref(), &before.heads, &appended).is_ok() {
            self.revision = self.store.revision().ok();
        }
        match before.state {
            Some(state) => self.states.insert(card_id.to_string(), state),
            None => self.states.remove(card_id),
        };
        Ok(())
    }

    /// Move each card's history from its first id to its second, for cards whose id
    /// changed.
    pub(crate) fn move_history(&mut self, moves: &[(String, String)]) -> Result<()> {
        let olds: Vec<&str> = moves.iter().map(|(old, _)| old.as_str()).collect();
        if moves.is_empty() || self.store.with_history(&olds)?.is_empty() {
            return Ok(());
        }
        let _lock = self.catch_up()?;
        let now = self.clock.unwrap_or_else(unix_now);
        let mut events = Vec::new();
        for (old, new) in moves {
            let after = self.store.heads(old)?;
            if !after.is_empty() {
                events.push((now, Kind::Move { card: old.clone(), after, to: new.clone() }));
            }
        }
        if events.is_empty() {
            return Ok(());
        }
        self.append_and_rebuild(now, events)
    }

    /// Log histories from another app, each with the state it leaves its card in, for
    /// the cards not studied here. Returns how many that was.
    pub(crate) fn import_histories(&mut self, histories: &[(String, Vec<LogEntry>, CardState)]) -> Result<u32> {
        let _lock = self.catch_up()?;
        let own = self.own_log()?;
        let writer = Writer::new(&self.root, &own.device, own.next);
        let (mut events, mut count) = (Vec::new(), 0);
        for (card, entries, state) in histories.iter().filter(|(card, ..)| !self.states.contains_key(card)) {
            events.extend(imported(card, self.store.heads(card)?, entries, Some(state), |i| writer.id(i), events.len()));
            count += 1;
        }
        if count > 0 {
            self.append_and_rebuild(self.clock.unwrap_or_else(unix_now), events)?;
        }
        Ok(count)
    }
}

/// A card as it was before an answer.
pub struct Before {
    pub state: Option<CardState>,
    pub heads: Vec<EventId>,
}

/// Open the cache in `folder`, starting over if the file is damaged: it's only a cache.
pub fn open_cache(folder: &Path) -> Result<Store> {
    let path = folder.join("cache.sqlite");
    match Store::open(&path) {
        Err(rusqlite::Error::SqliteFailure(e, _))
            if matches!(e.code, rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt) =>
        {
            fs::remove_file(&path)?;
            Ok(Store::open(&path)?)
        }
        opened => Ok(opened?),
    }
}

#[cfg(test)]
mod tests;
