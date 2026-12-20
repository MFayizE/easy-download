# metalink-and-multi-mirror Specification

## Purpose

Defines bounded, XXE-safe Metalink v4 (RFC 5854) and v3 XML parsing and multi-mirror chunk swarming with per-piece verification and independent per-mirror SSRF/redirect defense.

## ADDED Requirements

### Requirement: Bounded XXE-Safe Metalink XML Parsing
The `dm-protocols::metalink` module MUST enforce a hard `<= 1 MiB` input cap and parse RFC 5854 `.meta4` and v3 `.metalink` documents strictly with `roxmltree 0.21.3`, rejecting DTD external entities and entity-expansion attacks without network or filesystem access.

#### Scenario: Oversized or entity-expansion Metalink rejected
- **WHEN** a Metalink document exceeds `1 MiB` or contains an abusive entity-expansion payload
- **THEN** the parser fails closed before allocating unbounded memory and returns a structured validation error

#### Scenario: Valid `.meta4` and v3 `.metalink` extracted
- **WHEN** a well-formed RFC 5854 `.meta4` or v3 `.metalink` document lists mirrors, file size, piece hashes, and full-file digest
- **THEN** the parser extracts normalized `http`/`https` mirror URLs ordered by priority/location along with piece size and hash specs

### Requirement: Multi-Mirror Swarming and Poisoned-Mirror Isolation
The multi-mirror driver SHALL distribute segment requests across healthy mirrors through `dm-net`, independently enforcing SSRF checks, redirect stripping, and proxy/NIC policy on every mirror, and SHALL discard and penalize any mirror delivering bytes that fail piece-hash verification.

#### Scenario: Poisoned mirror fails piece hash and recovers from healthy mirror
- **WHEN** mirror A serves a corrupted piece whose hash does not match the Metalink manifest while mirror B serves valid bytes
- **THEN** mirror A's piece is discarded, mirror A is demoted/evicted from the active pool, and mirror B completes the piece cleanly with matching final hash

#### Scenario: Loopback mirror URL in remote Metalink rejected
- **WHEN** a remote Metalink document references `http://127.0.0.1/secret` as a mirror
- **THEN** `dm-net` refuses that mirror via SSRF validation while allowing valid public mirrors to proceed
