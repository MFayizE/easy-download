import { browser } from "wxt/browser";
import { defineUnlistedScript } from "wxt/utils/define-unlisted-script";
import { SKIP_MESSAGE } from "../src/lib/skipKey";

/** Alt and a click leave the next download to the browser. The background page registers this file. */
export default defineUnlistedScript(() => {
  // It comes twice into a tab that is open while capture is switched off and on.
  const world = globalThis as { downdeckSkipKey?: boolean };
  if (world.downdeckSkipKey) return;
  world.downdeckSkipKey = true;

  window.addEventListener(
    "click",
    (event) => {
      // The page can make clicks of its own. A new version of the extension leaves this script behind.
      if (!event.isTrusted || !event.altKey || !browser.runtime?.id) return;
      void browser.runtime.sendMessage({ type: SKIP_MESSAGE }).catch(() => {});
    },
    { capture: true, passive: true },
  );
});
