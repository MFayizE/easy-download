# remote-web-ui Specification

## Purpose

Defines `apps/web`, the same-origin Web UI embedded in the daemon behind the default-off `web-ui` feature: strict CSP, cookie-session login, zero client-side secret storage, supply-chain and size gates.

## Requirements

### Requirement: Same-Origin Embedded Web UI Behind an Opt-In Feature
The daemon MUST serve `apps/web` assets only when built with feature `web-ui` (default off) and only on the authenticated remote listener, from the same origin as the API. The daemon MUST send no CORS headers. The only accepted browser origin is the one set by `--public-origin`, matched exactly, never `*` or `null`.

#### Scenario: Default build serves no UI
- **WHEN** a default-feature daemon receives a request for `/`
- **THEN** no embedded asset is served

#### Scenario: Wildcard origin impossible
- **WHEN** a TLS listener is started with `--public-origin` set to `*` or `null`
- **THEN** startup fails with a configuration error

### Requirement: Strict CSP and Security Headers
UI responses MUST carry `Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'` and `Cross-Origin-Opener-Policy: same-origin`. UI and API responses MUST carry `X-Content-Type-Options: nosniff` and `Referrer-Policy: no-referrer`; API responses MUST carry `Cache-Control: no-store`.

#### Scenario: CSP header exact
- **WHEN** the UI shell is requested
- **THEN** the CSP header equals the locked string, with no `data:`, `unsafe-eval` or remote origin

#### Scenario: No remote assets
- **WHEN** the built UI is scanned
- **THEN** it references no CDN, remote font or analytics URL

#### Scenario: Daemon and web check agree
- **WHEN** the CSP in the daemon and the string checked by rule `W-8` differ
- **THEN** CI fails

### Requirement: Zero Client-Side Secret Persistence
The UI MUST send the API key once to `POST /v1/auth/session`, rely afterwards only on the `HttpOnly` cookie, keep the CSRF value in JS memory, and MUST NOT use `localStorage`, `sessionStorage`, `document.cookie` or place tokens in any URL.

#### Scenario: Static gate rejects storage APIs
- **WHEN** `check-web-security.mjs` finds `localStorage`, `sessionStorage` or `document.cookie` in sources
- **THEN** rule `W-3` fails the build

#### Scenario: State-changing requests carry CSRF
- **WHEN** the UI issues a `POST`, `PUT` or `DELETE`
- **THEN** it includes `X-Downdeck-CSRF`, and rule `W-9` fails on any `fetch` outside the single CSRF-aware call site

### Requirement: Pinned, Audited, Reproducible Web Supply Chain
`apps/web` MUST use exact-pinned Svelte `5.61.1`, Vite `8.4.4`, TypeScript `~6.0.3`, Vitest `5.1.2`, with its own lockfile, `npm ci --ignore-scripts`, no `@tauri-apps/*`, a `tokens.css` identical to the Desktop one, a `supply-chain-risk-auditor` report on the real lockfile, and a byte-reproducible build.

#### Scenario: Security gate with negative fixtures
- **WHEN** `check-web-security.mjs` runs `checkAll()`
- **THEN** every rule `W-1`…`W-9` has a failing negative fixture and the real tree passes

#### Scenario: Reproducible build
- **WHEN** `apps/web` is built twice from a clean tree
- **THEN** the output SHA-256 hashes are identical

### Requirement: Web Budgets and Peers View
The built UI MUST stay within JS gzip `<= 120 KB`, CSS gzip `<= 20 KB` and embedded assets `<= 400 KB`, and MUST show a read-only peers/webseed view backed by `GET /v1/downloads/{id}/peers`.

#### Scenario: Budget enforced
- **WHEN** `web-ci` measures the build
- **THEN** it fails if any budget is exceeded

#### Scenario: Peers view redacts addresses remotely
- **WHEN** a remote caller opens the peers view
- **THEN** it shows counts and webseed hosts only, not peer IP addresses

### Requirement: Installable Without a Service Worker
The Web UI SHALL provide a static web app manifest with a name, start URL, scope, display mode, `192` px and `512` px icons with purpose `any`, and a separate opaque `512` px icon with purpose `maskable`, so that supporting browsers can install it. It MUST NOT register a service worker or store pages for offline use. The manifest MUST contain no host name, user data or token.

#### Scenario: Browser accepts the manifest
- **WHEN** a Chromium browser loads the UI over trusted HTTPS
- **THEN** it reports the page as installable, with no CSP violation

#### Scenario: Service worker forbidden
- **WHEN** the source or the built files contain a service worker registration
- **THEN** the web security check fails

#### Scenario: Maskable icon cropped to a circle
- **WHEN** a launcher crops the maskable icon to its central circle of `80` percent
- **THEN** the whole symbol stays visible

### Requirement: Location-Independent URLs
The Web UI SHALL work at the root and below a base path, behind proxies that keep the prefix and proxies that remove it. All asset, API and event URLs MUST be resolved relative to the page. The daemon MUST NOT rewrite the HTML, and rule `W-9` (one same-origin request site) MUST continue to hold.

#### Scenario: Both proxy styles
- **WHEN** browser tests run at `/`, below `/downdeck/` with a proxy that keeps the prefix, and below `/downdeck/` with one that removes it
- **THEN** sign-in, the list, actions and live events work in all three

#### Scenario: Missing final slash
- **WHEN** a browser opens `/downdeck` with `--base-path /downdeck`
- **THEN** it is redirected to `/downdeck/` on the same origin

### Requirement: Password Manager Support
The sign-in form SHALL use a standard password field with `autocomplete="current-password"` and a user name field that lets a password manager save an entry. The key MUST NOT be written to browser storage, a URL or the page after sign-in.

#### Scenario: Saved entry filled
- **WHEN** a password manager fills the form and the user submits it
- **THEN** sign-in succeeds, and the key field is cleared

#### Scenario: Storage rule still holds
- **WHEN** the web security checks run
- **THEN** no use of `localStorage`, `sessionStorage` or `document.cookie` is found

### Requirement: Phone and Tablet Layout
Below `720 px` the Web UI SHALL show its filters in a horizontal strip and MUST keep every queue action reachable. Touch targets there MUST be at least `36 px` high.

#### Scenario: Filter on a phone
- **WHEN** the UI is `390 px` wide
- **THEN** every filter can be reached, and the page itself does not scroll sideways

### Requirement: Confirmation Before Removal
The Web UI MUST ask for confirmation before it removes a download.

#### Scenario: Confirmation cancelled
- **WHEN** the user cancels
- **THEN** no request is sent and the focus returns to the button
