/** Keyboard shortcuts on cards, written `++cmd+shift+z++` and shown as Mac key glyphs. */

/** Modifiers in the order macOS shows them, which a shortcut's keys are sorted into. */
const MODIFIERS = ["fn", "⌃", "⌥", "⇧", "⌘"];

/** Key names, in lower case, and how each shows. */
const NAMES: Record<string, string> = {
  fn: "fn",
  globe: "fn",
  control: "⌃",
  ctrl: "⌃",
  option: "⌥",
  opt: "⌥",
  alt: "⌥",
  shift: "⇧",
  command: "⌘",
  cmd: "⌘",
  return: "↩",
  enter: "↩",
  tab: "⇥",
  delete: "⌫",
  backspace: "⌫",
  forwarddelete: "⌦",
  del: "⌦",
  escape: "⎋",
  esc: "⎋",
  space: "Space",
  capslock: "⇪",
  up: "↑",
  down: "↓",
  left: "←",
  right: "→",
  pageup: "⇞",
  pgup: "⇞",
  pagedown: "⇟",
  pgdn: "⇟",
  home: "↖",
  end: "↘",
  plus: "+",
  minus: "-",
};

/** How one key shows, or null if it's neither a key name nor a single character. */
function keyGlyph(name: string): string | null {
  const lower = name.toLowerCase();
  if (Object.hasOwn(NAMES, lower)) return NAMES[lower];
  if (/^f([1-9]|1[0-9]|20)$/.test(lower)) return lower.toUpperCase();
  const chars = Array.from(name);
  if (chars.length === 1 && !/\s/.test(name)) return name.toUpperCase();
  return null;
}

/** Glyphs with modifiers first, in macOS order, each once; other keys keep their order. */
function sortKeys(glyphs: string[]): string[] {
  const modifiers = MODIFIERS.filter((m) => glyphs.includes(m));
  return [...modifiers, ...glyphs.filter((g) => !MODIFIERS.includes(g))];
}

/** The keys of a shortcut written between `++` and `++`, as glyphs, or null if any part
 *  isn't a key. Requiring every part to be a key keeps text like `C++/C++` as it is. */
export function shortcutKeys(inner: string): string[] | null {
  const glyphs: string[] = [];
  for (const part of inner.split("+")) {
    const glyph = keyGlyph(part);
    if (glyph === null) return null;
    glyphs.push(glyph);
  }
  return sortKeys(glyphs);
}

/** `++keys++` at the start of `src`. */
export const SHORTCUT = /^\+\+([^\s+]+(?:\+[^\s+]+)*)\+\+/;

/** A shortcut as typed in an answer, such as `cmd+z`, `Cmd-Z`, `cmd z` or `⌘z`, as the
 *  glyphs it shows as (`⌘Z`), or null if it isn't one. */
export function readShortcut(typed: string): string | null {
  // A `+` key at the end, after a `+` or a modifier glyph: `cmd++`, `⌘+`.
  const text = typed.trim().replace(/(\+|[⌃⌥⇧⌘])\s*\+$/, "$1 plus");
  const glyphs: string[] = [];
  for (let word of text.split(/\s*\+\s*|\s+/)) {
    // `cmd-z`, and modifier glyphs run together, as in `⇧⌘z`.
    for (;;) {
      const dashed = /^([a-z]+)-(.+)$/i.exec(word);
      const glyph = /^[⌃⌥⇧⌘](?=.)/u.exec(word);
      if (dashed && MODIFIERS.includes(keyGlyph(dashed[1]) ?? "")) {
        glyphs.push(keyGlyph(dashed[1])!);
        word = dashed[2];
      } else if (glyph) {
        glyphs.push(glyph[0]);
        word = word.slice(1);
      } else break;
    }
    const glyph = keyGlyph(word);
    if (glyph === null) return null;
    glyphs.push(glyph);
  }
  return sortKeys(glyphs).join("");
}
