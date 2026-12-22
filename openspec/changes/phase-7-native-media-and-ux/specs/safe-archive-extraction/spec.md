# safe-archive-extraction Delta Specification

## ADDED Requirements

### Requirement: Free-Space Check Before Extraction
Before extraction, the daemon SHALL compare the archive's declared total size plus a margin of `5 %`, at least `64 MiB`, with the free space on the destination volume, and MUST refuse extraction that will not fit. Declared sizes MUST be treated as untrusted estimates: the existing limits on bytes actually written MUST remain in force.

#### Scenario: Not enough space
- **WHEN** an archive declares more data than fits on the destination volume
- **THEN** extraction is refused with the required and available sizes, and no staging folder is created

#### Scenario: Understated size
- **WHEN** an archive declares `1 KiB` but expands beyond the extraction limits
- **THEN** extraction is stopped by the existing limits and the staging folder is removed

#### Scenario: Overflowing sizes
- **WHEN** the declared sizes add up to more than a `64`-bit value
- **THEN** the archive is refused without wrap-around

#### Scenario: Size not declared
- **WHEN** the format does not declare a total size
- **THEN** extraction continues under the existing limits, and stops cleanly when the disk is full
