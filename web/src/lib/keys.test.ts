import assert from "node:assert/strict";
import { test } from "node:test";
import { readShortcut } from "./keys.ts";

test("reads a typed shortcut however it's written", () => {
  for (const typed of ["cmd+z", "Cmd + Z", "cmd z", "cmd-z", "⌘z", "⌘Z", "⌘+z"]) {
    assert.equal(readShortcut(typed), "⌘Z", typed);
  }
  assert.equal(readShortcut("cmd+shift+z"), "⇧⌘Z");
  assert.equal(readShortcut("⇧⌘z"), "⇧⌘Z");
  assert.equal(readShortcut("cmd++"), "⌘+");
  assert.equal(readShortcut("⌘+"), "⌘+");
  assert.equal(readShortcut("esc"), "⎋");
  assert.equal(readShortcut("ctrl-cmd-f"), "⌃⌘F");
});

test("reads text that isn't a shortcut as null", () => {
  assert.equal(readShortcut("undo"), null);
  assert.equal(readShortcut(""), null);
  assert.equal(readShortcut("cmd+undo"), null);
});
