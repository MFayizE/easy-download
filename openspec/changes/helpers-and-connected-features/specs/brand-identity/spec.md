## ADDED Requirements

### Requirement: Look of the Installers
The installers SHALL show the mark, the colours and, in the titles of the NSIS installer, the font of Downdeck. The pictures MUST be made by `scripts/installer-art.mjs` from the mark and the tokens. With a contrast theme of the system the colours of the system MUST stay.

#### Scenario: Pages of the Windows installer
- **WHEN** the user goes through the installer and the uninstaller
- **THEN** every page has the ground, the head with the mark and the progress bar in the colours of Downdeck

#### Scenario: Contrast theme
- **WHEN** Windows uses a contrast theme
- **THEN** the installer sets no colours of its own
