//! From the logs' events to each card's history and schedule. The result depends only on
//! the events, the parameters, the retention and when days start, never on the order the
//! events arrived in, so devices with the same files agree.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};

use super::{Event, EventId, Kind, Review};
use crate::DAY_SECS;
use crate::scheduler::{Elapsed, Rating, ReviewState, Scheduler};
use crate::store::{CardState, LogEntry, LoggedReview};

/// One card's history, from every device.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct History {
    /// Its reviews and resets in order, without those taken back.
    pub entries: Vec<(EventId, LogEntry)>,
    /// `None` when the card is new.
    pub state: Option<CardState>,
    /// The latest events, which the card's next event comes `after`.
    pub heads: Vec<EventId>,
}

impl Kind {
    /// The card it's about and the events it knew of; `None` for an undo.
    fn card(&self) -> Option<(&str, &[EventId])> {
        match self {
            Kind::Review { card, after, .. }
            | Kind::Move { card, after, .. }
            | Kind::Reset { card, after }
            | Kind::Set { card, after, .. } => Some((card, after)),
            Kind::Undo { .. } => None,
        }
    }

    /// Whether it changes the memory of a card, so a later review depends on it.
    fn changes_memory(&self) -> bool {
        matches!(self, Kind::Review { .. } | Kind::Reset { .. })
    }
}

/// Every card's history, by card id. The day starts `rollover_secs` after midnight.
pub fn replay(
    events: &BTreeMap<EventId, Event>,
    scheduler: &Scheduler,
    rollover_secs: i64,
) -> fsrs::Result<BTreeMap<String, History>> {
    let graph = Graph::new(events);
    graph
        .cards()
        .into_iter()
        .map(|(card, members)| Ok((card, graph.history(&graph.order(&members), scheduler, rollover_secs)?)))
        // Such as a card whose only review was taken back.
        .filter(|history| !matches!(history, Ok((_, h)) if h.heads.is_empty()))
        .collect()
}

/// The events by number, in the order of their ids, and how they're linked.
struct Graph<'a> {
    events: Vec<&'a Event>,
    /// The events each comes directly after, of those there are.
    parents: Vec<Vec<usize>>,
    /// Reviews that were taken back.
    undone: HashSet<usize>,
    /// Events about cards, without duplicates.
    kept: Vec<usize>,
}

impl<'a> Graph<'a> {
    fn new(by_id: &'a BTreeMap<EventId, Event>) -> Self {
        let events: Vec<&Event> = by_id.values().collect();
        let mut kept = Vec::new();
        // The same history brought in on two devices is one: each event of it stands for
        // its duplicates. `None` as the rating is a reset. The same thing twice on one
        // device did happen twice, so they're counted.
        let mut imported: HashMap<(&str, i64, Option<Rating>, usize), usize> = HashMap::new();
        let mut times: HashMap<(&str, &str, i64, Option<Rating>), usize> = HashMap::new();
        let mut stands_for: HashMap<&EventId, usize> = HashMap::with_capacity(events.len());
        for (i, event) in events.iter().enumerate() {
            let Some((card, _)) = event.kind.card() else { continue };
            let key = match &event.kind {
                Kind::Review { review, .. } if review.imported => Some(Some(review.rating)),
                Kind::Reset { .. } => Some(None),
                _ => None,
            };
            let first = key.map_or(i, |rating| {
                let time = times.entry((&event.id.device, card, event.at, rating)).or_default();
                *time += 1;
                *imported.entry((card, event.at, rating, *time)).or_insert(i)
            });
            if first == i {
                kept.push(i);
            }
            stands_for.insert(&event.id, first);
        }

        let mut parents = vec![Vec::new(); events.len()];
        let mut undone = HashSet::new();
        for event in &events {
            match &event.kind {
                Kind::Undo { event } => {
                    let review = stands_for.get(event).filter(|&&i| matches!(events[i].kind, Kind::Review { .. }));
                    undone.extend(review);
                }
                kind => {
                    let i = stands_for[&event.id];
                    let (_, after) = kind.card().expect("only an undo isn't about a card");
                    for &parent in after.iter().filter_map(|id| stands_for.get(id)) {
                        if parent != i && !parents[i].contains(&parent) {
                            parents[i].push(parent);
                        }
                    }
                }
            }
        }
        Graph { events, parents, undone, kept }
    }

