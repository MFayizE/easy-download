# container-and-systemd-packaging Delta Specification

## MODIFIED Requirements

### Requirement: Image Size Budget
The uncompressed image MUST be `<= 60,000,000 B` on `linux/amd64` and `linux/arm64`. In addition, the `linux/arm64` image MUST be `<= 49,000,000 B` during Phase 8. CI SHALL record the size for both.

#### Scenario: Size gate
- **WHEN** either image exceeds its limit
- **THEN** the container job fails
