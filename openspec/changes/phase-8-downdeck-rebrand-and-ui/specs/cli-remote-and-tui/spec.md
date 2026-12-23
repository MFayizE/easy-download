# cli-remote-and-tui Delta Specification

## ADDED Requirements

### Requirement: Terminal Theme
The terminal interface SHALL take its colours from one theme. When `NO_COLOR` is set to a value that is not empty, it MUST use no colour. States MUST have a text label, and the ASCII logo MUST appear only on the help screen.

#### Scenario: Colour disabled
- **WHEN** `downdeck tui` runs with `NO_COLOR=1`
- **THEN** the rendered buffer contains no foreground or background colour, and every state can still be read

#### Scenario: JSON output stays clean
- **WHEN** a command runs with `--json`
- **THEN** its output contains no logo and no colour sequence
