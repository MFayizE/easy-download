import { mount } from "svelte";
import { reloadIfOutdated } from "../../src/lib/freshCode";
import "../../src/styles/base.css";
import App from "./App.svelte";

void reloadIfOutdated().catch(() => {});

const target = document.getElementById("app");
if (target) {
  mount(App, { target });
}
