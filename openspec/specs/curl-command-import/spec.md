# curl-command-import Specification

## Purpose

Defines how a pasted `curl` command becomes a download request without running anything, reading local files, or weakening security settings.

## Requirements

### Requirement: Browser-Compatible Command Parsing
The parser SHALL accept `curl` commands as copied from Chromium and Firefox in their POSIX (`'…'`, `"…"`, `$'…'`) and Windows `cmd` (`^`) forms, including line continuations. It SHALL extract one URL, the request headers and an optional file name. Input MUST be limited to `64 KiB`.

#### Scenario: POSIX and Windows forms agree
- **WHEN** the same request is copied from a browser as "cURL (bash)" and as "cURL (cmd)"
- **THEN** both produce the same URL and headers

#### Scenario: Headers of the browser's own connection
- **WHEN** a copied command contains `Accept-Encoding`, `Connection: keep-alive` or `TE: trailers`, which browsers add for themselves
- **THEN** the header is left out with a visible warning, and the rest of the command is used

#### Scenario: Unbalanced quoting
- **WHEN** the input ends inside a quoted string, or exceeds `64 KiB`
- **THEN** parsing fails with a typed error and no request is created

#### Scenario: More than one URL
- **WHEN** the command contains two URLs or `--next`
- **THEN** it is refused with an explanation

### Requirement: No Execution or File Access
The parser MUST NOT start a process, expand variables, run command substitutions, or read any file. It MUST refuse `-K`/`--config`, `@file` values, cookie-file arguments, request bodies, uploads, and methods other than `GET`. An unknown option MUST be refused by name.

#### Scenario: Shell syntax stays text
- **WHEN** the command contains `$(id)`, backticks, `; rm -rf ~` or `%PATH%`
- **THEN** nothing is executed or expanded, and text after the `curl` command causes a refusal

#### Scenario: File references refused
- **WHEN** the command contains `-H @secrets.txt`, `-b cookies.txt`, `-d @body.json` or `-K config`
- **THEN** it is refused and no file is opened

### Requirement: Output Name Is a Plain File Name
The value of `-o` or `--output` MUST be used only as a file name. A value that contains `/`, `\`, `..`, a drive prefix, a stream colon or control characters, or that is a reserved device name, MUST be refused. The accepted name MUST pass the same sanitizer as every other download name. `--output-dir` and `--create-dirs` MUST be refused.

#### Scenario: Absolute path refused
- **WHEN** a pasted command contains `-o /etc/cron.d/pwn`, `-o ..\..\x.exe` or `-o C:\Windows\x.dll`
- **THEN** the command is refused, and the path is not reduced to its last part

#### Scenario: Plain name accepted
- **WHEN** a pasted command contains `-o report.pdf`
- **THEN** the download uses that name in the folder chosen by the user or by routing rules

### Requirement: Credentials Stay Hidden
`-u`/`--user` MUST be refused with advice to use a stored credential. Header and cookie values MUST be held as redacted values and MUST NOT appear in errors, logs or debug output. The CLI SHALL read the command from standard input through `downdeck add --curl -`, and MUST NOT accept it as an argument.

#### Scenario: Plaintext credentials refused without echo
- **WHEN** the command contains `-u admin:hunter2`
- **THEN** it is refused, and `hunter2` appears in no message or log

#### Scenario: Error text is clean
- **WHEN** parsing fails after a `Cookie` or `Authorization` header has been read
- **THEN** the error names the problem option and contains no header value

#### Scenario: Command given as an argument
- **WHEN** a user runs `downdeck add --curl "curl https://…"`
- **THEN** the CLI exits with code `2` and explains how to use standard input

### Requirement: Security Settings Cannot Be Weakened
Options that disable certificate checks, select a proxy or change name resolution MUST have no effect on the download. `-k`, `-x` and similar options SHALL be ignored with a visible warning. Extracted headers MUST pass the same validation as headers on any other enqueue request.

#### Scenario: Insecure flag ignored
- **WHEN** a command contains `-k` and its host has an invalid certificate
- **THEN** a warning is shown and the download fails certificate verification

#### Scenario: Reserved header refused
- **WHEN** a command contains `-H "Host: internal"` or `-H "Content-Length: 5"`
- **THEN** the request is refused by header validation

#### Scenario: Review before start
- **WHEN** a command is pasted into the desktop dialog
- **THEN** the URL, file name and header names are shown for review, header values are masked, and nothing is downloaded until the user confirms
