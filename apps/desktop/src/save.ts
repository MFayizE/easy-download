import "./app.css";
import { mount } from "svelte";
import SavePrompt from "./SavePrompt.svelte";

const target = document.getElementById("save-root");
if (target) {
  mount(SavePrompt, { target });
}
