<script lang="ts">
  import { post } from "../lib/app.svelte";
  import { RATINGS } from "../lib/phone";

  /** The phone's answer buttons, in the thumb's reach at the bottom: Show Answer, then
   *  the four ratings with their next intervals; a preview has Done in their place.
   *  The Mac draws these as glass buttons in its window. */
  let {
    card,
    revealed,
    preview,
    intervals,
  }: { card: string; revealed: boolean; preview: boolean; intervals: string[] | null | undefined } = $props();

  // A second tap landing just after the buttons change, as from a double tap, would act
  // on what replaced them: rate the answer it just showed, or show the next card's.
  const SETTLE_MS = 350;
  let settled = 0;
  $effect(() => {
    card;
    revealed;
    settled = performance.now() + SETTLE_MS;
  });
  const ready = () => performance.now() >= settled;

  function reveal() {
    if (ready()) post({ type: "reveal", via: "pointer" });
  }

  function answer(rating: 1 | 2 | 3 | 4) {
    if (ready()) post({ type: "answer", rating, via: "pointer" });
  }

  function done() {
    if (ready()) post({ type: "done" });
  }
</script>

<footer>
  {#if revealed && preview}
    <button class="wide" onclick={done}>Done</button>
  {:else if revealed}
    <div class="ratings">
      {#each RATINGS as { rating, label }, i (rating)}
        <button class="rating" onclick={() => answer(rating)}>
          <span class="label">{label}</span>
          {#if intervals?.[i]}
            <span class="interval">{intervals[i]}</span>
          {/if}
        </button>
      {/each}
    </div>
  {:else}
    <button class="wide" onclick={reveal}>Show Answer</button>
  {/if}
</footer>

<style>
  /* Fixed above the home indicator; the card scrolls beneath and fades out under it. */
  footer {
    position: fixed;
    inset: auto 0 0;
    z-index: 2;
    padding: 16px calc(var(--safe-right) + 16px) max(var(--safe-bottom), 16px) calc(var(--safe-left) + 16px);
    background: linear-gradient(transparent, var(--window-background) 16px);
    -webkit-touch-callout: none;
  }

  .ratings {
    display: grid;
    grid-template-columns: repeat(4, 1fr);
    gap: 8px;
    max-width: 560px;
    margin: 0 auto;
  }

  button {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 1px;
    min-width: 0;
    height: var(--controls-height);
    padding: 0 4px;
    border: none;
    border-radius: 14px;
    background: var(--card-background);
    box-shadow: var(--card-shadow);
    color: var(--label);
    font-size: var(--font-body);
    font-weight: 500;
    transition:
      transform 0.12s var(--ease-out),
      background 0.12s;
    -webkit-touch-callout: none;
  }

  button:active {
    transform: scale(0.97);
    background: color-mix(in srgb, var(--card-background), var(--label) 6%);
  }

  .wide {
    width: 100%;
    max-width: 560px;
    margin: 0 auto;
  }

  .label,
  .interval {
    max-width: 100%;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .interval {
    color: var(--secondary-label);
    font-size: var(--font-callout);
    font-weight: 400;
    font-variant-numeric: tabular-nums;
  }

  @media (prefers-reduced-motion: reduce) {
    button {
      transition: none;
    }
  }
</style>
