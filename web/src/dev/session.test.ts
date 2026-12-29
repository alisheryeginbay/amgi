import assert from "node:assert/strict";
import { test } from "node:test";
import type { StudyCard } from "../lib/types.ts";
import { counts, receive, start, studyState } from "./session.ts";

const card = (id: string, stage: StudyCard["stage"] = "due"): StudyCard => ({
  id, deck: "Samples", tags: [], path: "samples.md", line: 1, kind: "basic", front: id, back: id, stage,
});

const deck = () => [card("a", "new"), card("b"), card("c")];

test("shows an answer, then the next card once it's rated", () => {
  let s = start(deck());
  s = receive(s, { type: "answer", rating: 3, via: "pointer" });
  assert.equal(s.queue[0].id, "a", "a card is rated only once its answer shows");
  s = receive(s, { type: "reveal", via: "pointer" });
  assert.equal(s.revealed, true);
  s = receive(s, { type: "answer", rating: 3, via: "pointer" });
  assert.deepEqual([s.queue.map((c) => c.id), s.revealed, s.reviewed], [["b", "c"], false, 1]);
});

test("brings a card answered Again back later, as learning", () => {
  let s = start(deck(), { revealed: true });
  s = receive(s, { type: "answer", rating: 1, via: "key" });
  assert.deepEqual(s.queue.map((c) => [c.id, c.stage]), [["b", "due"], ["c", "due"], ["a", "learning"]]);
  assert.deepEqual(counts(s.queue), { due: 2, learning: 1, new: 0 });
});

test("takes answers back latest first, showing each card's answer again", () => {
  let s = start(deck(), { revealed: true });
  s = receive(s, { type: "answer", rating: 1, via: "pointer" });
  s = receive(s, { type: "reveal", via: "pointer" });
  s = receive(s, { type: "answer", rating: 4, via: "pointer" });
  assert.equal(studyState(s).canUndo, true);
  s = receive(s, { type: "undo" });
  assert.deepEqual([s.queue[0].id, s.revealed, s.reviewed], ["b", true, 1]);
  s = receive(s, { type: "undo" });
  assert.deepEqual([s.queue.map((c) => c.id), s.revealed, s.reviewed], [["a", "b", "c"], true, 0]);
  assert.equal(studyState(s).canUndo, false);
  assert.equal(receive(s, { type: "undo" }), s);
});

test("suspends only the card on screen, which an undo doesn't bring back", () => {
  let s = start(deck(), { revealed: true });
  s = receive(s, { type: "answer", rating: 1, via: "pointer" });
  assert.equal(receive(s, { type: "suspend", card: "c" }), s);
  s = receive(s, { type: "suspend", card: "b" });
  assert.deepEqual(s.queue.map((c) => c.id), ["c", "a"]);
  s = receive(s, { type: "undo" });
  assert.deepEqual(s.queue.map((c) => c.id), ["a", "c"]);
});

test("sends the phone's counts and undo state", () => {
  const state = studyState(start(deck()));
  assert.deepEqual(state.counts, { due: 2, learning: 0, new: 1 });
  assert.equal(state.remaining, 3);
  assert.equal(state.canUndo, false);
  assert.equal(studyState(start([])).card, null);
});
