# Downdeck plugins (ABI v1)

Plugins are WebAssembly modules run by `downdeck-plugin-host`, a separate sandbox process. Plugin
support is **off by default**: build the daemon with `--features plugins` and put
`downdeck-plugin-host` next to `downdeck-daemon`.

```sh
cargo build --release -p dm-daemon --features plugins
cargo build --profile dist -p dm-plugins --bin downdeck-plugin-host
```

| Example | Hook | What it does |
|---|---|---|
| [`example-extractor`](example-extractor/plugin.wat) | `extract` | `GET`s an index page from its one approved host and returns the `https://` URLs in it |
| [`example-post-hook`](example-post-hook/plugin.wat) | `post_hook` | Turns a completed download's category into a tag |

The daemon runs `post_hook` plugins automatically when a download completes. `extract` runs only when
you ask for it with `downdeck plugin extract <id> <url>`; adding a download never runs a plugin.

## Install

```sh
downdeck plugin install examples/plugins/example-post-hook        # shows what it asks for
downdeck plugin install examples/plugins/example-post-hook --yes  # approves that SHA-256 and installs
downdeck plugin list
downdeck plugin verify example-post-hook
downdeck plugin extract example-extractor https://example.test/page  # install example-extractor first
downdeck plugin disable example-post-hook
downdeck plugin enable example-post-hook
downdeck plugin remove example-post-hook
```

These commands only work against the local daemon. The `/v1/plugins*` routes are never served by
the remote listener.

## Package layout

A package is a directory with `manifest.json` (at most 64 KiB) and the module it names (at most
8 MiB).

```json
{
  "schema": 1,
  "id": "example-extractor",
  "name": "Example Extractor",
  "version": "1.0.0",
  "description": "…",
  "author": "…",
  "wasm_file": "plugin.wasm",
  "wasm_sha256": "<64 lowercase hex>",
  "hooks": ["extract"],
  "capabilities": {
    "http_get_hosts": ["cdn.example.test"],
    "read_completed_metadata": false
  },
  "signature_ed25519_b64": "…",
  "signer_pubkey_ed25519_b64": "…"
}
```

- `id`: `[a-z0-9][a-z0-9._-]{1,63}` (`install` is reserved). `version`: `MAJOR.MINOR.PATCH`.
- `wasm_file`: a single file name ending in `.wasm`.
- `http_get_hosts`: at most 16 exact lowercase host names. No wildcards, IP addresses, ports,
  `localhost` or private suffixes.
- Unknown fields are rejected.

## Guest ABI

No WASI. Any import other than the two below is refused.

Exports:

| Export | Signature | Meaning |
|---|---|---|
| `memory` | memory | Linear memory (at most 32 MiB) |
| `downdeck_alloc` | `(len: i32) -> i32` | Buffer the host copies the hook input into |
| `downdeck_extract` / `downdeck_post_hook` | `(in_ptr: i32, in_len: i32) -> i64` | Returns `(out_ptr << 32) \| out_len` of UTF-8 JSON output (at most 1 MiB) |

Imports (module `env`):

| Import | Signature | Result |
|---|---|---|
| `host_http_get` | `(url_ptr, url_len, out_ptr, out_cap) -> i32` | Bytes written; `-1` fetch failed; `-2` response larger than `out_cap` or 2 MiB |
| `host_log` | `(level, msg_ptr, msg_len)` | At most 512 bytes per line, 32 lines per call |

A URL outside `http_get_hosts`, or one that resolves to a private, loopback or link-local address,
ends the whole invocation with `capability_denied` and the sandbox process is killed. Requests use
the daemon's network settings (DoH, NIC binding, VPN kill-switch). Redirects must stay on the same
origin. No cookies or credentials are sent. At most 10 `host_http_get` calls are allowed per invocation.

A module with a `start` function is refused. Each call has 50,000,000 fuel, a 32 MiB memory cap and
a 30 s wall-clock limit.

`post_hook` input (only for plugins granted `read_completed_metadata`):

```json
{"filename":"a.zip","total_bytes":1234,"blake3":"…","sha256":"","category":"archive"}
```

A plugin without `read_completed_metadata` is not run after downloads. `sha256` is set when the
daemon verified a SHA-256 for the download (an HTTP download with an expected SHA-256); otherwise it
is empty.

`extract` input is `{"url":"https://…"}` (`http` or `https`, no credentials, at most 8192 bytes) and
its output must be JSON.

## Signing

The Ed25519 signature covers every manifest field except the two signature fields, so changing the
module hash, hooks or capabilities invalidates it. A signature shows the package is unchanged since
whoever holds that key signed it. It does not say who that is: approval shows the signer
fingerprint, and upgrades must come from the same signer.

```sh
cargo run -p dm-plugins --features supervisor --example sign_plugin -- keygen my-plugin.key
cargo run -p dm-plugins --features supervisor --example sign_plugin -- sign my-plugin.key path/to/package
```

`sign` recomputes `wasm_sha256` from the module, then signs. Keep the key file private.

Unsigned packages install only with `--allow-unsigned` and are listed as `unsigned`.

> The checked-in examples are signed with a key whose seed is public in the tests. It is a fixture,
> not a trust anchor.

To rebuild the example fixtures after editing a `.wat` file:

```sh
DOWNDECK_REGEN_FIXTURES=1 cargo test -p dm-plugins --test examples_e2e checked_in
```
