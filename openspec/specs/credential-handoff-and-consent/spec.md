# credential-handoff-and-consent Specification

## Purpose

Specify default-deny, explicit-consent, ephemeral handoff of cookies (and strictly opt-in `Authorization`) from the browser to the daemon, with exact URL/cookie-store scoping, host-side header sanitization, no persistence of secrets, and no private-window handling.

## Requirements

### Requirement: Default-Deny Credential Handoff
The extension SHALL send no `Cookie` or `Authorization` header unless the user has consented: `Cookie` only for hosts on the user's trusted-host list or via an explicit per-action choice (context-menu "including my login cookies", or a LinkGrabber/Refresh checkbox); `Authorization` never by default and only for hosts the user explicitly opted into capture, still requiring a per-download confirmation. `Referer`, `User-Agent`, and `Accept-Language` need no consent and no capture.

#### Scenario: Public download carries no credentials
- **WHEN** an eligible download starts for a host that is not trusted and no per-action consent exists
- **THEN** the `enqueue` item MUST contain no `Cookie` or `Authorization` header and `consent` MUST be `{cookies:false, authorization:false}`

#### Scenario: Authentication failure falls back and offers trust
- **WHEN** the daemon job fails with an authentication-like error
- **THEN** the browser download MUST continue untouched and the popup MUST offer "Trust this host" for future downloads

#### Scenario: Authorization is not captured by default
- **WHEN** no host is opted into `Authorization` capture
- **THEN** no `onSendHeaders` listener MUST exist and no `Authorization` value MUST reach the host

### Requirement: Exact-Scope Cookie Retrieval
Cookies SHALL be read with `cookies.getAll({ url, storeId })` for the exact effective download URL only after the optional `cookies` permission is granted and consent exists. The store SHALL be resolved on Firefox from `item.cookieStoreId` first, then from the originating tab's `cookieStoreId`, and on Chromium from the originating tab via `cookies.getAllCookieStores()`; if the store cannot be determined no cookies MUST be sent.

#### Scenario: Firefox container is honored
- **WHEN** a Firefox download item carries `cookieStoreId`
- **THEN** cookies MUST be read from exactly that store and from no other

#### Scenario: Unknown store sends nothing
- **WHEN** the store cannot be resolved
- **THEN** the request MUST proceed without cookies and any resulting failure MUST fail open

#### Scenario: Cookies never persist
- **WHEN** cookies are retrieved for a hand-off
- **THEN** they MUST NOT be written to `storage.local`, `storage.sync`, `storage.session`, logs, or any DOM, and the reference MUST be dropped immediately after the port message is posted

### Requirement: Host-Side Header Sanitization
`downdeck-native-host` SHALL rebuild the header map from scratch, allowing only `Cookie` (when `consent.cookies`), `Authorization` (when `consent.authorization`), `User-Agent`, `Accept`, and `Accept-Language`; every other header MUST be dropped and counted. An item with a control byte, a non-ASCII value, a duplicate name (case-insensitive), or a limit violation MUST be rejected whole. `Referer` MUST be sent only as the validated typed `referrer_url`.

#### Scenario: Framing headers are dropped
- **WHEN** an item supplies `Range`, `Accept-Encoding`, `Content-Length`, `Host`, `Transfer-Encoding`, `Proxy-Authorization`, or `Origin`
- **THEN** they MUST NOT reach the daemon and the response MUST report the dropped count

#### Scenario: Header injection is rejected
- **WHEN** a header value contains `\r\n` or `\0`, or names differ only by case (`Cookie` and `cookie`)
- **THEN** the item MUST be rejected with `header_rejected` and nothing MUST be enqueued

#### Scenario: Consent flag gates the header
- **WHEN** an item includes a `Cookie` header but `consent.cookies` is `false`
- **THEN** the header MUST be dropped

#### Scenario: Limits are enforced
- **WHEN** an item has more than `5` headers, a `Cookie` over `8 KiB`, total headers over `16 KiB`, or a non-token header name
- **THEN** the item MUST be rejected with `header_rejected`

### Requirement: Ephemeral Daemon Handling and Cross-Origin Stripping
Credentials SHALL exist only in daemon memory for the job lifetime, MUST NOT be persisted to SQLite, and MUST be dropped by `dm-net` on any cross-origin redirect hop; the host and extension MUST NOT log header values or URLs.

#### Scenario: Cross-origin redirect drops credentials
- **WHEN** an origin redirects a credentialed download to a different scheme, host, or port
- **THEN** the redirected request MUST NOT carry `Cookie` or `Authorization`

#### Scenario: Nothing secret is persisted
- **WHEN** a credentialed download completes and the SQLite database and logs are scanned
- **THEN** the header values MUST NOT appear in either

### Requirement: Trusted-Host List Stores Only Hosts
The trusted-host list SHALL contain exact host strings (with an optional include-subdomains flag) in `storage.local` and no secrets, SHALL be user-editable in Options, and adding a host MUST request the optional `cookies` permission on a user gesture.

#### Scenario: Trusting requires a gesture and permission
- **WHEN** the user clicks "Trust this host"
- **THEN** the extension MUST call `permissions.request` from that click handler and add the host only if granted

#### Scenario: List contents are inert
- **WHEN** `storage.local` is dumped
- **THEN** it MUST contain only settings, host strings, and flags, and no cookie-shaped keys or values

### Requirement: No Private-Window Handling
The extension SHALL declare `incognito: "not_allowed"` and additionally refuse any item with `incognito: true`, so private downloads never reach the permanent daemon history.

#### Scenario: Private download is invisible
- **WHEN** a download starts in a private window
- **THEN** the extension MUST NOT observe it and the daemon MUST receive no job or history row for it

### Requirement: Credential Privacy Disclosure
Store listings and the Options page SHALL state what is sent, to which local component, and when; Firefox SHALL declare `data_collection_permissions.required: ["none"]` with a reviewer note that the add-on talks only to a user-installed local application and never to a remote server.

#### Scenario: Disclosure matches behavior
- **WHEN** the release checklist is reviewed
- **THEN** it MUST include the exact permission justifications, the AMO reviewer note, and confirmation that no remote endpoint exists in the built extension
