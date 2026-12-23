# high-density-download-ui Delta Specification

## MODIFIED Requirements

### Requirement: Active-Window Memory Budget and Accessibility
With the window visible, `50,000` history rows loaded, and four active downloads, combined shell, WebView, and daemon RSS SHALL stay below `180 MB`. The UI MUST meet WCAG 2.2 AA for contrast, focus visibility, target size, and reduced motion, supporting light, dark, and forced-colors themes. The theme SHALL follow the system by default.

#### Scenario: Active RSS budget
- **WHEN** combined RSS is sampled over `60 s` in the active scenario on each Tier-1 OS
- **THEN** the maximum MUST be below `180 MB`, with the measurement and hardware recorded verbatim

#### Scenario: Contrast and focus are enforced
- **WHEN** automated checks evaluate the `24` semantic token pairs in light and dark themes (`48` checks)
- **THEN** text pairs MUST be at least `4.5:1`, focus and boundary graphics at least `3:1`, and every interactive element MUST show a visible focus ring

#### Scenario: Dark themes differ
- **WHEN** a token has a different value in the `[data-theme="dark"]` block and the `prefers-color-scheme: dark` block
- **THEN** the token test fails and names the token

#### Scenario: No forbidden visual effects
- **WHEN** the built CSS is scanned
- **THEN** it MUST contain no `backdrop-filter`, `blur(`, `linear-gradient`, or `radial-gradient`, and no remote font or script URLs

## ADDED Requirements

### Requirement: Smart Add Dialog
One input SHALL accept a link, several links, a magnet link, a pasted `curl` command, or an HLS or DASH address, and SHALL offer a button for torrent and Metalink files. Headers, checksum, allowed hosts and paused start SHALL be in a closed section. Checksum and allowed hosts MUST be shown only for `http` and `https` downloads.

#### Scenario: One bad line in a batch
- **WHEN** a batch contains one link that the daemon refuses
- **THEN** the other links are added and the dialog shows the reason next to the refused one

#### Scenario: Unsupported scheme
- **WHEN** the input is `javascript:` or `file:`
- **THEN** nothing is added and the dialog explains why

### Requirement: Seven Searchable Settings Sections
Settings SHALL have exactly seven sections: General & Appearance, Network & Speed, Routing & Automation, Browser & Media, Security & Trust, Saved Remotes, and About Downdeck. Every setting that existed before Phase 8 MUST remain reachable. Expert settings SHALL be in a closed section.

#### Scenario: Search finds a hidden setting
- **WHEN** the user searches for the name of an expert setting
- **THEN** the result opens its section and shows it

### Requirement: Empty State and First Run
An empty list SHALL show one theme-aware illustration and one clear action. A first-run card MAY offer to add a download, connect the browser extension and choose a folder. It MUST be possible to dismiss it for good, and it MUST NOT block the interface.

#### Scenario: Card dismissed
- **WHEN** the user dismisses the card and starts the application again
- **THEN** the card is not shown

### Requirement: Keyboard Shortcut Sheet
`F1` SHALL open a list of all shortcuts, and `Esc` SHALL close it and return the focus.

#### Scenario: Focus returned
- **WHEN** the sheet is closed
- **THEN** the element that had the focus before has it again
