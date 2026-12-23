# remote-web-ui Delta Specification

## MODIFIED Requirements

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

## ADDED Requirements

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
