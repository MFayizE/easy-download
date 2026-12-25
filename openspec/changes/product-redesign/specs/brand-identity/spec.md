## MODIFIED Requirements

### Requirement: Bundled Interface Font
Desktop, Web and the extension SHALL load `Manrope` from a local `.woff2` file of at most `40,000 B` with `font-display: swap`. The repository SHALL record the source commit, its SHA-256 and the command that makes the subset. The font MUST NOT be used in the pages of other sites.

#### Scenario: Font too large
- **WHEN** the font file exceeds `40,000 B`
- **THEN** the bundle size check fails

#### Scenario: Remote font
- **WHEN** a style sheet refers to a font outside the application's own origin
- **THEN** the security check fails and the CSP blocks the request

#### Scenario: Copies differ
- **WHEN** the font of one package differs from the others
- **THEN** the parity check fails
