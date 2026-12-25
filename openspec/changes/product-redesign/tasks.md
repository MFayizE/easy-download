# Tasks: Product Redesign

## 1. System

- [x] 1.1 Tokens, shared controls and contrast of the deck. Verify: `npx vitest run scripts src/lib/styles.test.ts` in `apps/desktop`, `npm run tokens:parity` in `apps/web` and `apps/extension`.
- [x] 1.2 `docs/design/MASTER.md`.

## 2. Desktop application

- [x] 2.1 Shell, list and view bar. Verify: `npx vitest run src/App.test.ts`.
- [x] 2.2 Details, dialogs and settings. Verify: `npx vitest run`.
- [x] 2.3 Layout, focus, forced colours and reduced motion in a real browser at 720, 1200 and 1440 px, in both themes. Verify: `npm run smoke`.

## 3. Web page

- [x] 3.1 Layout, deck, phone layout and live counts. Verify: `npx vitest run`, `npm run size`, `npm run security`.
- [x] 3.2 Against a real daemon, at the root and behind both kinds of proxy. Verify: `node run.mjs` in `e2e`.

## 4. Browser extension

- [x] 4.1 Popup, settings, welcome page and link page. Verify: `npx vitest run`, `npm run security`.
- [x] 4.2 With a real browser and connector. Verify: `node e2e/m35-e2e.mjs`, `node e2e/m45-e2e.mjs`, `node e2e/m72-e2e.mjs`.

## 5. Daemon

- [x] 5.1 Filters by several states, date and size. Verify: `cargo test -p dm-db -p dm-ipc -p dm-daemon`.

## 6. Release checks

- [ ] 6.1 All jobs of the CI.
- [ ] 6.2 Memory and scrolling of the packaged application on all systems (needs the machines of the owner).
- [ ] 6.3 Review by the Architect.
