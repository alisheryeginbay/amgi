/** A study session played out in the browser, for trying the page without the app:
 *  what `host.ts` sends the page and does with what the page sends back. Only built in
 *  development (`import.meta.env.DEV`), never into the app. */

import type { Message, StudyCard, StudyCounts, StudyState } from "../lib/types";

export interface Session {
  /** Cards still to study, the one on screen first. */
  queue: StudyCard[];
  revealed: boolean;
  reviewed: number;
  /** The queue and count before each answer, latest last, for undo. */
  history: { queue: StudyCard[]; reviewed: number }[];
  /** Cards suspended, which an undo doesn't bring back. */
  suspended: string[];
  /** Whether sounds play as a card shows. */
  autoplay: boolean;
}

export function start(cards: StudyCard[], { revealed = false, autoplay = false } = {}): Session {
  return { queue: cards, revealed: revealed && cards.length > 0, reviewed: 0, history: [], suspended: [], autoplay };
}

/** The session after the page sends `message`, as the app would answer it. */
export function receive(session: Session, message: Message): Session {
  const [card, ...rest] = session.queue;
  switch (message.type) {
    case "reveal":
      return card ? { ...session, revealed: true } : session;
    case "answer": {
      if (!card || !session.revealed) return session;
      // Again brings the card back later today, as learning.
      const queue = message.rating === 1 ? [...rest, { ...card, stage: "learning" as const }] : rest;
      return {
        ...session,
        queue,
        revealed: false,
        reviewed: session.reviewed + 1,
        history: [...session.history, { queue: session.queue, reviewed: session.reviewed }],
      };
    }
    case "undo": {
      const last = session.history.at(-1);
      if (!last) return session;
      const queue = last.queue.filter((c) => !session.suspended.includes(c.id));
      return {
        ...session,
        queue,
        // The card answered shows again with its answer, ready to be rated anew, unless
        // it has been suspended since.
        revealed: queue[0]?.id === last.queue[0]?.id,
        reviewed: last.reviewed,
        history: session.history.slice(0, -1),
      };
    }
    case "suspend":
      if (!card || card.id !== message.card) return session;
      return { ...session, queue: rest, revealed: false, suspended: [...session.suspended, card.id] };
    case "done":
    case "ready":
      return session;
  }
}

/** What's left today by stage, as the app counts it. */
export function counts(queue: StudyCard[]): StudyCounts {
  const ids = (stage: StudyCard["stage"]) => new Set(queue.filter((c) => c.stage === stage).map((c) => c.id)).size;
  return { due: ids("due"), learning: ids("learning"), new: ids("new") };
}

export function studyState(session: Session): StudyState {
  return {
    card: session.queue[0] ?? null,
    revealed: session.revealed,
    autoplay: session.autoplay,
    instant: false,
    progress: true,
    preview: false,
    reviewed: session.reviewed,
    remaining: session.queue.length,
    leech: null,
    canUndo: session.history.length > 0,
    counts: counts(session.queue),
  };
}
