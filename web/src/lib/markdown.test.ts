import assert from "node:assert/strict";
import { test } from "node:test";
import { clozeGap, GAP, highlight, imageSources, loadLanguage, oneLine, parseBlocks, renderInline, soundSources, splitFences } from "./markdown.ts";

test("finds the gap a cloze's answer fills", () => {
  const gap = clozeGap("The capital of **[…]** is Paris.", "The capital of **France** is Paris.");
  assert.equal(gap?.source, `The capital of **${GAP}** is Paris.`);
  assert.equal(gap?.hint, "<strong>[…]</strong>");
  assert.equal(gap?.answer, "<strong>France</strong>");
});

test("finds a gap whose hint or answer shares characters with its edges", () => {
  const gap = clozeGap(String.raw`\[1\] is **[\[i\]]** and more.`, String.raw`\[1\] is **[first]** and more.`);
  assert.equal(gap?.source, `\\[1\\] is **${GAP}** and more.`);
  assert.equal(gap?.answer, "<strong>[first]</strong>");
});

test("leaves image answers to a whole-card swap", () => {
  assert.equal(clozeGap("![](a.png) is **[…]**", "![](a.png) is **![](b.png)**"), null);
});

test("leaves sides that differ elsewhere to a whole-card swap", () => {
  assert.equal(clozeGap("A **[…]** b", "Z **x** b"), null);
});

test("splits fenced code blocks from text", () => {
  const source = "Some code:\n```Python extra\ndef f():\n\n    return [1]\n```\nafter\n~~~\n```\nunclosed";
  assert.deepEqual(splitFences(source), [
    { text: "Some code:" },
    { code: "def f():\n\n    return [1]", language: "python" },
    { text: "after" },
    { code: "```\nunclosed", language: "" },
  ]);
  assert.deepEqual(splitFences("inline ```code``` stays"), [{ text: "inline ```code``` stays" }]);
});

test("highlights once a language is loaded, and escapes until then", async () => {
  assert.equal(highlight("x <- '<b>'", "r"), "x &lt;- &#39;&lt;b&gt;&#39;");
  await loadLanguage("r");
  assert.equal(loadLanguage("r"), null);
  const html = highlight("x <- 1 # one\ny", "r");
  assert.match(html, /<span style="--shiki-light:#[0-9A-F]+;--shiki-dark:#[0-9A-F]+[^"]*"> # one<\/span>/i);
  assert.match(html, /<br>/);
  // Aliases load too; unknown languages stay plain.
  await loadLanguage("py");
  assert.match(highlight("def f(): pass", "py"), /--shiki-light/);
  assert.equal(loadLanguage("nonsense"), null);
  assert.equal(highlight("<b>", "nonsense"), "&lt;b&gt;");
});

test("puts code blocks on one line for table cells", () => {
  assert.equal(oneLine("Q\n```r\nx <- `a`\n\ny\n```\nend"), "Q `` x <- `a` y `` end");
});

test("marks a cloze's gap in code", async () => {
  await loadLanguage("r");
  const html = highlight('library("\uE001[…]\uE002")\nx', "r");
  assert.match(html, /class="gap">\[…\]<\/span>/);
  assert.doesNotMatch(html, /[\uE001\uE002]/);
  assert.equal(highlight("a \uE001<b>\uE002 c", ""), 'a <span class="gap">&lt;b&gt;</span> c');
  assert.equal(renderInline("`f(\uE001x\uE002)`"), "<code>f(<strong>x</strong>)</code>");
});

test("lists a side's images, leaving out sounds and paths outside the collection", () => {
  const source = "A tree\n![oak](oak.png)\n![](birdsong.mp3)\n![](../../outside.png)";
  assert.deepEqual(imageSources(source, "plants/trees.md"), ["amgi://collection/plants/oak.png"]);
});

test("reads paths starting `@/` from the collection root", () => {
  const source = "![](@/media/oak.png)\n![](@/../outside.png)";
  assert.deepEqual(imageSources(source, "cards/plants/trees.md"), ["amgi://collection/media/oak.png"]);
});

test("writes a letter used as an operator in math italic, so it spaces evenly", () => {
  const html = renderInline("$x \\mathrel{R} y$ and $a \\mathbin{h} b$");
  assert.ok(html.includes(`<mo lspace="0.2778em" rspace="0.2778em">𝑅</mo>`));
  assert.ok(html.includes(">ℎ</mo>"));
  assert.ok(!html.includes("mathvariant"));
});

test("keeps a formula with a mistake on one line in table cells", () => {
  const cell = renderInline(oneLine("Area\n$$$\nx^2 + y\n$$$\nof a square"), true);
  assert.ok(!cell.includes("pre-line"));
  assert.ok(!cell.includes("\n"));
  assert.ok(cell.includes(`<span class="temml-error" style="color:#b22222">$$$ x^2 + y $$</span>`));
  // On the card itself, the error keeps Temml's message.
  assert.ok(renderInline("$\\frac{$").includes("ParseError"));
  // Temml throws on some mistakes even when asked not to.
  assert.equal(renderInline("$x^$"), `<span class="temml-error" style="color:#b22222">$x^$</span>`);
});

