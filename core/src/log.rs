//! The review logs: what happened to cards, one JSON object a line, in files that each
//! have one writer. A device appends to its own, `reviews/<device>/2026-12.jsonl`, so
//! file sync never has two versions of one to merge; [`replay`] merges their events.
//! `docs/sync.md` describes the whole design.
//! `store.rs` caches the result and `sync.rs` keeps it in step.

mod replay;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read as _, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{CollectionWarning, Rating, ReviewState, meta};

pub use replay::{History, replay};

/// Folder at the collection root that holds the logs, a folder for each device.
pub const REVIEWS_DIR: &str = "reviews";
/// The format's version, which each file's first line gives as `{"amgi-log":1}`.
const VERSION: u64 = 1;

/// An event's id: the device that logged it and its number there, as `mac-7f3a9c:41`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct EventId {
    pub device: String,
    pub n: u64,
}

impl fmt::Display for EventId {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}:{}", self.device, self.n)
    }
}

impl From<EventId> for String {
    fn from(id: EventId) -> String {
        id.to_string()
    }
}

impl TryFrom<String> for EventId {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.rsplit_once(':')
            .and_then(|(device, n)| Some(EventId { device: device.to_string(), n: n.parse().ok()? }))
            .ok_or_else(|| format!("`{s}` is not an event id"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub id: EventId,
    /// Unix seconds.
    pub at: i64,
    pub kind: Kind,
}

/// What happened. `after` holds the latest events of the card that the device knew of:
/// none for a new card, and more than one only after a merge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum Kind {
    Review {
        card: String,
        after: Vec<EventId>,
        #[serde(flatten)]
        review: Review,
    },
    /// A review was taken back.
    Undo { event: EventId },
    /// The card's id changed to `to`, and its history goes with it.
    Move { card: String, after: Vec<EventId>, to: String },
    /// The card became new again.
    Reset { card: String, after: Vec<EventId> },
    /// The card's schedule isn't what its reviews give: those of these that are set.
    Set {
        card: String,
        after: Vec<EventId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        due: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reps: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lapses: Option<u32>,
    },
}

/// A review as the device that logged it saw it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Review {
    #[serde(with = "rating_number")]
    pub rating: Rating,
    /// Whole study days since the review before.
    pub days: u32,
    /// Left out for reviews from before amgi recorded it.
    #[serde(default, with = "stage_number", skip_serializing_if = "Option::is_none")]
    pub stage: Option<ReviewState>,
    /// The interval it scheduled, in seconds.
    pub interval: i64,
    /// Milliseconds spent on the card before rating it, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<u32>,
    /// Seconds east of UTC, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tz: Option<i32>,
    /// Whether it came from Anki or the collection's old database.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub imported: bool,
}

mod rating_number {
    use super::*;

    pub fn serialize<S: serde::Serializer>(rating: &Rating, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_i64(*rating as i64)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Rating, D::Error> {
        let n = i64::deserialize(d)?;
        Rating::from_number(n).ok_or_else(|| serde::de::Error::custom(format!("{n} is not a rating")))
    }
}

mod stage_number {
    use super::*;

    pub fn serialize<S: serde::Serializer>(stage: &Option<ReviewState>, s: S) -> Result<S::Ok, S::Error> {
        stage.map(|stage| stage as i64).serialize(s)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<ReviewState>, D::Error> {
        let Some(n) = Option::<i64>::deserialize(d)? else { return Ok(None) };
        ReviewState::from_number(n).map(Some).ok_or_else(|| serde::de::Error::custom(format!("{n} is not a stage")))
    }
}

/// An event as its line has it; the device is the folder's.
#[derive(Serialize, Deserialize)]
struct Line {
    n: u64,
    at: i64,
    #[serde(flatten)]
    kind: Kind,
}

#[derive(Serialize, Deserialize)]
struct Header {
    #[serde(rename = "amgi-log")]
    version: u64,
}

impl Event {
    /// Its line in the log, with the newline.
    pub fn line(&self) -> String {
        let line = Line { n: self.id.n, at: self.at, kind: self.kind.clone() };
        serde_json::to_string(&line).expect("events have string keys") + "\n"
    }
}

/// Why logs couldn't be read.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Scheduling from a history that can't all be read would get it wrong.
    #[error("the review log was written by a newer version of Amgi: update Amgi to open this collection")]
    Newer,
}

/// The events in part of a log.
#[derive(Debug, Default)]
struct Parsed {
    events: Vec<Event>,
    /// Lines that couldn't be read, counted from 1, and why.
    problems: Vec<(u32, String)>,
}

/// Read whole lines of `device`'s log. The end of a line still being written or synced
/// is left out.
fn parse(device: &str, bytes: &[u8]) -> Result<Parsed, ReadError> {
    let mut parsed = Parsed::default();
    let whole = &bytes[..whole_lines(bytes)];
    for (i, line) in whole.split(|&b| b == b'\n').enumerate() {
        if line.trim_ascii().is_empty() {
            continue;
        }
        if let Ok(header) = serde_json::from_slice::<Header>(line) {
            if header.version > VERSION {
                return Err(ReadError::Newer);
            }
            continue;
        }
        match serde_json::from_slice::<Line>(line) {
            Ok(Line { n, at, kind }) => {
                parsed.events.push(Event { id: EventId { device: device.to_string(), n }, at, kind });
            }
            Err(e) => parsed.problems.push((i as u32 + 1, e.to_string())),
        }
    }
    Ok(parsed)
}

/// How many of `bytes` are lines ended by a newline.
fn whole_lines(bytes: &[u8]) -> usize {
    bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1)
}

