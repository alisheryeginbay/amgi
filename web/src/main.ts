import { mount } from "svelte";
import App from "./App.svelte";
import { post } from "./lib/app.svelte";
import "@fontsource-variable/source-serif-4/opsz.css";
import "@fontsource-variable/source-serif-4/opsz-italic.css";
import "temml/dist/Temml-Local.css";
import "./app.css";

// In a browser, sample cards stand in for the app's (`src/dev/host.ts`). Left out of the build.
if (import.meta.env.DEV && !window.webkit) await import("./dev/host");

mount(App, { target: document.getElementById("app")! });
post({ type: "ready" });
