## ADDED Requirements

### Requirement: Options of the Command Line Arrive
Every option of `downdeck add` MUST be part of the request to the daemon. An option that has no effect for the kind of address MUST lead to an error or a warning, not to silence.

#### Scenario: S3 with its own endpoint
- **WHEN** `downdeck add --s3-endpoint https://storage.example --s3-region eu-1 s3://bucket/key` runs
- **THEN** the request has both values

### Requirement: Stop the Running Daemon
`downdeck-daemon --stop` SHALL ask the daemon of the same data folder to end gracefully, SHALL wait until it has ended or the time is over, and SHALL answer with exit code 0 when none runs any more.

#### Scenario: Nothing runs
- **WHEN** `downdeck-daemon --stop` is started and no daemon runs
- **THEN** it ends at once with exit code 0
