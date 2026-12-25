## ADDED Requirements

### Requirement: Filters of the Download List
`GET /v1/downloads` SHALL accept several states as a list with commas, a category, a smallest size and an earliest time of creation, and SHALL apply all of them before it makes pages. Every parameter MUST be optional. An unknown state MUST be refused, and MUST NOT be ignored.

#### Scenario: Large files of today
- **WHEN** a client asks for downloads of at least 100 MiB that were added today
- **THEN** each page contains only such downloads, and following the cursor returns all of them once

#### Scenario: Size not known yet
- **WHEN** a download has no known size and a smallest size is asked for
- **THEN** it is not in the answer

#### Scenario: One state as before
- **WHEN** an older client sends one state
- **THEN** the answer is the same as before
