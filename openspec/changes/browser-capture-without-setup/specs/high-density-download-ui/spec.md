## MODIFIED Requirements

### Requirement: Silent Toast-Only Mode and Floating Drop Basket
With Silent Mode on, download events SHALL NOT raise, focus, or restore any window and MUST surface only as coalesced OS notifications; this includes the window that asks where to save a browser download. The optional always-on-top Drop Basket SHALL accept dropped URLs and text, MUST be created on demand and destroyed when disabled, and MUST forward only validated URL strings to the backend.

#### Scenario: Silent mode never steals focus
- **WHEN** a download completes while Silent Mode is on and another application has focus
- **THEN** that application MUST keep focus and no app window MUST appear, with at most one coalesced notification per `2 s`

#### Scenario: Silent mode asks for no folder
- **WHEN** a browser download starts while Silent Mode is on
- **THEN** no window MUST appear and the file MUST go to its normal folder

#### Scenario: Drop basket rejects non-URLs
- **WHEN** a file or text that contains no valid `http` or `https` URL is dropped on the basket
- **THEN** nothing MUST be enqueued and an inline error MUST be shown

#### Scenario: Basket does not leak memory when disabled
- **WHEN** the basket is disabled
- **THEN** its WebView MUST be destroyed and tray-idle RSS MUST still meet the `40 MB` budget

## ADDED Requirements

### Requirement: Switch for the Save Window
Settings, General SHALL have a switch "Ask where to save each download from the browser", which is on after installation and in a state file of an older version. The save window SHALL offer the same choice, and both MUST show the same value.

#### Scenario: Asking is switched off in the window
- **WHEN** the user confirms the save window with "Do not ask again"
- **THEN** later browser downloads open no window, and an open Settings page shows the switch as off
