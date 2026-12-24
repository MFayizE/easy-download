import { browser } from "wxt/browser";
import { defineUnlistedScript } from "wxt/utils/define-unlisted-script";
import { startVideoButton } from "../src/lib/videoButton";
import { isYouTube } from "../src/lib/videoOffer";

/** The background page registers this file only while the person wants the button and allows the sites. */
export default defineUnlistedScript(() => {
  // It comes twice into a tab that is open while the button is switched off and on.
  const world = globalThis as { downdeckVideoButton?: boolean };
  if (world.downdeckVideoButton || isYouTube(location.hostname)) return;
  world.downdeckVideoButton = true;

  const stop = startVideoButton(async (message) => {
    // A new version of the extension leaves this script behind without a background page.
    if (!browser.runtime?.id) {
      stop();
      return undefined;
    }
    return await browser.runtime.sendMessage(message);
  });
});
