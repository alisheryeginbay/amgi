<script lang="ts">
  import Icon from "../components/Icon.svelte";
  import { post } from "../lib/app.svelte";

  /** The phone's top bar, under the status bar: today's counts, then Replay when the
   *  card has sounds, Undo, and More with Suspend. The Mac draws these in its window. */
  let {
    counts,
    canUndo,
    card,
    sounds,
    onreplay,
  }: { counts: string; canUndo: boolean; card: string | null; sounds: boolean; onreplay: () => void } = $props();

  let menuOpen = $state(false);

  // A menu left open closes when its card goes, so it never suspends the next one.
  $effect(() => {
    card;
    menuOpen = false;
  });

  function suspend() {
    menuOpen = false;
    if (card) post({ type: "suspend", card });
  }

  function onkeydown(event: KeyboardEvent) {
    if (menuOpen && event.key === "Escape") {
      menuOpen = false;
      event.preventDefault();
    }
  }
</script>

<svelte:window {onkeydown} />

<header>
  <span class="counts">{counts}</span>
  <div class="buttons">
    {#if card && sounds}
      <button class="icon" aria-label="Replay Audio" onclick={onreplay}>
        <Icon name="speaker" size={20} />
      </button>
    {/if}
    <button class="icon" aria-label="Undo Answer" disabled={!canUndo} onclick={() => post({ type: "undo" })}>
      <Icon name="undo" size={20} />
    </button>
    {#if card}
      <button
        class="icon"
        class:open={menuOpen}
        aria-label="More"
        aria-haspopup="menu"
        aria-expanded={menuOpen}
        onclick={() => (menuOpen = !menuOpen)}
      >
        <Icon name="ellipsis" size={20} />
      </button>
    {/if}
  </div>
</header>

{#if menuOpen}
  <!-- Tapping anywhere else closes the menu, and does nothing else. -->
  <button class="backdrop" aria-label="Close menu" tabindex="-1" onclick={() => (menuOpen = false)}></button>
  <div class="menu" role="menu">
    <button role="menuitem" onclick={suspend}>
      <Icon name="pause" size={20} />
      Suspend Card
    </button>
  </div>
{/if}

<style>
  /* Over the card as it scrolls up, which fades out beneath it. */
  header {
    position: fixed;
    inset: 0 0 auto;
    z-index: 2;
    display: flex;
    align-items: center;
    gap: 8px;
    height: calc(var(--safe-top) + var(--bar-height));
    padding: var(--safe-top) calc(var(--safe-right) + 8px) 0 calc(var(--safe-left) + 16px);
    background: linear-gradient(var(--window-background) calc(100% - 12px), transparent);
    -webkit-touch-callout: none;
  }

  .counts {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    color: var(--secondary-label);
    font-size: var(--font-subhead);
    font-variant-numeric: tabular-nums;
  }

  .buttons {
    display: flex;
  }

  button {
    border: none;
    background: none;
    padding: 0;
    -webkit-touch-callout: none;
  }

  /* 44 points, Apple's smallest comfortable target. */
  .icon {
    display: grid;
    place-items: center;
    width: 44px;
    height: 44px;
    border-radius: 50%;
    color: var(--label);
    transition: background 0.15s;
  }

  .icon:active:not(:disabled),
  .icon.open {
    background: var(--fill);
  }

  .icon:disabled {
    color: var(--tertiary-label);
  }

  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 3;
    cursor: default;
  }

  .menu {
    position: fixed;
    z-index: 4;
    top: calc(var(--safe-top) + var(--bar-height) - 2px);
    right: calc(var(--safe-right) + 12px);
    min-width: 200px;
    padding: 6px;
    border-radius: 14px;
    background: var(--card-background);
    box-shadow: var(--card-shadow);
    transform-origin: top right;
    animation: open 0.16s var(--ease-out);
  }

  .menu button {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    min-height: 44px;
    padding: 0 12px;
    border-radius: 9px;
    font-size: var(--font-body);
    text-align: left;
  }

  .menu button:active {
    background: var(--fill);
  }

  @keyframes open {
    from {
      opacity: 0;
      transform: scale(0.94);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .menu {
      animation: none;
    }
  }
</style>
