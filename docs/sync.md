# Syncing reviews between devices

Status: a proposal; none of it is built.

Amgi should let one person study the same collection on a Mac and an iPhone, offline on
either, and end up with every review and one schedule. The files travel by iCloud Drive;
this describes what's in them.

## Why the database can't sync

Decks, media and `amgi.toml` are plain files, which any file sync carries. Reviews are in
`.amgi.sqlite`, which every review rewrites. Study on two devices before they sync and
there are two versions of one file; iCloud can't merge them, so one device's reviews are
lost or left in a conflict copy. `Store::replaced` notices the swap but can't merge
either.

## The idea

- Each device appends what happens to **its own log** in the collection. No file has two
  writers, so there is nothing for iCloud to merge.
- The logs together are **the history**. Schedules are worked out from them.
- SQLite stays, as a **cache** on each device, outside the collection. It can be deleted
  and is rebuilt from the logs.

Every device with the same logs, decks and `amgi.toml` must reach the same schedule,
whatever order the files arrived in. That is the rule the rest of this serves.

## Files

```
my-cards/
  amgi.toml
  cards/  media/  note-types/
  reviews/
    mac-7f3a9c/2026-12.jsonl
    mac-7f3a9c/2027-01.jsonl
    iphone-b2e410/2027-01.jsonl
```

- A device's name is its kind and six random hex digits, never the computer's own name,
  as collections may be published. It's kept in the cache.
- There's a file per month, so a review re-uploads at most a month of them. A line is
  about 200 bytes: 100 reviews a day make some 600 KB a month.
- The folder isn't hidden, so it can be found in Files and Finder.

The cache is `collections/<hash of path>/cache.sqlite` in the app's folder in Application
Support, `io.github.alisheryeginbay.amgi`, beside the downloaded fonts. It's the same for the app and the `amgi` command, which therefore count as one device. A copied
or moved collection has another path, so it gets a new cache and a new device name, and
two copies never write under one name.

## Log format

One JSON object a line, UTF-8, only ever appended. The first line of each file gives the
format's version; Amgi refuses to open a collection with a newer one, asking to be updated,
rather than schedule from a history it can't fully read.

```json
{"amgi-log":1}
{"n":41,"t":"review","at":1798448400,"card":"9f86d081884c7d65","after":["mac-7f3a9c:12"],"rating":3,"days":4,"stage":2,"interval":864000,"ms":5200,"tz":18000}
{"n":42,"t":"undo","at":1798448405,"event":"mac-7f3a9c:41"}
```

Every event has:

- `n`: its number in the device's log, counting on across months. With the device's name
  it is the event's id, `mac-7f3a9c:41`.
- `t`: its type.
- `at`: when, in Unix seconds.

Events about a card also have `card`, its id, and `after`: the latest events of that card
the device knew of. That is normally one, two after a merge, and none for a new card. It's
what tells a device that had seen a review from one that hadn't.

| Type | Fields | Written when |
|---|---|---|
| `review` | see below | a card is answered |
| `undo` | `event` | an answer is taken back with ⌘Z |
| `move` | `card`, `after`, `to` | a card's id changes, as `move_history` handles now |
| `reset` | `card`, `after` | an imported history made the card new again |
| `set` | `card`, `after`, and any of `due`, `reps`, `lapses` | an imported schedule isn't what its reviews give |

A `review` has:

- `rating`: 1 to 4.
- `interval`: the seconds it scheduled. Kept because due dates don't move when retention
  or parameters change later, and shouldn't start to.
- `days`: whole study days since the review before, which depend on the time zone and
  `day-starts-at` of the moment.
- `tz`: the offset from UTC in seconds, to count `days` again after a merge.
- `stage`: the `ReviewState` number; left out for old reviews that lack it.
- `ms`: time taken; left out if not known.
- `imported`: true if it came from Anki or the old database.

Stability and difficulty aren't logged. They follow from the ratings and the parameters,
and are already recalculated when parameters change (`recalculate_memories`).

## From logs to schedules

