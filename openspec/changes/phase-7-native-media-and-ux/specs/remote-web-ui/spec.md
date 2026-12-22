# remote-web-ui Delta Specification

## MODIFIED Requirements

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

## ADDED Requirements

### Requirement: Installable Without a Service Worker
The Web UI SHALL provide a static web app manifest with a name, start URL, scope, display mode, and `192` px and `512` px icons, so that supporting browsers can install it. It MUST NOT register a service worker or store pages for offline use. The manifest MUST contain no host name, user data or token.

#### Scenario: Browser accepts the manifest
- **WHEN** a Chromium browser loads the UI over trusted HTTPS
- **THEN** it reports the page as installable, with no CSP violation

#### Scenario: Service worker forbidden
- **WHEN** the source or the built files contain a service worker registration
- **THEN** the web security check fails

### Requirement: Location-Independent URLs
The Web UI SHALL work at the root and below a base path, behind proxies that keep the prefix and proxies that remove it. All asset, API and event URLs MUST be resolved relative to the page. The daemon MUST NOT rewrite the HTML, and rule `W-9` (one same-origin request site) MUST continue to hold.

#### Scenario: Both proxy styles
- **WHEN** browser tests run at `/`, below `/ezdl/` with a proxy that keeps the prefix, and below `/ezdl/` with one that removes it
- **THEN** sign-in, the list, actions and live events work in all three

#### Scenario: Missing final slash
- **WHEN** a browser opens `/ezdl` with `--base-path /ezdl`
- **THEN** it is redirected to `/ezdl/` on the same origin

### Requirement: Password Manager Support
The sign-in form SHALL use a standard password field with `autocomplete="current-password"` and a user name field that lets a password manager save an entry. The key MUST NOT be written to browser storage, a URL or the page after sign-in.

#### Scenario: Saved entry filled
- **WHEN** a password manager fills the form and the user submits it
- **THEN** sign-in succeeds, and the key field is cleared

#### Scenario: Storage rule still holds
- **WHEN** the web security checks run
- **THEN** no use of `localStorage`, `sessionStorage` or `document.cookie` is found
