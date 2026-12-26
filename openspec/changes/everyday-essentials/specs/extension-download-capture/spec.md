## ADDED Requirements

### Requirement: Key That Leaves One Download to the Browser
When a link is clicked while Alt is held, the extension SHALL leave the download that follows in this tab to the browser. It MUST need no new permission, and MUST NOT change what a click without the key does.

#### Scenario: Alt and click
- **WHEN** the user holds Alt and clicks a link to a file on a site where the extension may run
- **THEN** the browser downloads the file, and Downdeck does not take it

#### Scenario: Next click
- **WHEN** the next link is clicked without the key
- **THEN** Downdeck takes the download as usual
