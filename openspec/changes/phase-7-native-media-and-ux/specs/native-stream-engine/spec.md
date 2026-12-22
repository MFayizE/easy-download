# native-stream-engine Specification

## Purpose

Defines how EASY DOWNLOAD saves on-demand HLS and DASH streams as a seekable `.mp4` without FFmpeg or `yt-dlp`: planning, parallel segments, clear-key decryption, remuxing, limits, recovery and the DRM boundary.

## ADDED Requirements

### Requirement: Bounded Stream Planning
The engine SHALL turn an on-demand HLS playlist or static single-period DASH manifest into a finite plan of segments per track before downloading media. It MUST enforce these limits: playlist or manifest `<= 2 MiB`, `<= 128` variants, `<= 20,000` segments per track, init section `<= 1 MiB`, and `<= 1,024` keys per job. Arithmetic on values taken from the input MUST NOT overflow or wrap.

#### Scenario: Separate audio and video are paired
- **WHEN** a master playlist offers a video variant whose audio is in an `EXT-X-MEDIA:TYPE=AUDIO` rendition
- **THEN** the plan contains one video track and one audio track, and the result contains both

#### Scenario: Byte ranges and init sections are honoured
- **WHEN** a playlist uses `EXT-X-MAP` with a byte range and `EXT-X-BYTERANGE` segments in a single file
- **THEN** each request asks for exactly the listed range, and the init section precedes the media of its track

#### Scenario: Oversized repeat count refused
- **WHEN** a DASH `SegmentTimeline` declares a repeat count that would produce more than `20,000` segments
- **THEN** planning fails with a limit error before a list of that size is allocated and before any segment is requested

#### Scenario: Live stream refused
- **WHEN** an HLS media playlist has no `EXT-X-ENDLIST`, or a DASH manifest is `type="dynamic"`
- **THEN** the job is refused with an error that says live streams are not supported

### Requirement: Policy-Checked Stream URLs
Every playlist, manifest, key, init section and segment URL MUST be resolved against its parent URL, MUST use `http` or `https`, and MUST pass the same connect-time address checks, redirect limit and downgrade rule as an ordinary download. `Cookie`, `Authorization` and caller-supplied headers MUST NOT be sent to an origin other than the one they were supplied for.

#### Scenario: Segment pointing at an internal address
- **WHEN** a public playlist lists a segment, key or init section at `http://169.254.169.254/` or an RFC1918 address, directly or through a redirect
- **THEN** the job fails with `SSRF_BLOCKED` and no connection to that address is made

#### Scenario: Non-HTTP scheme refused
- **WHEN** a playlist contains a `file:`, `data:` or `ftp:` URL
- **THEN** planning fails and nothing is read or requested

#### Scenario: Credentials stay with their origin
- **WHEN** a job with a `Cookie` header has segments on a different origin
- **THEN** the segment requests carry no `Cookie` or `Authorization` header

### Requirement: DRM Boundary
The engine MUST process only unencrypted media and full-segment `AES-128` with the `identity` key format. It MUST refuse `SAMPLE-AES`, every other key format, DASH `ContentProtection`, and encrypted sample entries. The engine's refusal MUST be independent of the existing manifest classifier, so that a refusal by either one stops the job. No key extraction, license request or decryption-module interaction SHALL exist.

#### Scenario: Known DRM signals refused
- **WHEN** a stream signals FairPlay, Widevine, PlayReady, `SAMPLE-AES` or common encryption in its playlist, manifest or init section
- **THEN** the job is refused as unsupported DRM and no license or key URL is requested

#### Scenario: DRM hidden from the playlist
- **WHEN** a playlist declares no encryption but its init section contains an `encv` or `enca` sample entry
- **THEN** the job is refused and no output file is created

### Requirement: Clear-Key AES-128 Handling
For `AES-128`, the engine SHALL use the declared `IV`, or the media sequence number when no `IV` is given, and SHALL support key rotation. A key response MUST be exactly `16` bytes. Keys MUST be held only in memory and MUST NOT appear in the database, logs, events, API responses or error messages.

#### Scenario: Encrypted stream saved
- **WHEN** a playlist changes its `AES-128` key part-way and one key has no explicit `IV`
- **THEN** all segments decrypt correctly and the result plays from start to end

#### Scenario: Wrong key length
- **WHEN** a key URL returns a body that is not exactly `16` bytes
- **THEN** the job fails with a key error that does not contain the body

#### Scenario: Key never stored
- **WHEN** an encrypted job is interrupted, resumed and completed
- **THEN** the key bytes appear in no database, journal, log or staging file

