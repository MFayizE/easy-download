<p align="center">
  <a href="https://mfayize.github.io/downdeck/"><img src="docs/assets/banner.webp" width="100%" alt="Many threads, one file. Woven in white on blue cloth, with the Downdeck logo sewn on" /></a>
</p>

<p align="center">
  <b>Downdeck is a free, open-source download manager for Windows, macOS and Linux.</b><br />
  It loads a file over several connections at once, goes on after a break, and tells you why a download is slow.
</p>

<p align="center">
  <a href="https://github.com/MFayizE/downdeck/releases"><img alt="Newest version" src="https://img.shields.io/github/v/release/MFayizE/downdeck?include_prereleases&label=version&color=1f5fd1&labelColor=0b1220" /></a>
  <a href="https://github.com/MFayizE/downdeck/actions/workflows/ci.yml"><img alt="Tests" src="https://img.shields.io/github/actions/workflow/status/MFayizE/downdeck/ci.yml?branch=main&label=tests&labelColor=0b1220" /></a>
  <a href="#licence"><img alt="Licence: MIT or Apache-2.0" src="https://img.shields.io/badge/licence-MIT%20or%20Apache--2.0-1f5fd1?labelColor=0b1220" /></a>
  <a href="#download"><img alt="Runs on Windows, macOS and Linux" src="https://img.shields.io/badge/runs%20on-Windows%20%7C%20macOS%20%7C%20Linux-1f5fd1?labelColor=0b1220" /></a>
</p>

<p align="center">
  <a href="https://mfayize.github.io/downdeck/"><b>Website</b></a> &nbsp;&nbsp;
  <a href="#download"><b>Download</b></a> &nbsp;&nbsp;
  <a href="#what-it-does"><b>Features</b></a> &nbsp;&nbsp;
  <a href="#pictures"><b>Pictures</b></a> &nbsp;&nbsp;
  <a href="#build-it-yourself"><b>Build</b></a> &nbsp;&nbsp;
  <a href="#take-part"><b>Take part</b></a>
</p>

<img src="docs/assets/screens/window.webp" width="100%" alt="The Downdeck window, cut in two: light mode on the left, dark mode on the right" />

## Download

