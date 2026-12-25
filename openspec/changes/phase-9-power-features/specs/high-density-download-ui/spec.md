## ADDED Requirements

### Requirement: Numbered Links
A link with a range in square brackets SHALL stand for one link for each value: numbers with leading zeros, letters, and a step such as `[001-100:2]`. One line MUST NOT stand for more than 500 links. The dialog SHALL show how many links will be added before the user confirms.

#### Scenario: Parts of an archive
- **WHEN** the user enters a link that ends in `part[01-24].rar`
- **THEN** the button says that 24 downloads will be added

#### Scenario: Too many links
- **WHEN** a range stands for more than 500 links
- **THEN** nothing MUST be added and the dialog MUST say why

#### Scenario: IPv6 address
- **WHEN** the host of a link is an IPv6 address in square brackets
- **THEN** it MUST NOT be read as a range

### Requirement: Speed Graph
The window SHALL show the speed of the last 60 seconds as a line, for all downloads together and for a running download in its details. The graph MUST be hidden from assistive technology, because the number stands beside it.

#### Scenario: Nothing runs
- **WHEN** no download is active
- **THEN** the graph is a flat line and no timer runs for it

### Requirement: Link That Is Already in the List
"Add download" SHALL name a download with the same address that is in the list, and SHALL still let the user add it.

#### Scenario: Same link again
- **WHEN** the user enters a link that was downloaded before
- **THEN** the dialog names the file, and "Add download" stays available