1. **Collect** the events of every `.jsonl` file under `reviews/`, one per id. Any extra
   copy of a file, such as a conflict copy, therefore does no harm.
2. **Drop duplicates**: `imported` reviews with the same card, time and rating are one.
   This covers a database migrated, or an Anki deck imported, on two devices. An `after`
   naming a dropped one means the one kept.
3. **Group into histories**: events linked through `after` belong together. A history
   belongs to the `to` of its last `move`, or to its events' `card` without one. Histories
   of the same card are joined.
4. **Order** each card's events: an event comes after all those in its `after`; otherwise
   by `at`, then by id. A device whose clock was set back still has its reviews in order.
5. **Remove** undone reviews.
6. **Replay** in order, as `Inner::replay` does for imports. Each review gives a memory
   state with the current parameters. Then:
   - If the device knew of every review now before it, use its `interval`, `days` and `stage`.
   - If not, or if one it knew of was undone since, count `days` again with its `tz`, and
     work out the stage and interval again with the current parameters and retention.

Only the cards an incoming event touches need replaying.

### Studied on both devices

A card was last reviewed ten days ago, as event `mac-7f3a9c:12`. Both devices are offline.

| | Event | `after` | Interval given |
|---|---|---|---|
| 09:00 | Mac, Good | `mac-7f3a9c:12` | 24 days |
| 12:00 | iPhone, Good | `mac-7f3a9c:12` | 25 days |

(The intervals are made up.) Once synced, both devices put the Mac's review first and keep
its interval. The iPhone's didn't know of it, so it becomes a second look three hours
later, and its interval is worked out again from there. Both reviews count, and the next
one names the iPhone's in its `after` and is ordinary again.

### Undo

⌘Z still takes back only answers given since the folder was opened, on that device. It
appends an `undo` rather than deleting a row, so it also reaches a device that already has
the review. A suspended leech is unsuspended in its deck file, as now.

### Cards whose text changes

An id comes from the card's text, so an edit makes a new id and a `move`. If the iPhone,
not yet having the edit, reviews the card under its old id, that review names an earlier
one in `after`, so it's in the same history and moves too. A card later written with the
old text starts a history of its own, and moving back and forth works.

One gap: a *new* card first reviewed on the iPhone while its text is edited on the Mac has
no earlier review to link to. That one review stays with the old id and the card is new
again.

## Writing

Under a lock file beside the cache, shared by the app and the command:

1. Take in any new events.
2. Append the event as one line and flush it to disk.
3. Update the cache in one transaction.

The answer is saved once step 2 is done. After a crash between 2 and 3, the cache catches
up at the next open.

- **Half a line.** One at the end of the device's own log is cut off before the next write.
  At the end of another device's, it's left for the next sync. A bad line elsewhere is
  skipped with a warning naming the file and line.
- **Own log not as left**, after a restore or a git checkout: reusing numbers could give
  two events one id, so the device takes a new name and says so, much as it reports a
  replaced database now. The files are believed over the cache.
- **Cache deleted**: it's rebuilt and the device takes a new name. Old logs stay.
- **Wrong clock**: an event more than a day in the future gets a warning. It isn't
  corrected; its `at` stays.

## Reading

The cache keeps each file's size, modification time and last event. A file that only grew
is read from where it ended; one changed any other way is read again whole. Logs are
checked wherever decks are now: on open and on `reload`, as when the app comes to the
front.

## What stays separate or shared

- **Daily limits** count every device's reviews once they've synced. Until then each
  device allows its own full number, so a day can go over.
- **`amgi.toml`** syncs as a file. New parameters from `amgi optimize` make each device
  recalculate memories, and due dates stay, as now.
- **Suspending** edits the deck file. It is the one thing the iPhone app would write
  outside its log, so it can conflict with an edit of the same deck on the Mac.

## Migration

It happens when a collection with `.amgi.sqlite` is opened:

1. Let `move_settings_to_file` finish. If `amgi.toml` has errors, stop until it's fixed.
2. Turn `review_log` into events marked `imported`, each card's in order and linked by
   `after`: rating 0 becomes `reset`, the rest `review`. They go in a folder named after a
   hash of the rows, such as `reviews/old-51c0de/`, so two devices migrating the same
   database write identical files.