The [website](https://mfayize.github.io/downdeck/#download) picks the right file for your computer. All files are on the **[release page](https://github.com/MFayizE/downdeck/releases)**.

| System | File to take |
| :--- | :--- |
| **Windows** | `…_x64-setup.exe`, or `…_arm64-setup.exe` for ARM processors. There is an `.msi` as well |
| **macOS** | `…_aarch64.dmg` for Apple silicon, `…_x64.dmg` for Intel |
| **Linux** | `.deb`, `.rpm` or `.AppImage`, for Intel, AMD and ARM processors |
| **Without installing** | `downdeck-portable-…`. It keeps its data in its own folder and has the `downdeck` command in it |
| **Home server** | the container image, see [Run it on a home server](#run-it-on-a-home-server) |

**This is an early version, and it has no paid signature yet.** Your system says so at the first start:

- **Windows:** choose *More info*, then *Run anyway*.
- **macOS:** open *System Settings*, *Privacy & Security*, and choose *Open Anyway*.

To be sure that your file is the one that was built here, compare it with `SHA256SUMS` on the release page, or let GitHub check where it comes from:

```sh
gh attestation verify <file> --repo MFayizE/downdeck
```

## What it does

### Fast, without pushing

- **Several connections for one file.** Downdeck starts with two and adds one at a time, up to 8, or 16 if you allow it. It measures after each step, and a server that says "slow down" gets fewer.
- **No joining at the end.** Each connection writes straight into its place in the file. A file of 10 GiB is complete 8.5 ms after its last piece.
- **HTTP/1.1, HTTP/2 and HTTP/3**, chosen by itself.
- **"Why is this slow?"** Every download answers that from its own measurements: your limit, the schedule, the server, the disk, too few peers. When it does not know, it says so.

### It goes on

- A lost connection, a closed laptop or a crash does not start the file over, as long as the server can send parts of it. After a crash, 16 MiB at most load again.
- **An expired link is no loss.** Click the download on its page once more. Downdeck checks that it is the same file and goes on.
- Close the window, and a small service in the background keeps loading.

### Almost any address

| | |
| :--- | :--- |
| **Web** | `http`, `https`, numbered files such as `part-[01-24].zip`, and copied `curl` commands, which are read and never run |
| **Video streams** | Unprotected HLS and DASH streams as one `.mp4`, without any other program. For sites such as YouTube, Downdeck can load the free helper `yt-dlp` for you |
| **Torrents** | `.torrent` files and magnet links, with web seeds. It uploads nothing until you choose how much to share |
| **Several mirrors** | Metalink files, or simply all addresses of the same file |
| **Clouds and code** | S3 and compatible storage (`s3://`), Hugging Face (`hf://`), GitHub releases (`gh://`) |
| **Servers** | SFTP and FTPS. Plain FTP only when you allow it, because it protects nothing |
| **Closed doors** | Sites that ask for a name and a password, and files in your own network, such as on a NAS |

### In your browser

The extension hands your downloads over, puts a download button on videos, and collects all links of a page, or of all pages of a list. Hold Alt while you click, and the browser keeps that one download.

- **Chrome, Edge, Brave and other Chromium browsers:** the extension comes with the app. *Settings, Browser and video* shows the three steps to add it.
- **Firefox:** the extension is finished, but Firefox only keeps extensions from Mozilla's store, and it is not there yet.

### Order in your downloads

- Folders by rules, by type of file or by website
- The order of the waiting downloads is yours: drag them, or put one first
- Queues with their own limits and hours, a speed plan for each hour of the week, and a limit for a single download
- A folder to watch: put in a list of links or a torrent, and it is added
- A search over everything you have ever loaded
- A pause on metered connections. The computer stays awake while something loads, and can switch itself off when all is done
- "Download again" for a file that is gone, and the recycle bin for a file that you delete

### After the download

- Checks with SHA-256, SHA-512, BLAKE3 or MD5, and minisign signatures of publishers you trust
- Unpacks `zip`, `7z` and `tar`, also with a password, each into a folder of its own. `rar` needs a free helper
- Turns a video into MP3 or MP4, or cuts out a part, with the free helper `FFmpeg`
- Scans with your own virus scanner, or asks VirusTotal without sending the file
- Starts your program or calls your webhook

Unpacking, converting, scanning, programs and webhooks only happen when you ask for them.

## Pictures

Every window exists in light and dark mode, and can follow your system.

<table>
  <tr><th>Light</th><th>Dark</th></tr>
  <tr><td colspan="2"><b>All downloads</b><br />One list with state, speed and time left. Click a picture to see it large.</td></tr>
  <tr>
    <td align="center" width="50%"><img src="docs/assets/screens/list-light.webp" alt="All downloads, light mode" /></td>
    <td align="center" width="50%"><img src="docs/assets/screens/list-dark.webp" alt="All downloads, dark mode" /></td>
  </tr>
  <tr><td colspan="2"><b>Details</b><br />Everything about one download, and the reason why it is slow.</td></tr>
  <tr>
    <td align="center" width="50%"><img src="docs/assets/screens/details-light.webp" alt="Details, light mode" /></td>
    <td align="center" width="50%"><img src="docs/assets/screens/details-dark.webp" alt="Details, dark mode" /></td>
  </tr>
  <tr><td colspan="2"><b>First start</b><br />Connect your browsers and choose free helpers. Only what you tick is loaded.</td></tr>
  <tr>
    <td align="center" width="50%"><img src="docs/assets/screens/first-start-light.webp" alt="First start, light mode" /></td>
    <td align="center" width="50%"><img src="docs/assets/screens/first-start-dark.webp" alt="First start, dark mode" /></td>
  </tr>
  <tr><td colspan="2"><b>Speed and network</b><br />Limits, connections and a plan for each hour of the week.</td></tr>
  <tr>
    <td align="center" width="50%"><img src="docs/assets/screens/settings-light.webp" alt="Speed and network, light mode" /></td>
    <td align="center" width="50%"><img src="docs/assets/screens/settings-dark.webp" alt="Speed and network, dark mode" /></td>
  </tr>
  <tr><td colspan="2"><b>All links of a page</b><br />Collected by the browser extension, sorted and ready to send.</td></tr>
  <tr>
    <td align="center" width="50%"><img src="docs/assets/screens/links-light.webp" alt="All links of a page, light mode" /></td>
    <td align="center" width="50%"><img src="docs/assets/screens/links-dark.webp" alt="All links of a page, dark mode" /></td>
  </tr>
  <tr><td colspan="2"><b>Browser extension</b><br />Finds the videos of a page and shows what was sent.</td></tr>
  <tr>
    <td align="center" width="50%"><img src="docs/assets/screens/popup-light.webp" width="300" alt="Browser extension, light mode" /></td>
    <td align="center" width="50%"><img src="docs/assets/screens/popup-dark.webp" width="300" alt="Browser extension, dark mode" /></td>
  </tr>
  <tr><td colspan="2"><b>On your phone</b><br />The list of your home server.</td></tr>
  <tr>
    <td align="center" width="50%"><img src="docs/assets/screens/phone-light.webp" width="260" alt="On your phone, light mode" /></td>
    <td align="center" width="50%"><img src="docs/assets/screens/phone-dark.webp" width="260" alt="On your phone, dark mode" /></td>
  </tr>
</table>

## What it needs

Measured in December 2026 on a laptop with an Intel i5-9300H and Windows 11.

| | |
| :--- | ---: |
| Memory while waiting in the tray | 9.2 MB |
| Memory with the window open and four downloads | 106 MB |
| Completing a file of 10 GiB after its last piece | 8.5 ms |
| Searching 50,000 past downloads, 95 of 100 searches | under 22 ms |

How each number was measured is in [`docs/benchmarks/`](docs/benchmarks).

## Privacy and safety

- No account, no adverts, no usage data.
- Once a day, Downdeck asks GitHub for the number of the newest version. It sends nothing about you and installs nothing, and you can switch it off.
- No open network port, unless you start the server yourself.
- Passwords and keys go into the password store of your system. The portable version forgets them when it closes.
- Downloads can be tied to your VPN. If the VPN drops, they stop. A proxy (HTTP or SOCKS5) counts for everything that Downdeck loads.
- Archives cannot write outside their folder, and unpacking stops when an archive turns out far too big.
- Files keep the mark "from the internet", so that your system still warns you.

**What it does not do:** break copy protection, get around paywalls or captchas, or install a helper that you did not choose.

How to report a security problem is in [SECURITY.md](SECURITY.md). Please do not open a public issue for it.

## In the terminal

The `downdeck` command is in the portable version and in the container image.

```sh
downdeck add https://example.org/image.iso        # load a file
downdeck add --dir ~/Films --max-bps 5M <address>  # into a folder, not faster than 5 MB/s
downdeck add --seed-ratio 1 "magnet:?xt=…"         # a torrent, shared until others got its size once
downdeck list                                     # all downloads with their ids
downdeck why <id>                                 # why is this one slow?
downdeck stream add https://example.org/talk/master.m3u8
downdeck tui                                      # the list in the terminal
downdeck mcp                                      # let an AI assistant read the list
```

`downdeck mcp` can only read. Started with `--allow-write` it may also add, pause and resume downloads. It can never delete anything. `downdeck help` lists all commands, and `--json` gives output for scripts.

## Run it on a home server

The container image has the service, the `downdeck` command and a web page that fits a phone. It needs about 45 MB on the disk, has no shell inside, and speaks only TLS.

```sh
docker pull ghcr.io/mfayize/downdeck:0.1.0
```

The [guide for Docker and systemd](docs/deployment/docker-and-systemd.md) leads you through the certificate, the first key and the start. The desktop app can then hand a download over to that server.

## How it is made

One service in the background does the work. Everything you see only talks to it.

```mermaid
flowchart LR
  app["Desktop app<br/>Tauri and Svelte"] --> daemon
  ext["Browser extension"] --> host["Native host"] --> daemon
  cli["downdeck<br/>commands, tui, mcp"] --> daemon
  web["Web page"] -- "TLS, only if you start it" --> daemon
  daemon["downdeck-daemon<br/>Rust"] --> net["Connections<br/>HTTP, torrents, SFTP, streams"]
  daemon --> disk["Files<br/>each piece in its place"]
  daemon --> db[("SQLite<br/>list and history")]
```

<details>
<summary><b>The 13 crates</b></summary>
<br />

| Crate | What it does |
| :--- | :--- |
| [`dm-core`](crates/dm-core) | Rules without input or output: states, scheduler, folders, renewed links |
| [`dm-net`](crates/dm-net) | HTTP/1.1, HTTP/2, HTTP/3, proxies, DNS over HTTPS, protection against requests into private networks |
| [`dm-storage`](crates/dm-storage) | Writes each piece into its place and hashes on the way |
| [`dm-db`](crates/dm-db) | SQLite: one writer, search, recovery after a crash |
| [`dm-protocols`](crates/dm-protocols) | Metalink, BitTorrent, SFTP, FTPS, S3, Hugging Face, GitHub |
| [`dm-postproc`](crates/dm-postproc) | Archives, helpers, virus scans, hooks, the store for secrets |
| [`dm-platform`](crates/dm-platform) | Everything that differs between systems. The only crate with `unsafe` |
| [`dm-protocol`](crates/dm-protocol) | The messages between the service and its clients |
| [`dm-ipc`](crates/dm-ipc) | The local connection, and the optional one over the network |
| [`dm-daemon`](crates/dm-daemon) | The service |
| [`dm-cli`](crates/dm-cli) | The `downdeck` command |
| [`dm-native-host`](crates/dm-native-host) | Connects the browser extension |
| [`dm-plugins`](crates/dm-plugins) | Plugins in WebAssembly, only in builds from source. See the [examples](examples/plugins) |

The desktop app, the browser extension and the web page are in [`apps/`](apps).

</details>

The reasons behind the design are in [`docs/architecture/`](docs/architecture). What each part has to do is in [`openspec/specs/`](openspec/specs).

## Build it yourself

You need Rust 1.95 or newer and Node 22. On Windows you also need the C++ build tools of Visual Studio, and NASM (`x64`) or `clang-cl` (ARM).

```sh
git clone https://github.com/MFayizE/downdeck
cd downdeck

# The service and the command
cargo build --release -p dm-daemon
cargo build --release -p dm-cli

# Tests and checks
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
```

<details>
<summary><b>Desktop app and browser extension</b></summary>
<br />

```sh
# Desktop app
cd apps/desktop
npm ci --ignore-scripts
npm run check && npm run lint && npm test && npm run build

# Browser extension
cd ../extension
npm ci --ignore-scripts
npm run check && npm run lint && npm test && npm run build:manual
```

How the installers are put together, step by step, is in [`release.yml`](.github/workflows/release.yml). A service that also listens on the network is built with `--features remote,web-ui`.

</details>

## Take part

Bugs, ideas and questions are welcome as [issues](https://github.com/MFayizE/downdeck/issues).

Changes come in as pull requests to `main`:

1. Fork the repository and make a branch.
2. Keep a pull request to one thing, and add a test for it.
3. Run the checks above. GitHub runs the same ones and more, on all three systems, and all of them have to pass before a merge.
4. Say in the pull request what changes for the people who use Downdeck.

A new dependency needs a good reason. `unsafe` belongs into `dm-platform` only, and `unwrap()` into tests only.

## Licence

Free to use, change and share under the [MIT licence](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), whichever you prefer.

The font [Manrope](https://github.com/sharanda/manrope) (OFL 1.1) and the [Feather](https://github.com/feathericons/feather) icons (MIT) are part of the program. The helpers `yt-dlp`, `Deno` and `FFmpeg` are separate programs with their own licences, and no installer contains them.
