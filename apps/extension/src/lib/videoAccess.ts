import { browser } from "wxt/browser";
import { ask } from "./ask";

/**
 * Switches the button on videos on. The access to the sites comes with the installation, but a person can
 * take it away in the browser, so this asks for it again. Call it at once
 * in the handler of a click: the browser shows its question only then. The question can close the popup,
 * so the setting must not wait for the answer.
 */
export async function allowVideoButton(): Promise<boolean> {
  const granted = browser.permissions.request({ origins: ["<all_urls>"] });
  await ask({ type: "toggle_video_button", enabled: true });
  return await granted;
}
