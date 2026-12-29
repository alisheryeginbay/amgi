// What the Swift side sends. Field names match `WebPayload.swift`.
//
// The host calls `window.amgi.receive(part, json)` with `environment`, `fonts` and
// `study`, environment first, once the page posts `ready`; the page posts `Message`s to
// `webkit.messageHandlers.amgi`.
//
// The iPhone app sends `platform: "ios"` in the environment, which turns on the phone's
// layout (see `Environment.platform`), and also these, which the Mac leaves out:
// `StudyCard.intervals`, `StudyState.canUndo` and `StudyState.counts`. It handles two
// messages the Mac never gets, `undo` and `suspend`. For the layout to fit, its web view
// fills the screen edge to edge, under the status bar and home indicator (the page keeps
// clear of them with `env(safe-area-inset-*)`), with the scroll view's content inset
// adjustment off, scrolling and bouncing off (the page scrolls the card itself), and a
// background of #FCFCFC, or #212121 in dark mode, as the page's. Setting
// `keyboardDisplayRequiresUserAction` false lets a card that asks for a typed answer
// bring up the keyboard as it shows, as it takes the focus on the Mac.

export type CardKind = "basic" | "cloze";
/** Which of today's counts a card to study comes from: never studied, answered Again
 *  and not passed since, or back after days. */
export type StudyStage = "new" | "learning" | "due";

export interface StudyCard {
  id: string;
  deck: string;
  tags: string[];
  /** Deck file, relative to the collection root. */
  path: string;
  line: number;
  kind: CardKind;
  /** Markdown. */
  front: string;
  /** Markdown. */
  back: string;
  stage: StudyStage;
  /** The answer to type before it shows, as Markdown; null unless the card asks for one. */
  typed?: string | null;
  /** The field that answer comes from, such as `Word`, which the typing box names. */
  typedField?: string | null;
  /** The hint of a typed gap, `[=answer|hint]`, which the typing box shows. */
  typedHint?: string | null;
  /** The next intervals for Again, Hard, Good and Easy, as the core's `formatInterval`
   *  writes them (`10m`, `1d`, `1.5mo`), shown under the phone's rating buttons. Sent
   *  only by the iPhone app; the Mac shows its own buttons. */
  intervals?: string[] | null;
}

export interface StudyState {
  card: StudyCard | null;
  revealed: boolean;
  autoplay: boolean;
  /** Whether a key made the last change, which then shows without animating. */
  instant: boolean;
  /** Whether the progress bar shows. */
  progress: boolean;
  /** Whether the card is previewed rather than studied: no stage or progress shows, it
   *  can't be answered, and Space leaves it once its answer shows. */
  preview: boolean;
  /** Answers given today. */
  reviewed: number;
  /** Cards still to study today: due, learning and new. */
  remaining: number;
  /** The last answer made its card a leech; `id` is new for each one. */
  leech: LeechNotice | null;
  /** iPhone only. Whether an answer can be taken back, which enables the Undo button. */
  canUndo?: boolean;
  /** iPhone only. Today's counts by where cards come from, shown at the top as
   *  "12 due · 3 learning · 5 new". Left out, the page shows `remaining` instead. */
  counts?: StudyCounts | null;
}

/** What's left to study today. */
export interface StudyCounts {
  due: number;
  learning: number;
  new: number;
}

export interface LeechNotice {
  id: number;
  /** Times the card has been forgotten. */
  lapses: number;
  /** Whether it was suspended for it. */
  suspended: boolean;
}

export interface Environment {
  /** The Mac's first CJK language, which picks how Han characters are drawn. */
  han?: "ko" | "ja" | "zh-hans" | "zh-hant";
  /** The keys that rate Again, Hard, Good and Easy, lowercase, from the config file. */
  answerKeys: string[];
  /** Which app shows the page. `ios` turns on the phone layout: the page draws its own
   *  counts, Undo and More buttons at the top and Show Answer and the four ratings at the
   *  bottom, taps the card to show the answer, and keeps clear of the safe areas. Left
   *  out, or `mac`, the page is as on the Mac, whose window draws those natively. */
  platform?: Platform;
}

export type Platform = "mac" | "ios";

/** What showed an answer or rated a card. */
export type Input = "key" | "pointer";

/** What the page sends back. */
export type Message =
  | { type: "ready" }
  | { type: "reveal"; via: Input }
  | { type: "answer"; rating: 1 | 2 | 3 | 4; via: Input }
  /** Leave a preview. */
  | { type: "done" }
  /** iPhone only: take back the last answer, as ⌘Z does on the Mac. Sent from the Undo
   *  button, only while `canUndo`. The host shows that card again with its answer. */
  | { type: "undo" }
  /** iPhone only: suspend the card on screen, as ⌘S does on the Mac, and go on to the
   *  next. Sent from the More menu. */
  | { type: "suspend"; card: string };
