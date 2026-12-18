# Spec Delta: Coalesced Storage, Integrity & Safe Finalization

## Purpose
Deliver bounded reduced-copy coalesced positioned file I/O (`dm-storage`), cross-platform filesystem capability probing (`dm-platform`), `< 1 ms` `blake3::hazmat` Merkle root folding, CRLF-safe OS Mark-of-the-Web (MOTW), and TOCTOU-safe non-clobbering atomic completion (`O(1)` rename).

## ADDED Requirements

### Requirement: Bounded Coalesced Positioned Disk Writer
Each active download SHALL write directly to `<name>.edpart` via a single-owner disk writer thread gated by a byte-budgeted semaphore (`16 MiB` default, `32 MiB` max), coalescing adjacent `bytes::Bytes` writes into `512 KiB–1 MiB` aligned flushes.

#### Scenario: Slow disk propagates bounded backpressure without RAM explosion
- **WHEN** a `1 Gbps+` stream feeds a download targeting a throttled writer with a `16 MiB` write buffer budget
- **THEN** buffered in-flight bytes for that download MUST NOT exceed `16 MiB` and network reads MUST pause cleanly until writer permits release

### Requirement: Filesystem Capability Probing and Pre-Allocation
Before allocating `.edpart`, `dm-platform` SHALL probe the target volume: using unprivileged `FSCTL_SET_SPARSE(TRUE)` + `SetEndOfFile` on NTFS (never `SetFileValidData`), `F_PREALLOCATE` on APFS, `fallocate` on ext4/XFS/Btrfs, lazy chunked growth on exFAT, and failing fast on FAT32 if `total_bytes > 4_294_967_295`.

#### Scenario: FAT32 file exceeding 4 GiB fails fast before transfer
- **WHEN** a `5 GiB` download targets a detected FAT32 volume
- **THEN** `StorageBackend::prepare` MUST fail immediately with `FAT32_SIZE_LIMIT` without writing partial data

### Requirement: Zero Re-Read BLAKE3 Merkle Root Folding (`blake3::hazmat`)
Using `blake3 = "1.8.9"` (`blake3::hazmat` is compiled unconditionally), files `<= 1 MiB` (0–1 blocks) SHALL finalize directly via `blake3::Hasher::finalize()`. Files `> 1 MiB` ($M \ge 2$ blocks) SHALL store per-block `HasherExt::set_input_offset` + `finalize_non_root` chaining values and fold them in RAM via BLAKE3's power-of-two binary stack reducer (`merge_subtrees_non_root`, then `merge_subtrees_root` on the final pair) in `< 1 ms`. Linear reads run ONLY for explicit `SHA-256`/`SHA-512`/`MD5`.

#### Scenario: Out-of-order hazmat Merkle fold matches standard blake3::hash across edge sizes
- **WHEN** `proptest` generates files of sizes `0`, `1`, `1024`, `1 MiB - 1`, `1 MiB`, `1 MiB + 1`, `2 MiB`, and random multi-MiB + tail written in arbitrary out-of-order block sequences
- **THEN** `fold_chaining_values(len, cvs)` MUST equal `blake3::hash(data)` bit-for-bit on 100% of test cases

### Requirement: `SafeDestPath` Filename and Containment Sanitization
Destination paths MUST pass through `SafeDestPath`, stripping control chars, BiDi overrides (`U+202A..U+202E`, `U+2066..U+2069`, `U+200E`, `U+200F`), `:` colons, and trailing dots/spaces, prefixing `_` to reserved Windows stems (`CON..LPT9`), clamping UTF-8 via `str::floor_char_boundary` so `name + ".edpart" + " (999)" <= 255` bytes, and asserting containment inside `dest_dir`.

#### Scenario: Multi-byte UTF-8 and Windows reserved filenames sanitize without panicking
- **WHEN** raw filenames containing `CON.txt`, `foo:evil.exe`, `a\u{202E}fdp.exe`, `../../etc/passwd`, or 300-byte CJK/Devanagari/emoji stems are passed to `resolve_safe_dest`
- **THEN** sanitization MUST never panic, MUST neutralize every reserved/BiDi/ADS/traversal vector, and MUST keep full filename + `.edpart` + collision suffix `<= 255` bytes

#### Scenario: Smart Router filename-template injection is neutralized per variable
- **WHEN** a Smart Router template `{domain}/{date}/{name}.{ext}` receives crafted `{domain}`, `{name}`, or `{ext}` values containing `../`, `\`, or NUL bytes
- **THEN** every interpolated variable MUST be sanitized individually before substitution and the rendered relative path MUST contain only `Component::Normal` segments confined inside `dest_dir`

### Requirement: CRLF-Safe OS MOTW and Non-Clobbering Atomic Finalization
Before rename, OS MOTW MUST be applied: Windows `:Zone.Identifier` (`ZoneId=3`, userinfo/query and all `\r`/`\n`/NUL/control chars stripped), macOS `com.apple.quarantine` (`0081;<unix_ts_hex>;EASY DOWNLOAD;`, omitting `0x0040`), Linux `user.xdg.origin.url`. Finalization MUST use OS non-clobbering atomic rename (`renameat2(RENAME_NOREPLACE)` / `renamex_np(RENAME_EXCL)` / `MoveFileExW(..., 0)`) with Windows sharing-violation backoff (`25 ms..500 ms`, max `5 s`).

#### Scenario: CRLF-injected URL cannot alter Windows ZoneId=3
- **WHEN** a download URL or referrer contains `\r\nZoneId=0` or query secrets `?X-Amz-Signature=secret`
- **THEN** the serialized `:Zone.Identifier` ADS MUST contain only `ZoneId=3`, MUST strip query secrets and userinfo, and MUST contain zero injected INI lines

#### Scenario: Existing symlink at final destination is never clobbered
- **WHEN** a symlink exists at `<dest_dir>/archive.zip -> /tmp/victim` and `Overwrite = false`
- **THEN** non-clobbering finalization MUST NOT overwrite `/tmp/victim` and MUST atomically finalize to `<dest_dir>/archive (1).zip`
