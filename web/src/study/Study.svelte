<script lang="ts" module>
  /** The last leech noticed, kept across remounts so the same notice never shows twice. */
  let lastLeechId = 0;
</script>

<script lang="ts">
  import { onDestroy, untrack } from "svelte";
  import { cubicOut } from "svelte/easing";
  import Flashcard from "./Flashcard.svelte";
  import PhoneBar from "./PhoneBar.svelte";
  import PhoneControls from "./PhoneControls.svelte";
  import Icon from "../components/Icon.svelte";
  import { app, commands, post } from "../lib/app.svelte";
  import { player } from "../lib/audio.svelte";
  import { imageSources, soundSources } from "../lib/markdown";
  import { countsLine, isPhone, tapShowsAnswer } from "../lib/phone";
  import type { LeechNotice, StudyCard, StudyState } from "../lib/types";

  // A new card waits for its images, so it shows whole instead of growing as they
  // arrive. The last card stays up meanwhile, but no longer than this.
  const IMAGE_WAIT = 100;

  let shown = $state.raw<StudyState | null>(untrack(() => app.study));
  /** Whether a new card is waiting for its images; keys wait with it. */
  let pending = false;
  let ticket = 0;
  /** The images being loaded, held so they stay cached until the card shows. */
  let preloaded: HTMLImageElement[] = [];

  function preload(src: string) {
    const image = new Image();
    image.src = src;
    preloaded.push(image);
    return image.decode().catch(() => {});
  }

  $effect(() => {
    const next = app.study;
    const mine = ++ticket;
    untrack(() => {
      const card = next?.card;
      // The card on screen changing, such as revealed, has its images already.
      const sources =
        card && card.id !== shown?.card?.id
          ? [...new Set([...imageSources(card.front, card.path), ...imageSources(card.back, card.path)])]
          : [];
      if (sources.length === 0) {
        pending = false;
        shown = next;
        return;
      }
      pending = true;
      preloaded = [];
      const wait = new Promise((resolve) => setTimeout(resolve, IMAGE_WAIT));
      Promise.race([Promise.all(sources.map(preload)), wait]).then(() => {
        if (mine !== ticket) return;
        pending = false;
        shown = next;
      });
    });
  });

  const card = $derived(shown?.card ?? null);
  const revealed = $derived(shown?.revealed ?? false);
  const instant = $derived(shown?.instant ?? false);

  /** Today's share studied: answers given, out of those and the cards still to study. */
  const reviewed = $derived(shown?.reviewed ?? 0);
  const total = $derived(reviewed + (shown?.remaining ?? 0));
  const progress = $derived(total > 0 ? reviewed / total : 0);
  const preview = $derived(shown?.preview ?? false);
  const showProgress = $derived((shown?.progress ?? true) && !preview);

  /** On an iPhone the page draws the controls the Mac's window has: see `Environment.platform`. */
  const phone = $derived(isPhone(app.environment));
  const counts = $derived(countsLine(shown?.counts, shown?.remaining ?? 0));
  const hasSounds = $derived(card ? soundSources(card.front, card.path).length + soundSources(card.back, card.path).length > 0 : false);

  /** On the phone, a tap on the card shows its answer, as Show Answer does. */
  function tapCard(event: MouseEvent) {
    if (!card || revealed || pending) return;
    if (!tapShowsAnswer(event.target as Element | null, getSelection()?.toString() ?? "")) return;
    post({ type: "reveal", via: "pointer" });
  }

  // WebKit on iOS shows `:active` on a tap only with a touch listener on the page.
  $effect(() => {
    if (!phone) return;
    const none = () => {};
    document.addEventListener("touchstart", none, { passive: true });
    return () => document.removeEventListener("touchstart", none);
  });

  // A leech is noted beside the next card's stage for a few seconds, once: the app
  // keeps sending it until the next answer, so a notice that has faded stays gone.
  const LEECH_SHOWN_MS = 6000;
  let leech = $state.raw<LeechNotice | null>(null);
  let leechTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    const next = app.study?.leech ?? null;
    untrack(() => {
      if (!next) {
        clearTimeout(leechTimer);
        leech = null;
        return;
      }
      if (next.id <= lastLeechId) return;
      lastLeechId = next.id;
      clearTimeout(leechTimer);
      leech = next;
      leechTimer = setTimeout(() => (leech = null), LEECH_SHOWN_MS);
    });
  });
  onDestroy(() => clearTimeout(leechTimer));

  /** Where the card on screen comes from, as the counts above name it. */
  const stages = {
    new: { label: "New", icon: "sparkle" },
    learning: { label: "Learning", icon: "retry" },
    due: { label: "Due", icon: "clock" },
  } as const;

  // Each card is dealt anew, even the same card again, rather than fading back to its
  // question in place. New intervals for the card on screen keep it where it is.
  let dealt = 0;
  let lastId = "";
  let lastRevealed = false;
  const deal = $derived.by(() => {
    const id = card?.id ?? "";
    if (id !== lastId || (lastRevealed && !revealed)) dealt++;
    lastId = id;
    lastRevealed = revealed;
    return dealt;
  });

  // The next card replaces the last at once, so their text never shows through each
  // other, and fades in quickly: even the same card again visibly changes.
  function dealIn(_node: HTMLElement) {
    return { duration: 120, easing: cubicOut, css: (t: number) => `opacity: ${t}` };
  }

  // The next card starts from its top, even after a long card was scrolled.
  let scroller: HTMLElement;
  $effect(() => {
    deal;
    untrack(() => scroller && (scroller.scrollTop = 0));
  });

  /** Sounds on the side showing, and those the answer adds to the question. */
  function sounds(card: StudyCard, revealed: boolean) {
    const front = soundSources(card.front, card.path);
    if (!revealed) return { shown: front, added: front };
    const back = soundSources(card.back, card.path);
    // A cloze's answer is the whole card again; a basic one shows both sides.
    const shown = card.kind === "cloze" ? back : [...front, ...back];
    return { shown, added: back.filter((src) => !front.includes(src)) };
  }

  /** What the side showing adds; a replay falls back to every sound shown. */
  function playSounds(replay = false) {
    if (!card) return player.stop();
    const { shown, added } = sounds(card, revealed);
    const list = replay && added.length === 0 ? shown : added;
    if (list.length) player.play(list);
    else player.stop();
  }

  // Play a card's sounds when it appears, then the answer's when it is revealed. New
  // intervals for the same card, or turning autoplay on, play nothing.
  let played = "";
  $effect(() => {
    const key = card ? `${card.id} ${revealed}` : "";
    if (key === played) return;
    played = key;
    untrack(() => (shown?.autoplay && key ? playSounds() : player.stop()));
  });

  const replay = () => playSounds(true);
  const forwarded = (event: Event) => handleKey((event as CustomEvent<string>).detail);
  commands.addEventListener("replay", replay);
  commands.addEventListener("key", forwarded);
  onDestroy(() => {
    commands.removeEventListener("replay", replay);
    commands.removeEventListener("key", forwarded);
    player.stop();
  });

  /** Space shows the answer, the answer keys (1–4 unless the config file says otherwise)
   *  rate the card, R replays its sounds; in a preview, Space then leaves it. The app
   *  forwards these keys while focus is elsewhere, so they work without the page taking
   *  focus. */
  function handleKey(key: string): boolean {
    if (!card || pending) return false;
    key = key.toLowerCase();
    if (key === " " && !revealed) {
      post({ type: "reveal", via: "key" });
    } else if (key === " " && preview) {
      post({ type: "done" });
    } else if (app.environment.answerKeys.includes(key) && revealed && !preview) {
      const rating = (app.environment.answerKeys.indexOf(key) + 1) as 1 | 2 | 3 | 4;
      post({ type: "answer", rating, via: "key" });
    } else if (key === "r") {
      replay();
    } else {
      return false;
    }
    return true;
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.metaKey || event.ctrlKey || event.altKey || event.repeat) return;
    // Keys typed into a typed answer are its text.
    if (event.target instanceof HTMLInputElement) return;
    if (handleKey(event.key)) event.preventDefault();
  }
