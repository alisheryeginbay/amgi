import { Marked } from "marked";
import temml from "temml";
import { createHighlighterCoreSync } from "shiki/core";
import { createJavaScriptRegexEngine } from "shiki/engine/javascript";
import { bundledLanguages } from "shiki/langs";
import githubDark from "@shikijs/themes/github-dark";
import githubLight from "@shikijs/themes/github-light";
import { SHORTCUT, shortcutKeys } from "./keys";

/** File extensions shown as sounds rather than images. Anki's `[sound:…]` also takes
 *  video files, of which only the audio is played. */
const SOUND_EXTENSIONS = new Set([
  "mp3", "m4a", "m4b", "aac", "wav", "aif", "aiff", "caf", "flac",
  "ogg", "oga", "opus", "mp4", "m4v", "mov", "webm",
]);

export function extension(path: string): string {
  const name = path.split(/[?#]/)[0].split("/").pop() ?? "";
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}

export function isSound(path: string): boolean {
  return SOUND_EXTENSIONS.has(extension(path));
}

export type Block =
  | { type: "text"; html: string }
  /** `src` is null when the path leaves the collection. */
  | { type: "image"; alt: string; src: string | null; path: string }
  /** Sounds next to each other share a row. */
  | { type: "sounds"; sounds: { src: string | null; path: string }[] }
  /** A fenced code block, highlighted once its language is loaded. */
  | { type: "code"; html: string; language: string }
  /** Lines starting `>`, as Markdown with those markers taken off. */
  | { type: "quote"; source: string }
  /** A quote starting `[!type]-` or `[!type]+`, folded under its first line, `title`
   *  as HTML. `+` starts it open. */
  | { type: "fold"; title: string; source: string; open: boolean };

const escapes: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };
export const escapeHTML = (s: string) => s.replace(/[&<>"']/g, (c) => escapes[c]);

/** Index of the first `needle` in `src` not escaped with a backslash. */
function unescapedIndex(src: string, needle: string): number | undefined {
  for (let i = src.indexOf(needle); i >= 0; i = src.indexOf(needle, i + 1)) {
    let slashes = 0;
    while (src[i - 1 - slashes] === "\\") slashes++;
    if (slashes % 2 === 0) return i;
  }
  return undefined;
}

/** Length of `$…$` or `$$…$$` math at the start of `src`, or null. As in Pandoc, a single
 *  `$` opens only before a non-space and closes only after a non-space and before a
 *  non-digit, so prices like `$5 and $10` stay text. Kept in step with `math_len` in
 *  `core/src/parser.rs`, which decides what a cloze treats as math. */
export function mathLength(src: string): number | null {
  const display = src.startsWith("$$");
  const body = src.slice(display ? 2 : 1);
  if (!src.startsWith("$") || body === "" || (!display && /^\s/.test(body))) return null;
  for (let i = 0; i < body.length; i++) {
    const c = body[i];
    if (c === "\\") {
      i++;
    } else if (c === "$" && i > 0) {
      if (display) {
        if (body[i + 1] === "$") return i + 4;
      } else if (!/\s/.test(body[i - 1]) && !/\d/.test(body[i + 1] ?? "")) {
        return i + 2;
      }
    }
  }
  return null;
}

/** Inline Markdown only. Card text is never HTML: tags are shown as typed. Math becomes
 *  MathML, which WebKit lays out natively in the system's math font; with `compact`, display
 *  math stays on the line and nothing wraps, as in a table cell. */
function renderer(compact: boolean): Marked {
  const marked = new Marked({ gfm: true, async: false });
  marked.use({
    extensions: [
      // `**…**` is bold wherever it is, even inside a word next to punctuation, as in a
      // cloze gap `시**[…]**요`. Markdown's own rule would leave those stars showing.
      {
        name: "strongAnywhere",
        level: "inline",
        start: (src: string) => unescapedIndex(src, "**"),
        tokenizer(src: string) {
          const match = /^\*\*(?!\s)((?:\\.|[^\\])+?)(?<!\s)\*\*(?!\*)/.exec(src);
          if (!match) return undefined;
          return { type: "strong", raw: match[0], text: match[1], tokens: this.lexer.inlineTokens(match[1]) };
        },
      },
      // `++cmd+z++`, one `<kbd>` per key.
      {
        name: "keys",
        level: "inline",
        start: (src: string) => unescapedIndex(src, "++"),
        tokenizer(src: string) {
          const match = SHORTCUT.exec(src);
          const keys = match && shortcutKeys(match[1]);
          if (!keys) return undefined;
          return { type: "keys", raw: match[0], keys };
        },
        renderer: (token) =>
          `<span class="keys">${(token.keys as string[]).map((key) => `<kbd>${escapeHTML(key)}</kbd>`).join("")}</span>`,
      },
      {
        name: "math",
        level: "inline",
        start: (src: string) => unescapedIndex(src, "$"),
        tokenizer(src: string) {
          const length = mathLength(src);
          if (length === null) return undefined;
          const display = src.startsWith("$$");
          const delimiter = display ? 2 : 1;
          return { type: "math", raw: src.slice(0, length), tex: src.slice(delimiter, length - delimiter), display };
        },
        renderer(token) {
          const display = (token.display as boolean) && !compact;
          const options = {
            displayMode: display,
            // Groups that end after a relation or operator, where TeX would break a line.
            wrap: display || compact ? ("none" as const) : ("tex" as const),
            // Mistakes show in red with the TeX as written, rather than failing the card.
            // In a cell they throw, to be caught below.
            throwOnError: compact,
          };
          let html: string;
          try {
            html = temml.renderToString(token.tex as string, options);
          } catch {
            // Temml's own error spans several lines, which would spill out of a table row,
            // so a cell shows just the TeX as written. Some mistakes, like `x^`, throw
            // whatever the option.
            return `<span class="temml-error" style="color:#b22222">${escapeHTML(token.raw as string)}</span>`;
          }
          html = italicOperators(html);
          return display || compact ? html : breakable(html);
        },
      },
    ],
    renderer: {
      html: ({ text }) => escapeHTML(text),
      // A cloze's gap in a code span is bold, like gaps in text.
      codespan: ({ text }) => `<code>${escapeHTML(text).replace(CODE_GAP, "<strong>$1</strong>")}</code>`,
      // Images are taken out before rendering; any left (inside a link) show their alt text.
      image: ({ text }) => escapeHTML(text),
    },
  });
  return marked;
}

/** A letter used as an operator, as in `x \mathrel{R} y`, comes from Temml as
 *  `<mo mathvariant="italic">R</mo>`. WebKit puts both of that operator's spaces after
 *  it, so the letter is written in math italic instead (`𝑅`), which it spaces evenly. */
function italicOperators(html: string): string {
  return html.replace(/<mo mathvariant="italic"([^>]*)>([^<]*)<\/mo>/g, (_, attributes: string, text: string) => {
    const italic = text.replace(/[A-Za-z]/g, (letter) => {
      if (letter === "h") return "ℎ";
      const code = letter.charCodeAt(0);
      return String.fromCodePoint(code < 97 ? 0x1d434 + code - 65 : 0x1d44e + code - 97);
    });
    return `<mo${attributes}>${italic}</mo>`;
  });
}

/** Inline MathML as one `<math>` per group Temml marked, with a line break allowed between
 *  them. WebKit never breaks inside a `<math>`, so a long formula would otherwise run off
 *  the card. */
function breakable(html: string): string {
  const match = /^<math([^>]*)>([\s\S]*)<\/math>$/.exec(html);
  if (!match) return html;
  const [, attributes, body] = match;
  const groups: string[] = [];
  let depth = 0;
  let start = 0;
  for (const tag of body.matchAll(/<(\/?)mrow\b[^>]*?(\/?)>/g)) {
    if (tag[2]) continue;
    if (tag[1]) {
      depth--;
      if (depth === 0) {
        groups.push(body.slice(start, tag.index + tag[0].length));
        start = tag.index + tag[0].length;
      }
    } else {
      if (depth === 0 && body.slice(start, tag.index).trim()) return html;
      depth++;
    }
  }
  if (groups.length < 2 || depth !== 0 || body.slice(start).trim()) return html;
  return groups.map((group) => `<math${attributes}>${group}</math>`).join("<wbr>");
}

const card = renderer(false);
const cell = renderer(true);

/** Card Markdown as HTML. `compact` keeps display math on the line, for table cells. */
export function renderInline(source: string, compact = false): string {
  return (compact ? cell : card).parseInline(source) as string;
}

/** `![alt](path)` or `![alt](<path>)`; alt text may hold balanced brackets. */
const MEDIA = /!\[((?:[^\[\]]|\[[^\[\]]*\])*)\]\((?:<([^>\n]*)>|([^)\s]*))\)/g;

type Part = { text: string } | { code: string; language: string };

/** Card Markdown split into fenced code blocks and the text between them. Fences
 *  follow CommonMark, as in `core/src/parser.rs`: three or more backticks or tildes,
 *  closed by a run at least as long of the same character. An unclosed block runs to
 *  the end. */
export function splitFences(source: string): Part[] {
  const parts: Part[] = [];
  let text: string[] = [];
  let code: string[] | null = null;
  let open = { char: "", length: 0, language: "" };
  for (const line of source.split("\n")) {
    const fence = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(line);
    if (code) {
      if (fence && fence[1][0] === open.char && fence[1].length >= open.length && !fence[2].trim()) {
        parts.push({ code: code.join("\n"), language: open.language });
        code = null;
      } else {
        code.push(line);
      }
    } else if (fence && !(fence[1][0] === "`" && fence[2].includes("`"))) {
      if (text.length) parts.push({ text: text.join("\n") });
      text = [];
      code = [];
      open = { char: fence[1][0], length: fence[1].length, language: fence[2].trim().split(/\s/)[0].toLowerCase() };
    } else {
      text.push(line);
    }
  }
  if (code) parts.push({ code: code.join("\n"), language: open.language });
  else if (text.length) parts.push({ text: text.join("\n") });
  return parts;
}

/** Up to three spaces, `>` and an optional space, as in CommonMark. */
const QUOTE = /^ {0,3}> ?/;

/** A quote's first line naming a callout, `[!note]- Title`, as in Obsidian: its type,
 *  `+` or `-` when it folds, and its title. Kept in step with `callout_len` in
 *  `core/src/parser.rs`. */
const CALLOUT = /^\[!([\w-]+)\]([+-]?)(?:[ \t]+(.*))?$/;

/** A quote's Markdown as a block: a fold when it starts with a folding callout, and
 *  otherwise a quote, without the marker of a callout that doesn't fold. */
function quoteBlock(source: string): Block {
  const [first, ...rest] = source.split("\n");
  const callout = CALLOUT.exec(first);
  if (!callout) return { type: "quote", source };
  const [, kind, sign, title = ""] = callout;
  const body = rest.join("\n");
  if (!sign) return { type: "quote", source: title.trim() ? [title, ...rest].join("\n") : body };
  const name = kind[0].toUpperCase() + kind.slice(1).toLowerCase();
  return { type: "fold", title: renderInline(title.trim() || name), source: body, open: sign === "+" };
}

/** A quote's Markdown split where a callout line starts a new one, so folds side by
 *  side stay apart, as the lines of one quote. Lines in code blocks are left alone. */
function splitCallouts(source: string): string[] {
  const quotes: string[][] = [];
  let fence: { char: string; length: number } | null = null;
  for (const line of source.split("\n")) {
    const marker = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(line);
    if (fence) {
      if (marker && marker[1][0] === fence.char && marker[1].length >= fence.length && !marker[2].trim()) fence = null;
    } else if (marker && !(marker[1][0] === "`" && marker[2].includes("`"))) {
      fence = { char: marker[1][0], length: marker[1].length };
    } else if (CALLOUT.test(line) && quotes.length) {
      quotes.push([line]);
      continue;
    }
    if (quotes.length) quotes.at(-1)!.push(line);
    else quotes.push([line]);
  }
  return quotes.map((lines) => lines.join("\n"));
}

/** Text split into runs of quoted lines, with their markers taken off, and the lines
 *  between them. */
export function splitQuotes(text: string): { quote: boolean; text: string }[] {
  const runs: { quote: boolean; lines: string[] }[] = [];
  for (const line of text.split("\n")) {
    const quote = QUOTE.test(line);
    const last = runs.at(-1);
    const stripped = quote ? line.replace(QUOTE, "") : line;
    if (last?.quote === quote) last.lines.push(stripped);
    else runs.push({ quote, lines: [stripped] });
  }
  return runs.map(({ quote, lines }) => ({ quote, text: lines.join("\n") }));
}

/** Shiki with no grammars yet: each language is a chunk of its own, loaded when a card
 *  first uses it. The JavaScript engine needs no WebAssembly and works synchronously. */
const shiki = createHighlighterCoreSync({
  themes: [githubLight, githubDark],
  langs: [],
  engine: createJavaScriptRegexEngine({ forgiving: true }),
});
const loading = new Map<string, Promise<void>>();
const failed = new Set<string>();

const isLoaded = (language: string) => shiki.getLoadedLanguages().includes(language);

/** Loads the grammar for `language`, or null if it is loaded, unknown or failed to load.
 *  Once the promise settles, `highlight` can use it. */
export function loadLanguage(language: string): Promise<void> | null {
  if (!Object.hasOwn(bundledLanguages, language) || isLoaded(language) || failed.has(language)) return null;
  let promise = loading.get(language);
  if (!promise) {
    const load = bundledLanguages[language as keyof typeof bundledLanguages];
    promise = load()
      .then((grammar) => shiki.loadLanguageSync(grammar.default))
      .catch((error) => {
        failed.add(language);
        console.error(`Could not load the ${language} grammar`, error);
      });
    loading.set(language, promise);
  }
  return promise;
}

/** Around a cloze's gap inside code, where `**` could be code. Kept in step with
 *  `CODE_GAP_OPEN` and `CODE_GAP_CLOSE` in `core/src/parser.rs`. */
const CODE_GAP = /\uE001([^\uE002]*)\uE002/g;

/** Code with its gap markers taken out, and where each gap was. */
function codeGaps(source: string): { code: string; gaps: { start: number; end: number }[] } {
  const gaps: { start: number; end: number }[] = [];
  let removed = 0;
  const code = source.replace(CODE_GAP, (marked, inner: string, index: number) => {
    const start = index - removed;
    gaps.push({ start, end: start + inner.length });
    removed += marked.length - inner.length;
    return inner;
  });
  return { code, gaps };
}

/** Code as HTML, highlighted when the grammar for `language` is loaded. Each token holds
 *  its light and dark colors in `--shiki-light` and `--shiki-dark`. A cloze's gap is
 *  marked with the class `gap`. */
export function highlight(source: string, language: string): string {
  const { code, gaps } = codeGaps(source);
  if (!language || !isLoaded(language)) {
    let html = "";
    let last = 0;
    for (const { start, end } of gaps) {
      html += escapeHTML(code.slice(last, start)) + `<span class="gap">${escapeHTML(code.slice(start, end))}</span>`;
      last = end;
    }
    return html + escapeHTML(code.slice(last));
  }
  return shiki.codeToHtml(code, {
    lang: language,
    themes: { light: "github-light", dark: "github-dark" },
    defaultColor: false,
    structure: "inline",
    decorations: gaps.filter(({ start, end }) => end > start).map(({ start, end }) => ({ start, end, properties: { class: "gap" } })),
  });
}

/** Card Markdown on one line, for table cells: code blocks become code spans. */
export function oneLine(source: string): string {
  return splitFences(source)
    .map((part) => {
      if ("text" in part) {
        return part.text
          .split("\n")
          .map((line) => line.replace(/^(?: {0,3}> ?)+/, "").replace(/^\[![\w-]+\][+-]?(?=\s|$)/, ""))
          .join("\n");
      }
      const code = part.code.replace(/\s+/g, " ").trim();
      if (!code) return "";
      // A code span's backticks must outnumber any run inside it.
      const ticks = "`".repeat(Math.max(0, ...(code.match(/`+/g) ?? []).map((run) => run.length)) + 1);
      return ` ${ticks} ${code} ${ticks} `;
    })
    .join("\n")
    .replace(/\s*\n\s*/g, " ")
    .trim();
}

/** A card's Markdown as rows: text, code blocks, quotes, images, and rows of sounds. Media
 *  paths are relative to the deck file at `cardPath`. */
export function parseBlocks(source: string, cardPath: string): Block[] {
  const blocks: Block[] = [];
  for (const part of splitFences(source)) {
    if ("code" in part) {
      blocks.push({ type: "code", html: highlight(part.code, part.language), language: part.language });
    } else {
      for (const run of splitQuotes(part.text)) {
        if (!run.quote) parseMedia(run.text, cardPath, blocks);
        else if (run.text.trim()) {
          for (const quote of splitCallouts(run.text)) if (quote.trim()) blocks.push(quoteBlock(quote));
        }
      }
    }
  }
  return blocks;
}

function parseMedia(source: string, cardPath: string, blocks: Block[]) {
  const addText = (text: string) => {
    // Media sit on rows of their own, so space next to them is not needed.
    const trimmed = text.trim();
    if (trimmed) blocks.push({ type: "text", html: renderInline(trimmed) });
  };
  let rest = 0;
  for (const match of source.matchAll(MEDIA)) {
    let before = source.slice(rest, match.index);
    let end = match.index + match[0].length;
    // Drop emphasis wrapped around the media, as in a cloze answer `**![](x.png)**`.
    const starsBefore = before.length - before.replace(/\*+$/, "").length;
    const starsAfter = source.slice(end).match(/^\*+/)?.[0].length ?? 0;
    const stars = Math.min(starsBefore, starsAfter);
    before = before.slice(0, before.length - stars);
    end += stars;
    addText(before);

    const angled = match[2] !== undefined;
    const path = match[2] ?? match[3] ?? "";
    const src = resolveMedia(path, angled, cardPath);
    if (isSound(path)) {
      const last = blocks.at(-1);
      if (last?.type === "sounds") last.sounds.push({ src, path });
      else blocks.push({ type: "sounds", sounds: [{ src, path }] });
    } else {
      blocks.push({ type: "image", alt: match[1], src, path });
    }
    rest = end;
  }
  addText(source.slice(rest));
}

/** Every block in `source`, with those inside quotes and folds in place of them. With
 *  `closed`, folds that start closed are left out. */
function allBlocks(source: string, cardPath: string, closed = true): Block[] {
  return parseBlocks(source, cardPath).flatMap((block) => {
    if (block.type === "quote") return allBlocks(block.source, cardPath, closed);
    if (block.type === "fold") return closed || block.open ? allBlocks(block.source, cardPath, closed) : [];
    return [block];
  });
}

/** Every sound linked in `source`, in order, leaving out those in closed folds. */
export function soundSources(source: string, cardPath: string): string[] {
  return allBlocks(source, cardPath, false).flatMap((block) =>
    block.type === "sounds" ? block.sounds.flatMap((s) => (s.src ? [s.src] : [])) : [],
  );
}

/** Every image shown from `source`, in order. */
export function imageSources(source: string, cardPath: string): string[] {
  return allBlocks(source, cardPath).flatMap((block) => (block.type === "image" && block.src ? [block.src] : []));
}

/** URL of a media link written in a card. Paths are relative to the deck file, or to
 *  the collection root when they start `@/`, and must stay inside the collection,
 *  served from `amgi://collection/`. */
export function resolveMedia(path: string, angled: boolean, cardPath: string): string | null {
  if (/^[a-z][a-z0-9+.-]*:/i.test(path)) return path;
  // `<path>` is literal; a bare destination may be percent-encoded.
  let literal = path;
  if (!angled) {
    try {
      literal = decodeURIComponent(path);
    } catch {
      // Not valid percent-encoding, so it was meant literally.
    }
  }
  const rooted = literal.startsWith("@/");
  const parts = rooted ? [] : cardPath.split("/").slice(0, -1);
  for (const segment of (rooted ? literal.slice(2) : literal).split("/")) {
    if (segment === "" || segment === ".") continue;
    if (segment === "..") {
      if (parts.length === 0) return null;
      parts.pop();
    } else {
      parts.push(segment);
    }
  }
  return "amgi://collection/" + parts.map(encodeURIComponent).join("/");
}

/** The file name a media link points at, for labels. */
export function fileName(path: string): string {
  const name = path.split("/").pop() ?? path;
  try {
    return decodeURIComponent(name);
  } catch {
    return name;
  }
}

/** Stands in for a cloze's gap in its Markdown, so the sentence renders once. */
export const GAP = "";

/** A cloze card's gap, so the answer can replace just the gap: the card with the gap
 *  marked by `GAP`, and the gap's hint and answer as HTML. The two sides differ only
 *  there, `**[hint]**` against `**answer**`. Null if they differ some other way, or the
 *  answer is an image or sound. */
export function clozeGap(front: string, back: string): { source: string; hint: string; answer: string } | null {
  const shorter = Math.min(front.length, back.length);
  let same = 0;
  while (same < shorter && front[same] === back[same]) same++;
  let sameEnd = 0;
  while (sameEnd < shorter - same && front.at(-1 - sameEnd) === back.at(-1 - sameEnd)) sameEnd++;

  // The common ends can reach into the gap, as when the answer starts with `[`.
  const start = front.lastIndexOf("**[", same);
  const close = front.indexOf("]**", Math.max(start, front.length - sameEnd - 1));
  if (start < 0 || close < 0) return null;
  const end = close + 3;
  const after = front.slice(end);
  const answer = back.slice(start, back.length - after.length);
  if (back.slice(0, start) !== front.slice(0, start) || !back.endsWith(after)) return null;
  if (!/^\*\*[\s\S]+\*\*$/.test(answer) || answer.includes("![")) return null;

  const source = front.slice(0, start) + `**${GAP}**` + after;
  if (!renderInline(source).includes(`<strong>${GAP}</strong>`)) return null;
  return { source, hint: renderInline(front.slice(start, end)), answer: renderInline(answer) };
}
