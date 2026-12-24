# signature-and-provenance Delta Specification

## ADDED Requirements

### Requirement: One-Shot Receipt Verification by the Daemon
`downdeck-daemon verify-receipt --json <receipt> [--file <file>] [--signer <public key>]` SHALL check a receipt with the same code as `downdeck receipt verify`, print one JSON object and exit. Without `--signer`, only a receipt of this installation is valid. It MUST NOT open the database for writing, listen on any address or start a download.

#### Scenario: Same result as the CLI
- **WHEN** both programs check the same receipt and file
- **THEN** they report the same status

#### Scenario: Edited receipt
- **WHEN** a field of the receipt was changed
- **THEN** the status is invalid and the exit code is not zero

#### Scenario: Oversized input
- **WHEN** the receipt file is larger than the receipt limit
- **THEN** the program refuses it without reading it completely
