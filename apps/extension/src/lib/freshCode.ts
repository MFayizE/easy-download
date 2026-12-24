import { browser } from "wxt/browser";
import { version } from "../../package.json";

const KEY = "reloadedForVersion";

/**
 * An extension that was added from a folder gets new files with an update of the application, but the
 * browser goes on running the old background script, even after a restart. This code then has another
 * version than the manifest, and the extension loads itself again. Only once for each pair of versions,
 * so that files that do not belong together cannot make it do so for ever. With an extension from a
 * store the versions are always the same.
 *
 * Returns whether the extension is about to stop.
 */
export async function reloadIfOutdated(own: string = version): Promise<boolean> {
  const found = browser.runtime.getManifest().version;
  if (found === own) return false;
  const pair = [own, found].sort().join(" ");
  const stored = await browser.storage.local.get(KEY);
  if (stored[KEY] === pair) return false;
  await browser.storage.local.set({ [KEY]: pair });
  browser.runtime.reload();
  return true;
}