### Requirement: Guarded Container Parsing
Before a segment reaches the MP4 library, the engine MUST check its box structure and the sample counts it declares, and MUST refuse more than `65,536` samples in one segment or `2,000,000` in one job. It SHALL accept a leading `styp`, `sidx`, `prft`, `emsg` or `free` box, trailing boxes, and several `moof` + `mdat` pairs in one segment. One segment MUST NOT exceed `256 MiB`.

#### Scenario: Sample-count bomb refused
- **WHEN** a `112`-byte segment declares `12,000,000` samples
- **THEN** it is refused, and peak memory grows by less than `16 MiB`

#### Scenario: Count spread over many boxes
- **WHEN** each `trun` box is below the limit but their sum in one segment is above it
- **THEN** the segment is refused before samples are allocated

#### Scenario: Real-world segment layout accepted
- **WHEN** a segment begins with `styp` and `sidx` and contains two `moof` + `mdat` pairs
- **THEN** the samples of both pairs appear in the result in order

### Requirement: Transport Stream and Packed Audio Input
The engine SHALL accept MPEG-TS segments with H.264 or HEVC video and AAC audio, and packed AAC segments with an ID3 timestamp. It MUST rebuild video frames from the elementary stream instead of assuming that one packet holds one frame. It MUST handle `33`-bit timestamp wrap and MUST ignore unknown stream types.

#### Scenario: Packets not aligned to frames
- **WHEN** a transport stream carries `1,080` frames in `1,086` packets that begin in the middle of coded units
- **THEN** the result contains exactly `1,080` frames

#### Scenario: Timestamp wrap
- **WHEN** a stream's timestamps wrap past `2^33`
- **THEN** the duration is correct and audio and video stay in sync

#### Scenario: Malformed transport stream
- **WHEN** a segment is truncated, loses packet sync or has no program table
- **THEN** the job fails with a typed error, without a panic or unbounded buffering

### Requirement: Seekable MP4 Output Without Re-Encoding
The result SHALL be a single `.mp4` with at most one video and one audio track, whose index precedes the media data. Media MUST be copied without re-encoding. Every source frame MUST appear once, and the audio and video offset at the end MUST be `<= 40 ms` relative to the source.

#### Scenario: Faststart verified
- **WHEN** any supported stream completes
- **THEN** the `moov` box precedes the `mdat` box, and a browser can seek without reading the whole file

#### Scenario: Codec change refused
- **WHEN** a discontinuity changes the codec configuration
- **THEN** the job fails with an unsupported-stream error, and no partial file is presented as complete

### Requirement: Crash-Safe Segments and Finalization
A segment SHALL be recorded as complete only after its bytes are durable. After a crash, the engine MUST download only incomplete segments again and restart assembly from its beginning. The finished file MUST receive the OS download mark before the non-clobbering rename, and its hash MUST be stored in the same way as for other downloads. The staging folder MUST be removed on completion, cancellation and deletion.

#### Scenario: Crash during download
- **WHEN** the daemon is killed with half of the segments complete
- **THEN** after restart the completed segments are not requested again and the result is correct

#### Scenario: Crash during assembly
- **WHEN** the daemon is killed while writing the `.mp4`
- **THEN** no file exists at the target path, and after restart assembly completes without downloading media again

#### Scenario: Download mark present
- **WHEN** a stream completes on Windows, macOS or Linux
- **THEN** the file carries that system's download mark with the sanitized page or playlist URL

#### Scenario: Not enough space for staging
- **WHEN** a finite size estimate shows that twice the media size will not fit on the target volume
- **THEN** the job is refused before segments are requested, unless an overflow folder with enough space is configured

### Requirement: Assembly Performance and Progress
Assembly SHALL sustain `>= 150 MB/s` on the reference CI machine and SHALL add `<= 96 MB` of memory for a two-hour stream. While assembling, the job MUST report the `Finalizing` state with progress. The `50 ms` completion target for ordinary downloads SHALL NOT apply to stream jobs.

#### Scenario: Assembly speed measured
- **WHEN** the benchmark assembles a two-hour test stream
- **THEN** speed and memory meet both targets, and the results are recorded in the Phase 7 baseline document

### Requirement: Native Engine Starts No Process
The native engine MUST NOT start `yt-dlp`, FFmpeg or any other program, and MUST NOT switch to one on its own. When a stream is unsupported, it SHALL return a specific reason, so that a client can offer `yt-dlp` as a separate user action.

#### Scenario: Unsupported stream
- **WHEN** a stream uses an unsupported codec and `yt-dlp` is installed
- **THEN** the job fails with the reason, no process is started, and the client may offer the other method

#### Scenario: Works without sidecars
- **WHEN** no sidecar is installed
- **THEN** a supported HLS or DASH stream is saved successfully
