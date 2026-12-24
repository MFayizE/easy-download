# signature-and-provenance Specification

## Purpose

Defines minisign signature checks against keys the user has approved, and signed receipts that reveal later changes to a downloaded file or its record.

## Requirements

### Requirement: Signature Checks Against Approved Keys
The daemon SHALL verify prehashed minisign signatures, including the trusted comment, using only public keys that the user has approved. A key found beside a download, on the same site or inside the signature file MUST NOT be trusted automatically. Signature files MUST be limited to `8 KiB`. The legacy format that is not prehashed MUST be reported as unsupported.

#### Scenario: Valid signature
- **WHEN** a file has a valid signature from an approved key
- **THEN** the result is verified and names the key

#### Scenario: Unknown key
- **WHEN** a `.minisig` file exists but its key is not approved
- **THEN** the result is "signature present, not verified", and it is never shown as verified

#### Scenario: Altered trusted comment
- **WHEN** the file signature is valid but the trusted comment has been changed
- **THEN** verification fails

### Requirement: Failed Signature Blocks Use
When a signature check that the user requested fails, the download MUST be marked as failed. The daemon MUST NOT extract it, preview it or run post-download actions on it.

#### Scenario: Tampered file
- **WHEN** a downloaded archive does not match its signature and automatic extraction is on
- **THEN** the download is marked as failed and nothing is extracted or run

### Requirement: Local Control of Trust
Routes that list, add or remove signing keys MUST be local-only.

#### Scenario: Remote caller cannot add a key
- **WHEN** a remote `admin` key requests `POST /v1/signing-keys`
- **THEN** the response is `404` and the approved keys are unchanged

### Requirement: Signed Download Receipts
On request, the daemon SHALL export an `.downdeck-receipt.json` with the file name, size, BLAKE3 hash, SHA-256 hash if one was calculated, completion time, application version, signature result, and source URL without user information or query. It MUST be signed with a key created on that installation. The export MUST NOT overwrite an existing file. The user interface MUST describe a receipt as evidence of later changes and MUST NOT describe it as proof of origin.

#### Scenario: Edited receipt detected
- **WHEN** any field of an exported receipt is changed
- **THEN** `downdeck receipt verify` reports that the receipt is not valid

#### Scenario: Changed file detected
- **WHEN** the downloaded file changes after its receipt was exported
- **THEN** `downdeck receipt verify` reports that the file does not match

#### Scenario: Receipt from another installation
- **WHEN** a receipt is signed by a key that this installation does not know
- **THEN** the result says that the signer is unknown and shows the key fingerprint

#### Scenario: Secrets excluded
- **WHEN** the source URL contains credentials or a signed query
- **THEN** neither appears in the receipt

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
