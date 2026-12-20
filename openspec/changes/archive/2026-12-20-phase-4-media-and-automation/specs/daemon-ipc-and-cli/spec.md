## ADDED Requirements

### Requirement: Additive `/v1` Sidecar, Media, Extraction, Vault, and Post-Processing Endpoints
The daemon IPC server MUST expose additive `/v1` routes for Phase 4 features without breaking existing Phase 1–3 contracts and MUST NEVER return stored vault secrets over any endpoint.

#### Scenario: Vault write-only endpoints never return plaintext secrets
- **WHEN** a client sets a secret via `POST /v1/vault/{kind}` or clears it via `DELETE /v1/vault/{kind}`
- **THEN** the response confirms presence/kind only and NEVER echoes the plaintext secret or writes it to SQLite.

#### Scenario: Media inspect, enqueue, extract, preview, and sidecar routes validate inputs fail-closed
- **WHEN** clients call `GET /v1/sidecars`, `POST /v1/sidecars/{name}/install`, `POST /v1/sidecars/{name}/approve-path`, `DELETE /v1/sidecars/{name}`, `POST /v1/media/inspect`, `POST /v1/media/enqueue`, `POST /v1/downloads/{id}/extract`, `POST /v1/downloads/{id}/preview`, or `GET/PUT /v1/postproc/settings`
- **THEN** requests enforce bearer authentication, strict `deny_unknown_fields`, SSRF-safe URL validation (`allow_private_network = false` for manifest/webhook/VT), explicit license consent for GPL FFmpeg, and media-only verification for `preview`.