    /// Each card's events. Linked events are one history, which belongs to the card its
    /// last move took it to; a card can have several, each begun on a device that didn't
    /// know of the others.
    fn cards(&self) -> BTreeMap<String, Vec<usize>> {
        let mut group: Vec<usize> = (0..self.events.len()).collect();
        fn find(group: &mut [usize], mut i: usize) -> usize {
            while group[i] != i {
                group[i] = group[group[i]];
                i = group[i];
            }
            i
        }
        for &i in &self.kept {
            for &parent in &self.parents[i] {
                let (a, b) = (find(&mut group, i), find(&mut group, parent));
                group[a.max(b)] = a.min(b);
            }
        }
        let mut histories: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &i in &self.kept {
            histories.entry(find(&mut group, i)).or_default().push(i);
        }

        let mut cards: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for members in histories.into_values() {
            let target = |i: usize| match &self.events[i].kind {
                Kind::Move { to, .. } => Some(to.as_str()),
                _ => None,
            };
            let moved = if members.iter().any(|&i| target(i).is_some()) {
                self.order(&members).into_iter().rev().find_map(target)
            } else {
                None
            };
            let card = moved.or(self.events[members[0]].kind.card().map(|(card, _)| card));
            cards.entry(card.unwrap_or_default().to_string()).or_default().extend(members);
        }
        cards
    }

    /// `members` in order: each after those it knew of, otherwise by time, then by id.
    fn order(&self, members: &[usize]) -> Vec<usize> {
        let mut waiting_for: HashMap<usize, usize> = members.iter().map(|&i| (i, 0)).collect();
        let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
        for &i in members {
            for parent in &self.parents[i] {
                if waiting_for.contains_key(parent) {
                    children.entry(*parent).or_default().push(i);
                    *waiting_for.get_mut(&i).expect("a member") += 1;
                }
            }
        }
        let key = |i: usize| Reverse((self.events[i].at, i));
        let mut ready: BinaryHeap<_> = members.iter().filter(|i| waiting_for[i] == 0).map(|&i| key(i)).collect();
        let mut ordered = Vec::with_capacity(members.len());
        while ordered.len() < members.len() {
            // Only a damaged log has events that each come after the other.
            let next = ready.pop().or_else(|| waiting_for.keys().map(|&i| key(i)).max());
            let Some(Reverse((_, i))) = next else { break };
            if waiting_for.remove(&i).is_none() {
                continue;
            }
            ordered.push(i);
            for child in children.remove(&i).unwrap_or_default() {
                if let Some(count) = waiting_for.get_mut(&child) {
                    *count -= 1;
                    if *count == 0 {
                        ready.push(key(child));
                    }
                }
            }
        }
        ordered
    }

