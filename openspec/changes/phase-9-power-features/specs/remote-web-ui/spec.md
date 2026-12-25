## ADDED Requirements

### Requirement: Links Shared With the Installed Page
The manifest SHALL declare a `GET` share target, and the page SHALL open "Add download" with the shared link. It MUST NOT add anything without a confirmation, and it MUST remove the link from the address of the page.

#### Scenario: Link shared from another program
- **WHEN** a phone shares a link with the installed page
- **THEN** the dialog is open with this link, and no download exists yet

#### Scenario: Text that is not a link
- **WHEN** the shared text contains no `http` or `https` link
- **THEN** nothing MUST be added