</script>

<svelte:window {onkeydown} />

{#if phone}
  <PhoneBar {counts} canUndo={shown?.canUndo ?? false} card={card?.id ?? null} sounds={hasSounds} onreplay={replay} />
{/if}

<main bind:this={scroller} class:phone>
  {#if card}
    <div class="pile">
      {#if showProgress}
        <div
          class="progress"
          role="progressbar"
          aria-label="Studied today"
          aria-valuemin={0}
          aria-valuemax={total}
          aria-valuenow={reviewed}
          title="{reviewed} of {total} studied today"
        >
          <div class="bar" style:transform="scaleX({progress})"></div>
        </div>
      {/if}
      {#if preview}
        <div class="status preview" title="Previewing a card: answering it is left for when it comes up">
          <Icon name="eye" size={14} />
          Preview
        </div>
      {:else}
      <div class="status {card.stage}">
        <Icon name={stages[card.stage].icon} size={14} />
        {stages[card.stage].label}
        {#if leech}
          <span class="leech" title="Leeches are cards you keep forgetting, which usually need rewording or splitting. `amgi search is:leech` lists them; ⌘Z takes the answer back.">
            <Icon name="warning" size={14} />
            <span class="leech-text">
              {leech.suspended ? "Suspended the last card, a leech" : "The last card is a leech"}: forgotten {leech.lapses === 1 ? "once" : `${leech.lapses} times`}
            </span>
          </span>
        {/if}
      </div>
      {/if}
      <!-- The sheet stays put while what's on it is dealt anew, so it never blinks. -->
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <!-- A shortcut for the phone's Show Answer button, which is the one to reach by other means. -->
      <div class="sheet" onclick={phone ? tapCard : undefined}>
        {#key deal}
          <div class="stage" in:dealIn>
            <Flashcard {card} {revealed} {instant} onreveal={() => post({ type: "reveal", via: "pointer" })} />
          </div>
        {/key}
      </div>
    </div>
  {:else if phone}
    <div class="caught-up">
      <Icon name="check" size={28} />
      <h1>All caught up</h1>
      <p>Nothing left to study right now.</p>
    </div>
  {/if}
</main>

{#if phone && card}
  <PhoneControls card={card.id} {revealed} {preview} intervals={card.intervals} />
{/if}

<style>
  /* Room above for the toolbar and below for the answer buttons floating there. */
  main {
    display: flex;
    flex-direction: column;
    height: 100%;
    overflow-y: auto;
    /* No scroll bar, so the card stays centered and a long answer doesn't nudge it
       sideways. WebKit reserves room for one only on the right, even with
       `scrollbar-gutter: stable both-edges`. A trackpad or wheel still scrolls. */
    scrollbar-width: none;
    padding: 64px 40px 104px;
  }

  /* On the phone: clear of the bars at the top and bottom and of the safe areas, with
     less room at the sides. Momentum scrolling ends at the edge rather than bouncing the
     bars along. */
  main.phone {
    padding: calc(var(--safe-top) + var(--bar-height) + 4px) calc(var(--safe-right) + 16px)
      calc(max(var(--safe-bottom), 16px) + var(--controls-height) + 32px) calc(var(--safe-left) + 16px);
    overscroll-behavior: contain;
  }

  /* Nothing to study: in the middle of the screen, as the Mac's window shows it. */
  .caught-up {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    flex: 1;
    gap: 6px;
    padding-bottom: var(--bar-height);
    color: var(--secondary-label);
    text-align: center;
  }

  .caught-up h1 {
    margin: 6px 0 0;
    color: var(--label);
    font-size: var(--font-title);
    font-weight: 600;
  }

  .caught-up p {
    margin: 0;
  }

  /* The card sits at the top, centered across, and grows downward. */
  .pile {
    display: grid;
    width: min(560px, 100%);
    margin: 0 auto;
  }

  /* The card's sheet, lifted off the window; rounded to sit with the glass answer
     buttons below it. */
  .sheet {
    min-width: 0;
    border-radius: 14px;
    background: var(--card-background);
    box-shadow: var(--card-shadow);
  }

  /* Today's progress, a thin track above the card. */
  .progress {
    height: 4px;
    margin-bottom: 10px;
    border-radius: 2px;
    background: var(--fill-strong);
    overflow: hidden;
  }

  /* The card's stage, between the progress bar and the card; only its icon is in color. */
  .status {
    display: flex;
    align-items: center;
    gap: 5px;
    margin-bottom: 10px;
    font-size: var(--font-callout);
    user-select: none;
    cursor: default;
  }

  .status :global(svg) {
    flex-shrink: 0;
  }

  .status.new :global(svg) {
    color: var(--blue);
  }

  .status.learning :global(svg) {
    color: var(--red);
  }

  .status.due :global(svg) {
    color: var(--green);
  }

  .status.preview :global(svg) {
    color: var(--accent);
  }

  .leech {
    display: flex;
    align-items: center;
    gap: 5px;
    margin-left: auto;
    min-width: 0;
    color: var(--secondary-label);
    animation: fade-in 0.2s var(--ease-out);
  }

  /* A narrow window cuts the notice short rather than wrapping it under the stage. */
  .leech-text {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .status .leech :global(svg) {
    color: var(--yellow);
  }

  @keyframes fade-in {
    from {
      opacity: 0;
    }
  }

  .bar {
    height: 100%;
    background: var(--accent);
    transform-origin: left;
    transition: transform 0.3s var(--ease-out);
  }

  @media (prefers-reduced-motion: reduce) {
    .bar {
      transition: none;
    }

    .leech {
      animation: none;
    }
  }
</style>