    /// Study a card again from its events in order.
    fn history(&self, order: &[usize], scheduler: &Scheduler, rollover_secs: i64) -> fsrs::Result<History> {
        let mut history = History::default();
        let mut stage: Option<ReviewState> = None;
        // The reviews and resets so far, and for each event that knew of all those before
        // it, how many there were up to and with it.
        let mut before: Vec<usize> = Vec::new();
        let mut knew_all: HashMap<usize, usize> = HashMap::new();
        let mut heads: Vec<usize> = Vec::new();

        for &i in order.iter().filter(|i| !self.undone.contains(i)) {
            let event = self.events[i];
            let parents = &self.parents[i];
            let knew = before.is_empty()
                || parents.iter().any(|p| knew_all.get(p) == Some(&before.len()))
                || self.knew(i, &before);
            match &event.kind {
                Kind::Review { review, .. } => {
                    let as_logged = knew && !parents.iter().any(|p| self.undone.contains(p));
                    let entry = study(review, event.at, as_logged, &mut history.state, &mut stage, scheduler, rollover_secs)?;
                    history.entries.push((event.id.clone(), LogEntry::Review(entry)));
                }
                Kind::Reset { .. } => {
                    if history.state.take().is_some() {
                        history.entries.push((event.id.clone(), LogEntry::Reset(event.at)));
                    }
                }
                Kind::Set { due, reps, lapses, .. } => {
                    if let Some(state) = &mut history.state {
                        state.due = due.unwrap_or(state.due);
                        state.reps = reps.unwrap_or(state.reps);
                        state.lapses = lapses.unwrap_or(state.lapses);
                    }
                }
                Kind::Move { .. } | Kind::Undo { .. } => {}
            }
            if event.kind.changes_memory() {
                before.push(i);
            }
            if knew {
                knew_all.insert(i, before.len());
            }
            let known = self.standing_parents(i);
            heads.retain(|head| !known.contains(head));
            heads.push(i);
        }
        heads.sort_unstable();
        history.heads = heads.into_iter().map(|i| self.events[i].id.clone()).collect();
        Ok(history)
    }

    /// Whether event `i` came after all of `others`, directly or not.
    fn knew(&self, i: usize, others: &[usize]) -> bool {
        let mut seen = HashSet::new();
        let mut next = self.parents[i].clone();
        while let Some(p) = next.pop() {
            if seen.insert(p) {
                next.extend(&self.parents[p]);
            }
        }
        others.iter().all(|other| seen.contains(other))
    }

    /// The events `i` comes directly after once those taken back are gone.
    fn standing_parents(&self, i: usize) -> HashSet<usize> {
        let (mut standing, mut seen) = (HashSet::new(), HashSet::new());
        let mut next = self.parents[i].clone();
        while let Some(p) = next.pop() {
            if !self.undone.contains(&p) {
                standing.insert(p);
            } else if seen.insert(p) {
                next.extend(&self.parents[p]);
            }
        }
        standing
    }
}

/// Rate the card as `review` did at `at`, moving its state and stage on. A review that
/// isn't `as_logged`, as it follows others than its device knew of, is scheduled anew.
fn study(
    review: &Review,
    at: i64,
    as_logged: bool,
    state: &mut Option<CardState>,
    stage: &mut Option<ReviewState>,
    scheduler: &Scheduler,
    rollover_secs: i64,
) -> fsrs::Result<LoggedReview> {
    let prev = *state;
    let days = match prev {
        _ if as_logged => review.days,
        None => 0,
        Some(prev) => {
            let day = |t: i64| (t + i64::from(review.tz.unwrap_or(0)) - rollover_secs).div_euclid(DAY_SECS);
            (day(at) - day(prev.last_review)).max(0) as u32
        }
    };
    let elapsed = Elapsed { days, secs: prev.map_or(0, |p| at - p.last_review) };
    let outcome = scheduler.schedule(prev.map(|p| p.memory), elapsed, review.rating)?;
    let interval_secs = if as_logged { review.interval } else { outcome.interval_secs };
    *stage = match prev {
        _ if as_logged => review.stage,
        None => Some(ReviewState::New),
        // Reviews logged without a stage count as plain reviews.
        Some(_) => Some(ReviewState::after(stage.unwrap_or(ReviewState::Review), days)),
    };
    let lapse = u32::from(prev.is_some() && review.rating == Rating::Again);
    *state = Some(CardState {
        memory: outcome.memory,
        due: at + interval_secs,
        last_review: at,
        reps: prev.map_or(0, |p| p.reps) + 1,
        lapses: prev.map_or(0, |p| p.lapses) + lapse,
        interval_secs,
    });
    Ok(LoggedReview {
        reviewed_at: at,
        rating: review.rating,
        elapsed_days: days.into(),
        memory: outcome.memory,
        interval_secs,
        was_new: prev.is_none(),
        state: *stage,
        taken_ms: review.ms,
    })
}