test("puts lines starting `>` in a quote, with the markers taken off", () => {
  const blocks = parseBlocks("Before\n> First line\n>Second **line**\n>\n>> Nested\nAfter", "deck.md");
  assert.deepEqual(blocks.map((block) => block.type), ["text", "quote", "text"]);
  assert.deepEqual(blocks[1], { type: "quote", source: "First line\nSecond **line**\n\n> Nested" });
  assert.deepEqual(parseBlocks("> Nested", "deck.md")[0], { type: "quote", source: "Nested" });
  // Escaped, or indented as code, it stays text.
  assert.equal(parseBlocks("\\> Not a quote", "deck.md")[0].type, "text");
  assert.equal(parseBlocks("    > Not a quote", "deck.md")[0].type, "text");
});

test("reads code and media inside a quote", () => {
  const source = "> ```js\n> let x = 1;\n> ```\n> ![](a.mp3)";
  const inner = parseBlocks(source, "deck.md")[0];
  if (inner.type !== "quote") throw new Error("not a quote");
  assert.deepEqual(parseBlocks(inner.source, "deck.md").map((block) => block.type), ["code", "sounds"]);
  assert.deepEqual(soundSources(source, "deck.md"), ["amgi://collection/a.mp3"]);
});

test("leaves out quote markers on one line", () => {
  assert.equal(oneLine("> Quoted\n>> twice"), "Quoted twice");
  assert.equal(oneLine("> [!note]- Why\n> Because"), "Why Because");
});

test("folds a quote that starts `[!type]-` or `[!type]+` under its first line", () => {
  assert.deepEqual(parseBlocks("> [!note]- Why **this**?\n> Because.", "deck.md")[0], {
    type: "fold",
    title: "Why <strong>this</strong>?",
    source: "Because.",
    open: false,
  });
  // Without a title, the type names it.
  assert.deepEqual(parseBlocks("> [!tip]+\n> More", "deck.md")[0], { type: "fold", title: "Tip", source: "More", open: true });
  // A callout that doesn't fold is a quote without the marker.
  assert.deepEqual(parseBlocks("> [!note] Heads up\n> Text", "deck.md")[0], { type: "quote", source: "Heads up\nText" });
  assert.deepEqual(parseBlocks("> [!note]\n> Text", "deck.md")[0], { type: "quote", source: "Text" });
  assert.deepEqual(parseBlocks("> [!note]x", "deck.md")[0], { type: "quote", source: "[!note]x" });
});

test("keeps folds side by side apart, and folds inside folds", () => {
  const blocks = parseBlocks("> [!note]- A\n> one\n> [!note]- B\n> two", "deck.md");
  assert.deepEqual(blocks, [
    { type: "fold", title: "A", source: "one", open: false },
    { type: "fold", title: "B", source: "two", open: false },
  ]);
  // A quote that a fold follows ends there.
  assert.deepEqual(parseBlocks("> plain\n> [!tip]+ C\n> three", "deck.md").map((block) => block.type), ["quote", "fold"]);
  // A fold inside one stays inside it.
  const outer = parseBlocks("> [!note]- Outer\n> a\n>> [!note]- Inner\n>> b", "deck.md");
  assert.equal(outer.length, 1);
  if (outer[0].type !== "fold") throw new Error("not a fold");
  assert.deepEqual(parseBlocks(outer[0].source, "deck.md").map((block) => block.type), ["text", "fold"]);
  // In code, it's code.
  assert.equal(parseBlocks("> ```\n> [!note]- x\n> ```", "deck.md")[0].type, "quote");
});

test("plays no sounds from a closed fold", () => {
  assert.deepEqual(soundSources("> [!note]-\n> ![](a.mp3)", "deck.md"), []);
  assert.deepEqual(soundSources("> [!note]+\n> ![](a.mp3)", "deck.md"), ["amgi://collection/a.mp3"]);
  assert.deepEqual(imageSources("> [!note]-\n> ![](a.png)", "deck.md"), ["amgi://collection/a.png"]);
});

test("shows a shortcut written `++…++` as keys, modifiers in macOS order", () => {
  const keys = (glyphs: string[]) => `<span class="keys">${glyphs.map((g) => `<kbd>${g}</kbd>`).join("")}</span>`;
  assert.equal(renderInline("Undo: ++cmd+z++"), `Undo: ${keys(["⌘", "Z"])}`);
  assert.equal(renderInline("++Shift+Cmd+K++"), keys(["⇧", "⌘", "K"]));
  assert.equal(renderInline("++ctrl+cmd+f++ or ++esc++"), `${keys(["⌃", "⌘", "F"])} or ${keys(["⎋"])}`);
  assert.equal(renderInline("++⌘+plus++ and ++f12++"), `${keys(["⌘", "+"])} and ${keys(["F12"])}`);
  // In a cloze's gap.
  assert.equal(renderInline("**++opt+tab++**"), `<strong>${keys(["⌥", "⇥"])}</strong>`);
});

test("leaves `++` that isn't a shortcut as text", () => {
  assert.equal(renderInline("C++ and C++"), "C++ and C++");
  assert.equal(renderInline("C++/C++"), "C++/C++");
  assert.equal(renderInline("++cmd+nonsense++"), "++cmd+nonsense++");
  assert.equal(renderInline("\\++cmd+z++"), "++cmd+z++");
  assert.equal(renderInline("`++cmd+z++`"), "<code>++cmd+z++</code>");
});
