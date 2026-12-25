## ADDED Requirements

### Requirement: Mirrors From a List of Addresses
The user SHALL be able to add several addresses of the same file as one download. Each address MUST pass the same checks as a mirror in a metalink document.

#### Scenario: Three addresses of one file
- **WHEN** the user pastes three addresses that end with the same file name and chooses "One file, several addresses"
- **THEN** there is one download that uses all three

#### Scenario: One server is gone
- **WHEN** one of the addresses does not answer
- **THEN** the download goes on with the others
