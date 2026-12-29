<script lang="ts">
  import Study from "./study/Study.svelte";
  import { app } from "./lib/app.svelte";

  $effect(() => {
    if (app.environment.han) document.documentElement.dataset.han = app.environment.han;
    else delete document.documentElement.dataset.han;
  });

  // `ios` turns on the phone layout, in `app.css` and the study components.
  $effect(() => {
    if (app.environment.platform === "ios") document.documentElement.dataset.platform = "ios";
    else delete document.documentElement.dataset.platform;
  });

  // CJK font packs arrive as they finish downloading. One that arrives while CJK text
  // shows waits for the next card, so text never changes font while it's being read. Linked before the page updates, the new text starts in the new font.
  const CJK = /[\p{Script=Han}\p{Script=Hangul}\p{Script=Hiragana}\p{Script=Katakana}]/u;
  const linked = new Set<string>();
  let shown = "";
  $effect.pre(() => {
    const view = app.study?.card?.id ?? "";
    const moved = view !== shown;
    shown = view;
    const waiting = app.fonts.filter((href) => !linked.has(href));
    if (!waiting.length) return;
    if (!moved && app.study && CJK.test(document.getElementById("app")?.textContent ?? "")) return;
    for (const href of waiting) {
      const link = document.createElement("link");
      link.rel = "stylesheet";
      link.href = href;
      document.head.append(link);
      linked.add(href);
    }
  });
</script>

{#if app.study}
  <Study />
{/if}
