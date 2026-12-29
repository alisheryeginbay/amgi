import assert from "node:assert/strict";
import { test } from "node:test";
import { countsLine, isPhone, tapShowsAnswer } from "./phone.ts";

test("draws the phone's layout only when the host says it's an iPhone", () => {
  assert.equal(isPhone({ answerKeys: [], platform: "ios" }), true);
  assert.equal(isPhone({ answerKeys: [], platform: "mac" }), false);
  // The Mac app doesn't send a platform.
  assert.equal(isPhone({ answerKeys: [] }), false);
});

test("writes today's counts as the Mac's header does", () => {
  assert.equal(countsLine({ due: 12, learning: 3, new: 5 }, 20), "12 due · 3 learning · 5 new");
  assert.equal(countsLine({ due: 12, learning: 0, new: 5 }, 17), "12 due · 5 new");
  assert.equal(countsLine({ due: 0, learning: 0, new: 0 }, 0), "0 due · 0 new");
});

test("falls back to what's left without counts", () => {
  assert.equal(countsLine(undefined, 7), "7 left");
  assert.equal(countsLine(null, 0), "0 left");
});

/** Stands in for an element: `inside` lists the selectors it is within. */
const element = (...inside: string[]) => ({
  closest: (selector: string) => (selector.split(", ").some((s) => inside.includes(s)) ? {} : null),
});

test("shows the answer for a tap on the card's text or space", () => {
  assert.equal(tapShowsAnswer(element(), ""), true);
  assert.equal(tapShowsAnswer(null, ""), true);
});

test("leaves taps on links, sounds, folds and typing boxes to them", () => {
  for (const control of ["a", "button", "input", "summary"]) {
    assert.equal(tapShowsAnswer(element(control), ""), false, control);
  }
});

test("doesn't show the answer when a long press selected text to copy", () => {
  assert.equal(tapShowsAnswer(element(), "boiling point"), false);
});
