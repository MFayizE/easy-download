# Publishing the Extension in the Microsoft Edge Store

Audience: the owner of the store account. The rules were read on 2026-12-24. Registration is free, and a review can take up to seven business days.

## Before you start

1. **Downdeck needs a public download.** The extension does nothing without the application, and reviewers must be able to test it.
2. The privacy policy needs a public address: `docs/release/extension-privacy-policy.md` in the repository, after a push.
3. Open a developer account in Microsoft Partner Center, for the program "Microsoft Edge". An individual account is enough. A company account can take weeks to be verified.
4. Build the package: `npm ci --ignore-scripts && npm run zip:chrome` in `apps/extension`. The file is `.output/dist-chrome.zip`.

## Steps in Partner Center

1. **Overview**: "Create new extension", then drop `dist-chrome.zip`.
2. **Availability**: Public, all markets.
3. **Properties**: category "Productivity". Website: the address of the repository.
4. **Privacy**: see below.
5. **Store listings**, English: description, logo and pictures from below.
6. **Publish**, with the notes for certification from below.

## Privacy page

**Single purpose:** Sends downloads from the browser to the Downdeck download manager on the same computer.

**Permissions:** copy the reasons from the table in `phase-3-store-listings.md`, section 2.

**Remote code:** No.

**Data usage:** the owner decides together with the text of the form. The extension reads addresses of downloads and, when the user allows it, login cookies. It passes them only to the application on the same computer. Nothing reaches the developer.

**Privacy policy:** the public address of `extension-privacy-policy.md`.

## Description

> **Needs the free Downdeck application on the same computer.** The extension alone does not download anything.
>
> Downdeck takes over the downloads of your browser. Click a link as usual: a small window asks where to save the file, and Downdeck loads it fast, can pause it, and goes on after a lost connection.
>
> - Works right after installation. Switch it off with one click.
> - Download button on videos, on any site. Switch it off with one click.
> - LinkGrabber: collect all links of a page and choose the ones you want.
> - Expired link? Click the download again on the page, and Downdeck goes on where it stopped.
> - If Downdeck does not run or cannot load a file, the browser loads it itself.
>
> No account, no advertisements, no tracking. Your data goes only to the application on your own computer. Copy-protected videos and YouTube are not supported.
>
> Downdeck is open source.

## Pictures

| Field | File |
| --- | --- |
| Extension logo (300 x 300) | `store/logo-300.png` |
| Screenshots (1280 x 800) | `store/1-welcome.png`, `store/2-popup.png`, `store/3-options.png`, `store/4-app.png` |

The pictures show the real pages with sample data.

## Notes for certification

> The extension needs the desktop application Downdeck, which is free: [address of the download]. No account is needed.
>
> 1. Install and start Downdeck.
> 2. In Downdeck, open Settings, Browser and video, and press "Connect…" next to Edge.
> 3. Install the extension. Its welcome page shows "Connected".
> 4. Click any download link of a file over 1 MB. Downdeck asks where to save it.
>
> The extension talks to the application only through native messaging (`io.github.mfayize.downdeck.native_host`). Without the application, it shows how to connect it, and the browser loads all files itself.

**Important:** a published copy has a new ID. Downdeck refuses it until the ID is in the application. So the first review needs one of these ways:

- upload the package as a draft first, take the ID from Partner Center if it is shown there, and publish an application with this ID before you submit, or
- submit with visibility "Hidden", add the ID after the review, and then change the listing to "Public".

## After the review

1. Put the ID into `PRODUCTION_CHROMIUM_IDS` in `crates/dm-native-host/src/ids.rs`.
2. Put the address of the page into `STORE_PAGES` in `crates/dm-native-host/src/browsers.rs`. The guide in the application then becomes a button to the store.
3. Release a new version of the application.
