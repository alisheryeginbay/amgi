/** Stands in for the app when the page is opened in a browser (`cd web && bun --bun vite`),
 *  with sample cards, so the page can be tried and its layouts checked without building
 *  the app. Loaded only in development and only outside the app's web view (`main.ts`).
 *
 *  Query parameters:
 *  - `platform=mac` shows the Mac's layout; the default is the phone's, `ios`, as the Mac's
 *    answer buttons are drawn by its window, not the page.
 *  - `safe` makes room for an iPhone's notch and home indicator, which browsers don't have.
 *  - `card=N` starts at the Nth sample card, from 1; `reveal` starts with its answer.
 *  - `empty` starts with nothing left to study.
 *  - `big` sets the text a size up, as Dynamic Type would. */

import type { Message, Platform, StudyCard } from "../lib/types";
import { receive, start, studyState, type Session } from "./session";

const tone = new URL("./tone.wav", import.meta.url).href;
const triangle = new URL("./triangle.svg", import.meta.url).href;

function card(id: string, front: string, back: string, extra: Partial<StudyCard> = {}): StudyCard {
  return {
    id,
    deck: "Samples",
    tags: [],
    path: "cards/samples.md",
    line: 1,
    kind: "basic",
    front,
    back,
    stage: "due",
    intervals: ["10m", "2d", "4d", "9d"],
    ...extra,
  };
}

const SAMPLES: StudyCard[] = [
  card("water", "What is the boiling point of water at sea level?", "100 °C, or 212 °F", {
    stage: "new",
    intervals: ["1m", "6m", "10m", "3d"],
  }),
  card(
    "ocean",
    "The **[…]** is the largest and deepest ocean on Earth.",
    "The **Pacific** is the largest and deepest ocean on Earth.",
    { kind: "cloze" },
  ),
  card(
    "reverse",
    "How do you reverse a list in place in Python?",
    "Call its `reverse` method:\n\n```python\nnumbers = [1, 2, 3, 4, 5]\nnumbers.reverse()  # numbers is now [5, 4, 3, 2, 1], changed in place rather than copied\n```",
    { intervals: ["10m", "1.5h", "3d", "1.2mo"] },
  ),
  card("triangle", `Which shape is this?\n\n![A blue shape](${triangle})`, "A triangle: three sides and three angles"),
  card("note", `Which note is this? ![](${tone})`, "A, at 440 Hz", { stage: "learning", intervals: ["1m", "5m", "1d", "2d"] }),
  card("circle", "What is the area of a circle of radius $r$?", "$$A = \\pi r^2$$\n\nFor $r = 2$, that is $4\\pi \\approx 12.57$.", {
    intervals: ["10m", "18d", "1.4mo", "3.3mo"],
  }),
  card("capital", "What is the capital of Japan?", "Tokyo", { typed: "Tokyo", typedField: "Capital", stage: "new" }),
  card("undo", "Which shortcut takes back the last action in most Mac apps?", "++cmd+z++"),
  card(
    "photosynthesis",
    "What does photosynthesis turn into sugar?",
    "Carbon dioxide and water, using the energy of sunlight. Oxygen is given off as a by-product.\n> [!note]- Where it happens\n> In the chloroplasts of plant cells, mostly in the leaves.",
    { intervals: ["10m", "2.5y", "4.1y", "6.8y"] },
  ),
];

const params = new URLSearchParams(location.search);
const platform: Platform = params.get("platform") === "mac" ? "mac" : "ios";
const first = Math.max(0, Number(params.get("card") ?? 1) - 1);
const cards = params.has("empty") ? [] : [...SAMPLES.slice(first), ...SAMPLES.slice(0, first)];
let session: Session = start(cards, { revealed: params.has("reveal") });

if (params.has("safe")) {
  // An iPhone 16's insets, in points, in portrait.
  const root = document.documentElement.style;
  root.setProperty("--safe-top", "59px");
  root.setProperty("--safe-bottom", "34px");
}
if (params.has("big")) document.documentElement.style.fontSize = "21px";

function send(part: "study" | "environment", value: unknown) {
  window.amgi.receive(part, JSON.stringify(value));
}

window.webkit = {
  messageHandlers: {
    amgi: {
      postMessage(message: Message) {
        console.debug("page →", message);
        // As from the app, after the page's own event has been handled.
        setTimeout(() => {
          if (message.type === "ready") {
            send("environment", { answerKeys: ["1", "2", "3", "4"], platform });
          }
          session = receive(session, message);
          send("study", studyState(session));
        });
      },
    },
  },
};

// ⌘Z and ⌘S, which the app catches on the Mac.
addEventListener("keydown", (event) => {
  if (!event.metaKey || event.repeat) return;
  const key = event.key.toLowerCase();
  const card = session.queue[0];
  if (key !== "z" && !(key === "s" && card)) return;
  event.preventDefault();
  window.webkit!.messageHandlers.amgi.postMessage(key === "z" ? { type: "undo" } : { type: "suspend", card: card.id });
});
