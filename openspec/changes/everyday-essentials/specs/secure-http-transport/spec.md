## ADDED Requirements

### Requirement: Logins for Sites
When a server answers `401` with a Basic or Digest challenge, the transport SHALL use the login that the user stored for exactly this origin (scheme, host, port) and SHALL repeat the request once. It MUST NOT send a login to another origin, and an `Authorization` header of the request MUST go first. Logins MUST be kept in the vault only.

#### Scenario: Stored login
- **WHEN** a file needs Digest and a login for its origin is stored
- **THEN** all parts of the file are loaded, and the password is never sent itself

#### Scenario: Redirect to another server
- **WHEN** the server redirects to another origin that also answers `401`
- **THEN** the login of the first origin is not sent there

#### Scenario: No login
- **WHEN** no login is stored
- **THEN** the download fails with the code `Unauthorized` and can go on after the user has given one

### Requirement: Proxy for Everything
With a proxy in the settings, every connection to a public address that the daemon makes for downloads, their helpers and the look for new versions MUST go through it. When it cannot be reached, the daemon MUST NOT connect past it. Its password MUST be kept in the vault only.

#### Scenario: SOCKS5 proxy
- **WHEN** a SOCKS5 proxy with a name and a password is set
- **THEN** HTTP, stream, SFTP and FTPS downloads go through it, and names are resolved by the proxy when the user chose `socks5h`

#### Scenario: Proxy is down
- **WHEN** the proxy does not answer
- **THEN** downloads wait and try again, and no direct connection is made
