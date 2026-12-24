## ADDED Requirements

### Requirement: First Request to a Link
The transport SHALL ask with `HEAD` first. When the server answers with any `4xx` or `5xx` status other than `429` and `503`, it SHALL ask once more with `GET` and `Range: bytes=0-0` and MUST judge the link only by that answer.

#### Scenario: A link that allows only GET
- **WHEN** a signed link answers `HEAD` with `403` and `GET` with the file
- **THEN** the download completes, with ranges when the server offers them
