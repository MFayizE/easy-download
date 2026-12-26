import "./app.css";
import { mount } from "svelte";
import ProgressWindow from "./ProgressWindow.svelte";

const target = document.getElementById("progress-root");
if (target) {
  mount(ProgressWindow, { target });
}
