# Phase 3 Store Listing Drafts & Reviewer Notes

> **Status:** Draft ready for Milestone 3.5 review (confirm Q10 wording with Mozilla AMO before public listing).  
> **Privacy commitment:** Downdeck collects **zero** telemetry, operates **strictly locally** with the companion desktop app / daemon on the user's own device, and never transmits browsing history, URLs, or cookies to any remote service.

---

## 1. Store Listing Copy

### Chrome Web Store / Microsoft Edge Add-ons

- **Name:** `Downdeck — Local Download Manager Bridge`
- **Summary (<= 132 chars):** `Send downloads, captured page links, and refreshed links securely to your local Downdeck desktop app.`
- **Description:**
  Downdeck connects your browser to the open-source Downdeck desktop application (`downdeck-daemon`) installed on your own computer.
  - **Automatic capture** (works after installation, switched off with one click) — leaves `POST` form exports, incognito downloads, and one-time URLs untouched.
  - **LinkGrabber** — right-click a page or selection to collect links on demand, filter by type/extension/regex, expand numeric sequences, and send batches to Downdeck.
  - **1-Click Smart Expired-Link Refresh** — resume expired signed downloads by re-downloading the link and verifying integrity before cancelling the browser copy.
  - **Zero telemetry** — no remote code, no cloud servers, no tracking.

### Firefox Add-ons (AMO)

- **Add-on ID:** `downdeck@mfayize.github.io`
- **Minimum Firefox:** `140.0` (Desktop) / `142.0` (Android, required for `data_collection_permissions`)
- **License:** `MIT OR Apache-2.0`
- **Data Collection Declaration:** `browser_specific_settings.gecko.data_collection_permissions.required: ["none"]`
- **Reviewer Note (Q10 disclosure):**
  This extension communicates **exclusively** with a user-installed local Native Messaging host (`io.github.mfayize.downdeck.native_host` / `downdeck-native-host`) running on the same device. No data is transmitted to the developer or any third party. Cookies are **never** stored, logged, or requested unless the user explicitly enables cookie handoff for a trusted host or clicks the per-action *"Download including login cookies"* / *"Include login cookies"* option. Reproducible build instructions are included inside `sources-firefox.zip` (`downdeck-extension/BUILD.md`).

---

## 2. Permission Justification Table

| Permission | Kind | Justification |
| :--- | :--- | :--- |
| `downloads` | Required | Detect started downloads, pause/cancel/erase only *after* local native host confirms handoff, and offer the recent-5 picker for Smart Refresh. |
| `nativeMessaging` | Required | Communicate exclusively with the user-registered local `io.github.mfayize.downdeck.native_host` stdio bridge. |
| `storage` | Required | Store user preferences (`storage.local`) and ephemeral session state (`storage.session`: method cache, armed refresh, one-time LinkGrabber capture key). Zero cookies/tokens/secrets are persisted. |
| `contextMenus` | Required | Provide right-click actions (*Download*, *Download with cookies*, *Capture page links*, *Capture selected links*, *Refresh expired download*). |
| `activeTab` | Required | One-shot access to the active tab *only* when the user clicks Capture or invokes the context menu. |
| `scripting` | Required | Inject a bundled, static, read-only collector function in the isolated world under `activeTab`, and register the download button on videos which the user can switch off. The manifest declares no `content_scripts`. |
| `alarms` | Required | Periodic lightweight health probe (`>= 60 s`) that disconnects immediately when idle. |
| `webRequest` | Required | Observe request HTTP methods (`GET` vs `POST` / redirect taint) so form exports and non-idempotent requests are never intercepted, and find videos. |
| `cookies` | Optional | Read cookies strictly at send time for user-trusted hosts or explicit per-action consent. Never persisted or logged. |
| `<all_urls>` | Required host | Shows the download button on videos on any site, and lets `webRequest` find videos. The browser warns about it at installation. The user can switch the button off or take the access away. |

---

## 3. Manual Cross-Browser Verification Checklist

- [ ] **Google Chrome (Developer Mode):** Load unpacked `.output/chrome-mv3-dev`, run `downdeck native-host install --browser chrome --yes`, verify `connectNative`, LinkGrabber capture, Smart Refresh, and uninstall cleanup.
- [ ] **Microsoft Edge:** Automated in `apps/extension/e2e/m34-e2e.mjs` & `e2e/m35-e2e.mjs`.
- [ ] **Brave:** Automated in `apps/extension/e2e/m34-e2e.mjs` & `e2e/m35-e2e.mjs`.
- [ ] **Firefox Desktop (`>= 140.0`):** Load signed/temporary `.output/firefox-mv3`, verify `downdeck@mfayize.github.io` manifest (`allowed_extensions`), `cookieStoreId` container isolation, keep-alive/idle port behavior (Spike S1), and Windows console flash check (Spike S2/S9).
- [ ] **Install warnings screenshot capture:** Capture permission prompts on Chrome/Edge/Firefox during store submission prep.
