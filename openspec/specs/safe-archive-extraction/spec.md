# safe-archive-extraction Specification

## Purpose

Defines the pure-Rust per-entry archive extraction pipeline (`.zip`, `.tar.{gz,bz2,zst,xz}`, `.7z`, and opt-in external `.rar` sidecar bridge) enforcing canonical containment, `CVE-2026-58052` NTFS ADS rejection, symlink/hardlink/device refusal, streaming decompression-bomb caps, unconditional OS MOTW propagation, and verified-only source cleanup.

## Requirements

### Requirement: Pure-Rust Safe Archive Extraction Pipeline
The `dm-postproc::archive` module MUST extract `.zip`, `.tar`, `.tar.gz`, `.tar.bz2`, `.tar.zst`, `.tar.xz`, and `.7z` archives (waiting for all sibling parts on multi-volume sets) via a custom audited per-entry loop backed solely by pure-Rust permissive crates, and MUST NEVER invoke bulk helpers such as `ZipArchive::extract()` or `tar::Archive::unpack()`.

#### Scenario: Locked pure-Rust dependency stack avoids C archive builds
- **WHEN** `dm-postproc` compiles for archive extraction on any of the 6 Tier-1 targets
- **THEN** it uses `zip 9.10.0` (`default-features = false`), `sevenz-rust2 0.28.0`, `tar 0.4.47`, `flate2 1.1.11`, `bzip2 0.6.1`, `ruzstd 0.9.1`, and `lzma-rust2 0.26.1` (`default-features = false`) with zero C `-sys` archive builds.

#### Scenario: Multi-format pure-Rust extraction succeeds cleanly
- **WHEN** a user triggers extraction on a valid `.zip`, `.tar.gz`, `.tar.bz2`, `.tar.zst`, `.tar.xz`, or `.7z` archive
- **THEN** files are extracted into a same-volume sibling staging directory (`.downdeck-extract-<uuid>/`), unwrapped by one level when the staging root holds exactly one top-level directory and zero loose files, and exposed atomically only after 100% of entries succeed.

#### Scenario: Multi-volume archive waits for sibling parts
- **WHEN** part `.7z.001` completes while `.7z.002` is still downloading or paused
- **THEN** auto-extraction MUST defer until every sibling volume in the set has reached `Completed`.

### Requirement: Zip-Slip, Link, Permission, and Bomb Hardening
Every archive entry MUST pass fail-closed validation before any file creation or byte write. The extractor MUST enforce hard decompression-bomb bounds measured on actual written bytes (never header-declared sizes).

#### Scenario: Path traversal, drive prefix, UNC, and reserved device names are rejected
- **WHEN** an archive contains entries such as `../evil`, `/etc/passwd`, `C:\evil`, `\\server\share\x`, `CON.txt`, or NUL/control characters
- **THEN** the extractor aborts immediately, removes the staging directory completely, leaves the source archive intact, and emits an extraction error without writing outside staging.

#### Scenario: Symlinks, hardlinks, FIFOs, sockets, device nodes, and SUID bits are refused
- **WHEN** an archive entry declares a symlink, hardlink, FIFO, socket, or device node
- **THEN** the extractor rejects the entry fail-closed without creating any link or special node.
- **WHEN** a Unix regular file entry carries SUID, SGID, or sticky bits (`0o7000`)
- **THEN** the extractor masks mode bits with `0o0777`.

#### Scenario: Decompression bomb aborts under 2 seconds
- **WHEN** actual extracted bytes exceed `min(10 * archive_size, 20 GiB)`, entry count exceeds `50,000`, or actual compression ratio exceeds `100:1`
- **THEN** extraction aborts in `< 2 s`, removes the staging directory, and reports a bomb-limit error.

### Requirement: NTFS ADS Guard (`CVE-2026-58052`) and Unconditional OS MOTW Propagation
The extractor MUST defend against NTFS Alternate Data Stream metadata bypasses and propagate the parent archive's OS Mark-of-the-Web onto every extracted regular file before exposing it outside staging.

#### Scenario: Alternate Data Stream member name is rejected
- **WHEN** an archive contains an entry containing `:` (such as `payload.exe:Zone.Identifier:$DATA`, `doc.txt:Zone.Identifier`, or `::$DATA`)
- **THEN** the extractor rejects the entry fail-closed before creating any file or stream on any OS.

#### Scenario: Parent archive MOTW propagates to every extracted file
- **WHEN** an archive bearing OS MOTW (`:Zone.Identifier` on Windows, `com.apple.quarantine` on macOS, or `user.xdg.origin.url` on Linux) is extracted successfully
- **THEN** every extracted regular file receives the parent archive's OS MOTW via `dm-platform::motw` before being moved out of the staging directory.

### Requirement: External `.rar` Sidecar Isolation and Verified Cleanup
`.rar` (and multi-volume `.part1.rar`) extraction MUST NOT link or bundle UnRAR code inside core `MIT OR Apache-2.0` installers, and source archives MUST NEVER be deleted unless explicitly configured and verified.

#### Scenario: External `.rar` extraction runs post-extraction audit
- **WHEN** a user extracts a `.rar` archive using an explicitly approved external `7z` or `unrar` binary
- **THEN** `dm-postproc` invokes it strictly via `argv` (`-y`, `-o<staging>`, `--`) with zero shell interpolation and runs the identical ADS, symlink, and MOTW audit over the staging directory before exposing files.

#### Scenario: Source archive deletion requires explicit opt-in and verification
- **WHEN** `delete_archive_after_extract` is `false` (the default) OR extraction fails OR checksum verification fails
- **THEN** the source archive MUST remain untouched on disk.

### Requirement: OS Keychain Secret Vault and Portable Mode Memory-Only Policy
Saved archive passwords, VirusTotal API keys, and webhook secrets MUST use `keyring-core 1.1.0` with native OS stores in Standard Mode (with `zbus-secret-service-keyring-store 1.0.1` using pure-Rust `rt-tokio-crypto-rust`, never `crypto-openssl`) and MUST remain strictly in-memory per session in Portable Mode (`OD-4.3`).

#### Scenario: Standard Mode persists vault secrets outside SQLite and logs
- **WHEN** a user saves an archive password or API key in Standard Mode
- **THEN** it is stored via the native OS credential store, wrapped in `Redacted<String>` in RAM, and NEVER written to SQLite or `tracing` logs.

#### Scenario: Portable Mode never writes secrets to host OS keychain or USB disk
- **WHEN** the daemon runs in Portable Mode (`--portable` or `.portable` marker)
- **THEN** vault secrets are held strictly in process memory for the current session only and cleared on shutdown without touching the host OS keychain or writing secret files to disk.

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