3. Replay them and compare with `card_state`. Where `due`, `reps` or `lapses` differ, add
   a `set`. This is expected for:
   - Anki cards rescheduled there, which the log never recorded;
   - dues shifted by the database migration that moved them off Anki's day start;
   - cards that had history under two ids, where the state kept only the later one's.
4. Replay again from the files. Every card must have the same due date, last review, reps
   and lapses, and there must be as many reviews as before. Memory states should agree to
   rounding, except for cards joined from two ids.
5. Only then put the folder in place and rename the database to `.amgi.sqlite.migrated`.

If step 4 fails, the collection doesn't open, nothing in it has changed, and the error
names the cards.

An older Amgi would start an empty `.amgi.sqlite` in a migrated collection. The next open
with a newer one migrates it like any other, so reviews made there aren't lost.

**Rehearsal.** Before the real collection, migrate a copy of it and compare `amgi stats`
and `amgi forecast` with the original.

**Going back.** Before studying: delete `reviews/`, rename the database back and use the
older build. After studying, that loses the reviews since; the cache keeps today's
`review_log` and `card_state` tables, so a script could write a database from it.

## iCloud Drive

- The iPhone app has an iCloud container shown in iCloud Drive as a folder, Amgi, and the
  collection goes there. On the Mac it's a folder like any other, opened as now, so the
  Mac app and command need no iCloud code. It needs "Keep Downloaded" set in Finder.
- The iPhone app asks for everything in the collection to be downloaded, and only opens or
  reloads it once all of `reviews/` has arrived: with a log missing, studied cards would
  look new.
- It reads and writes through `NSFileCoordinator`, and reads every version of a log that
  iCloud reports a conflict for.
- iOS decides when to sync, so another device's reviews can take a while to show.

Git stays useful for deck history and as a backup, now with the reviews in it. Its data
should be outside iCloud, which can corrupt a repository by syncing its parts separately:

```sh
git init --separate-git-dir ~/Git/my-cards.git   # in the existing repository
```

Between devices, use one or the other. The format itself doesn't depend on iCloud: any
tool that copies files will do.

## Changes in the code

- `core/src/log.rs`, new: the format, reading, appending, ordering.
- `core/src/store.rs`: opens the cache path. `review_log` rows gain their event id and
  `card_state` is written from replays. `undo_review`, `move_history` and `import` append
  events. The queries for stats stay.
- `core/src/lib.rs`: `answer`, `undo_answer`, `carry_over_history`, `replace_block` and
  `import` go through the log; `reload` takes in new events; `replay` gains the rules
  above; `reopen_replaced_store` goes.
- `cli/src/locate.rs`: finds a collection by its `reviews/` folder, or by `.amgi.sqlite`
  before migration. Opening a collection creates `reviews/`, as it creates the database
  now.
- `README.md`, `CONTRIBUTING.md` and `amgi --help` where they mention `.amgi.sqlite`.

The API the app uses need not change.

## Tests

- **Any order.** Random histories on two or three devices, with undos, moves, forks and
  wrong clocks, give the same schedules however the files are delivered and split.
- **One device.** The same answers give the same due dates as today's code.
- **Incremental.** Taking in events bit by bit gives the same cache as a rebuild.
- **Crashes.** A log cut at every byte of its last line opens, and loses at most that line.
- **Migration.** Databases with imports, resets, moved ids and FSRS-6 states, and one
  database migrated twice.

## Order of work

1. The log format and replay, with their tests, not yet used.
2. The store on top of the logs, and migration. Rehearse on a copy, then use it on the Mac
   for a while with the collection where it is now.
3. The iPhone app and its iCloud folder.
4. Move the git data out and the collection into iCloud.

## To decide

- **Suspending on the iPhone.** Proposed: edit the deck file, as on the Mac, and show a
  warning if iCloud reports a conflict. The alternative is leaving it out of the first
  version.
- **Old databases.** Proposed: keep `.amgi.sqlite.migrated` until it's deleted by hand.