/// A log file's size and modification time, in nanoseconds, which change when it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub size: i64,
    pub modified: i64,
}

pub fn stamp(file: &Path) -> io::Result<Stamp> {
    let meta = fs::metadata(file)?;
    let modified = meta.modified()?.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i64);
    Ok(Stamp { size: meta.len() as i64, modified })
}

/// The log files of the collection at `root` as they are now, by path from the root. Any
/// `.jsonl` file in a device's folder counts, whatever its name, so copies made over a
/// sync conflict do too.
pub fn files(root: &Path) -> io::Result<BTreeMap<String, Stamp>> {
    let mut files = BTreeMap::new();
    for folder in visible(&root.join(REVIEWS_DIR))?.into_iter().filter(|f| f.is_dir()) {
        for file in visible(&folder)?.into_iter().filter(|f| f.extension().is_some_and(|e| e == "jsonl")) {
            files.insert(crate::relative(root, &file), stamp(&file)?);
        }
    }
    Ok(files)
}

/// Every device's events.
#[derive(Debug, Default)]
pub struct Logs {
    pub events: BTreeMap<EventId, Event>,
    pub warnings: Vec<CollectionWarning>,
}

/// Read the log `files` of the collection at `root`. An event found twice is one.
pub fn read<'a>(root: &Path, files: impl IntoIterator<Item = &'a String>) -> Result<Logs, ReadError> {
    let mut logs = Logs::default();
    for path in files {
        let device = path.rsplit('/').nth(1).unwrap_or_default();
        let parsed = parse(device, &fs::read(root.join(path))?)?;
        for (line, why) in parsed.problems {
            let message = format!("this line of the review log can't be read, so it's left out: {why}");
            logs.warnings.push(CollectionWarning { path: path.clone(), line, message });
        }
        for event in parsed.events {
            match logs.events.entry(event.id.clone()) {
                Entry::Vacant(slot) => {
                    slot.insert(event);
                }
                Entry::Occupied(mut slot) if *slot.get() != event => {
                    let message = format!("two different events are numbered {}, so one is left out", event.id);
                    logs.warnings.push(CollectionWarning { path: path.clone(), line: 0, message });
                    // Whichever file is read first, every device keeps the same one.
                    if event.line() < slot.get().line() {
                        slot.insert(event);
                    }
                }
                Entry::Occupied(_) => {}
            }
        }
    }
    Ok(logs)
}

/// What's in a folder, by name, without hidden files; nothing if there's no folder.
fn visible(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut paths = entries.map(|e| e.map(|e| e.path())).collect::<io::Result<Vec<_>>>()?;
    paths.retain(|p| p.file_name().is_some_and(|n| !n.to_string_lossy().starts_with('.')));
    paths.sort();
    Ok(paths)
}

/// Appends to one device's log. Only one may write a device's log at a time; the caller
/// sees to that.
#[derive(Debug)]
pub struct Writer {
    folder: PathBuf,
    device: String,
    next: u64,
}

impl Writer {
    /// For the log of `device` in the collection at `root`, whose next event is number `next`.
    pub fn new(root: &Path, device: &str, next: u64) -> Writer {
        Writer { folder: root.join(REVIEWS_DIR).join(device), device: device.to_string(), next }
    }

    /// The file of the month `now` is in.
    pub fn file(&self, now: i64) -> PathBuf {
        self.folder.join(format!("{}.jsonl", &meta::format_time(now, 0)[..7]))
    }

    /// The id its `i`th event from now will have.
    pub fn id(&self, i: usize) -> EventId {
        EventId { device: self.device.clone(), n: self.next + i as u64 }
    }

    /// Log events, each with its time, in the file of the month `now` is in. They're on
    /// disk once this returns; on an error none are logged.
    pub fn append(&mut self, now: i64, events: Vec<(i64, Kind)>) -> io::Result<Vec<Event>> {
        let events: Vec<Event> =
            events.into_iter().enumerate().map(|(i, (at, kind))| Event { id: self.id(i), at, kind }).collect();
        if events.is_empty() {
            return Ok(events);
        }
        fs::create_dir_all(&self.folder)?;
        let mut file = File::options().read(true).write(true).create(true).truncate(false).open(self.file(now))?;
        // A line cut short by a crash was never reported as saved; write over it.
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let end = whole_lines(&bytes);
        let mut text = String::new();
        if end == 0 {
            text = serde_json::to_string(&Header { version: VERSION }).expect("a number") + "\n";
        }
        text.extend(events.iter().map(Event::line));

        let written = file
            .set_len(end as u64)
            .and_then(|()| file.seek(SeekFrom::Start(end as u64)))
            .and_then(|_| file.write_all(text.as_bytes()))
            .and_then(|()| file.sync_data());
        if let Err(e) = written {
            let _ = file.set_len(end as u64);
            return Err(e);
        }
        if end == 0 {
            // The new file's name, too.
            File::open(&self.folder)?.sync_all()?;
        }
        self.next += events.len() as u64;
        Ok(events)
    }
}
