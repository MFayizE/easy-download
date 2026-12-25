## ADDED Requirements

### Requirement: Links of the Other Pages
When the captured page is one of a numbered list, the link page SHALL offer to collect the links of the other pages. It MUST open them one after the other in a tab in the background and close each one. It MUST read at most `50` pages, and MUST stop at the first page without a new link, or when the user stops it.

#### Scenario: Access to the website
- **WHEN** the user clicks "Collect their links" and the extension has no access to this website
- **THEN** the browser asks for this website only, and the access is given back when all pages are read

#### Scenario: User refuses
- **WHEN** the user refuses the access
- **THEN** no page is opened, and the links of the first page are still there

#### Scenario: No click
- **WHEN** the link page opens
- **THEN** it opens and reads no other page by itself
