# cloud-and-ai-resolvers Specification

## Purpose

Defines lightweight, zero-SDK AWS SigV4 (S3/R2/GCS), Hugging Face Hub (`hf://`), and GitHub Releases / Git LFS resolvers executing directly over `dm-net` with full adaptive segmentation, SSRF protection, and `SecretVault` credential hygiene.

## ADDED Requirements

### Requirement: Zero-SDK AWS SigV4 Signing for S3, R2, and GCS
The `dm-protocols::cloud::s3` module MUST sign S3-compatible requests using AWS Signature Version 4 (`AWS4-HMAC-SHA256`) built from workspace `hmac 0.13.0` and `sha2 0.11.3` over `dm-net`. Custom endpoints MUST default to `allow_private_network = false`, and `Authorization` / `x-amz-security-token` headers MUST be stripped on cross-origin redirects.

#### Scenario: SigV4 request matches official AWS test vector and streams ranges
- **WHEN** downloading an `s3://bucket/key` object using credentials from `SecretVault`
- **THEN** the canonical request signature matches the AWS SigV4 specification, bytes stream through `dm-net` range segmentation, and zero credentials appear in logs or SQLite

#### Scenario: Custom S3 endpoint blocks loopback and strips auth on cross-origin redirect
- **WHEN** a custom S3 endpoint points to `http://127.0.0.1` (with `allow_private_network = false`) or redirects cross-origin to a CDN host
- **THEN** loopback is rejected by SSRF validation and SigV4 auth headers are omitted from the redirected request

### Requirement: Hugging Face Hub (`hf://`) LFS-Compatible Resolver
The `dm-protocols::cloud::hf` module SHALL resolve `hf://org/repo/path@rev` via `https://huggingface.co/{org}/{repo}/resolve/{rev}/{path}` without auto-following redirects, passing any `hf_token` from `SecretVault` solely to `huggingface.co`, capturing `X-Linked-Etag` (SHA-256) and `X-Xet-Hash`, and handing the unauthenticated signed 302 CDN URL to `dm-net`. Native Xet CAS xorb reconstruction is deferred beyond Phase 5.

#### Scenario: `hf://` token is never forwarded to CDN redirect host
- **WHEN** resolving a gated Hugging Face model file returns `302` to a signed CDN URL with `X-Linked-Etag`
- **THEN** `Authorization: Bearer <hf_token>` is sent strictly to `huggingface.co`, omitted on the CDN download, and SHA-256 is verified against `X-Linked-Etag`

### Requirement: GitHub Releases Digest and Git LFS Batch API Resolver
The `dm-protocols::cloud::github` module SHALL resolve GitHub Releases assets capturing the immutable `digest` (`sha256:<hex>`) field when published, and resolve Git LFS pointers via the Batch API (`POST /objects/batch`, `operation: "download"`, `transfers: ["basic"]`) handing signed `href` URLs and scoped headers to `dm-net`.

#### Scenario: GitHub Release asset digest verified automatically
- **WHEN** downloading a release asset whose API response includes `"digest": "sha256:..."`
- **THEN** the expected SHA-256 is attached to the download and verified before completion
