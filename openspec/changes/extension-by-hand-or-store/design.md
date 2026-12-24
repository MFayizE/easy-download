# Design: The Extension by Hand or from a Store

Audience: maintainers and the Architect. This file explains why; the specs say what.

## 1. Decisions

| # | Decision | Why | Rejected |
| --- | --- | --- | --- |
| D-1 | A second fixed key, `manual/manual-public-key.txt`, and `MANUAL_EXTENSION_IDS`. | The development ID stays out of release builds, and its gate does not change. | The development key: its ID also belongs to builds with development code. |
| D-2 | The carried copy is the production build with `key` added to the manifest. The gate compares both manifests. | There is one extension to review and test. | A build mode of its own. |
| D-3 | `build.rs` embeds the files. The application writes them into its data folder when the user asks for it. | The folder is needed in a place that stays. An AppImage has none, and in an application of macOS nobody can open it. | Resources of the bundle: every `cargo build` would need the extension first. |
| D-4 | Without a build of the extension, the application does not offer it. `DOWNDECK_REQUIRE_EXTENSION` makes this an error. | Developers and test jobs can build the application alone. | A placeholder. |
| D-5 | The guide shows the address of the page for copying. | Browsers open no internal page for another program. | Starting the browser with the address. |
| D-6 | The extension compares the version in its code with the version in the manifest, and loads itself again once. | Measured with Chromium 161: after new files and a restart, the browser takes the new manifest and pages, but goes on running the old background script. | Asking the user to press "Reload". |
| D-7 | At its start, the application brings the lists of allowed extensions in existing manifests up to date. | A browser that was connected with an earlier version would refuse the new ID. | Asking the user to connect again. |

## 2. Security

- The public key is in the repository, so another extension can take the same ID. For that, somebody has to add it in developer mode by hand. An extension from a store has the same weakness, because its key can be read from its package. Whoever can do this can also change the browser in other ways.
- The host still accepts only compiled-in IDs and checks its caller before it reads anything.
- The private half of the key was never written to a disk. Nobody can sign a package with this ID.
- The files come from the application. The folder belongs to the user, and a program of the same user can change it, as it can change every extension that was added by hand.
- The web view sends no path. It gets the path of the folder for display and for the clipboard.

## 3. Known limits

- Browsers remind the user of developer mode, and switch the extension off when developer mode is off.
- Organisations can block developer mode.
- While a browser is open during an update, the old background script runs until the browser restarts or the user opens the popup.
- A test build with an unchanged version number does not trigger the reload.
- When a store listing exists later, a user with both extensions has to remove one.
- Uninstalling the application leaves the folder, like the other data.
