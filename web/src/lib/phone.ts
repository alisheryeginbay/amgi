/** The iPhone's layout: what it shows that the Mac's window draws natively. */

import type { Environment, StudyCounts } from "./types";

/** Whether the page draws the phone's controls, as the host says, never guessed from
 *  the screen's size: a narrow Mac window stays a Mac window. */
export function isPhone(environment: Environment): boolean {
  return environment.platform === "ios";
}

/** Today's counts as the Mac's header writes them: "12 due · 3 learning · 5 new", the
 *  learning count only when there are some. Without counts, what's left in all. */
export function countsLine(counts: StudyCounts | null | undefined, remaining: number): string {
  if (!counts) return `${remaining} left`;
  return [`${counts.due} due`, counts.learning > 0 ? `${counts.learning} learning` : null, `${counts.new} new`]
    .filter(Boolean)
    .join(" · ");
}

export const RATINGS = [
  { rating: 1, label: "Again" },
  { rating: 2, label: "Hard" },
  { rating: 3, label: "Good" },
  { rating: 4, label: "Easy" },
] as const;

/** Elements in a card that a tap uses itself, rather than to show the answer. */
const OWN_TAPS = "a, button, input, textarea, select, summary, label, [contenteditable]";

/** Whether a tap on the card should show its answer: not one on a link, sound, fold or
 *  typing box, and not one that ends a long press selecting text to copy. */
export function tapShowsAnswer(target: { closest(selector: string): unknown } | null, selection: string): boolean {
  if (selection !== "") return false;
  return !target?.closest(OWN_TAPS);
}
