import "./styles/tokens.css";
import { mount } from "svelte";
import DropBasketHost from "./DropBasketHost.svelte";

const target = document.getElementById("basket-root");
if (target) {
  mount(DropBasketHost, { target });
}
