# remote-handoff Specification

## Purpose

Defines saved remote daemons and the one-click transfer of a download from the local daemon to one of them.

## ADDED Requirements

### Requirement: Verified HTTPS for Saved Remotes
A saved remote MUST have an `https` URL and MUST be verified either by the operating system's trust store or by a certificate pin that also checks the handshake signature and validity period. Plain `http` MUST be refused, including for loopback and private addresses. No option to skip verification SHALL exist.

#### Scenario: Plaintext remote refused
- **WHEN** a user saves `http://192.168.1.10:8443`
- **THEN** the request is refused before any connection is made

#### Scenario: Wrong pin
- **WHEN** a remote presents a certificate that does not match its saved pin
- **THEN** the hand-off fails before the API key or URL is sent

#### Scenario: Redirect refused
- **WHEN** a remote answers a hand-off with a redirect
- **THEN** the redirect is not followed and the hand-off fails

### Requirement: Protected Remote Credentials
The API key of a saved remote MUST be stored in the operating system's credential store and MUST NOT be written to the database, returned by any route or shown again. In portable mode it MUST be kept in memory only. All routes for saved remotes and hand-off MUST be local-only.

#### Scenario: Key not readable
- **WHEN** a client lists saved remotes
- **THEN** each entry has a name, URL and pin status, and no part of the key

#### Scenario: Remote caller
- **WHEN** a remote caller with any scope requests a saved-remote or hand-off route
- **THEN** the response is `404`

### Requirement: Explicit Consent for Headers
A hand-off SHALL send only the URL, file name and expected checksum. Request headers and cookies MUST be sent only when that hand-off request sets `send_headers: true`, which defaults to `false`. The choice MUST NOT be saved. The desktop app MUST name the header types and the destination before the user agrees.

#### Scenario: Headers withheld by default
- **WHEN** a download that has a `Cookie` header is handed off without `send_headers`
- **THEN** the remote receives no header, and the user is told that the site may require one

#### Scenario: Consent applies once
- **WHEN** a user agrees to send headers for one hand-off and then hands off another download
- **THEN** the second hand-off sends no headers unless the user agrees again

#### Scenario: Local secrets never sent
- **WHEN** a download uses vault credentials, a local proxy or a private-network permission
- **THEN** none of these is sent, and a download that cannot work without vault credentials is refused with an explanation

### Requirement: No Lost or Duplicate Downloads
The local download SHALL be marked as handed off only after the remote confirms that it accepted the job. Repeating a hand-off after a lost response MUST NOT create a second remote job. Partial local data MUST be kept until the user removes it.

#### Scenario: Remote unreachable
- **WHEN** the remote is offline, refuses the key or rejects the folder
- **THEN** the local download keeps its previous state and the reason is shown

#### Scenario: Lost response
- **WHEN** the remote accepts the job but the response is lost, and the user tries again
- **THEN** exactly one job exists on the remote

### Requirement: Narrow Private-Network Exception
The local daemon MAY connect to a private address for a hand-off only when it belongs to the saved remote's exact host and port. This exception MUST NOT apply to downloads or to any other request.

#### Scenario: Exception does not spread
- **WHEN** a saved remote is `https://192.168.1.10:8443` and a download targets `https://192.168.1.10:8443/file`
- **THEN** the hand-off connection is allowed and the download is refused with `SSRF_BLOCKED`
