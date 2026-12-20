<p align="center">
  <img src="crates/passany/assets/icon.svg" width="112" alt="PassAny logo">
</p>

<h1 align="center">PassAny</h1>

<p align="center"><b>One keyboard and mouse for every computer on your desk.</b></p>

<p align="center">
  <img alt="Windows" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?logo=windows&logoColor=white">
  <img alt="macOS" src="https://img.shields.io/badge/macOS-11%2B-000000?logo=apple&logoColor=white">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-1.100-B7410E?logo=rust&logoColor=white">
  <img alt="LAN only" src="https://img.shields.io/badge/network-LAN%20only-2ea44f">
  <img alt="mTLS" src="https://img.shields.io/badge/transport-QUIC%20%2B%20mTLS-6f42c1">
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-Apache--2.0-blue"></a>
  <a href="https://github.com/Dyaln2012516/passany/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Dyaln2012516/passany/actions/workflows/ci.yml/badge.svg?branch=master"></a>
</p>

<p align="center"><a href="README.zh-CN.md">简体中文</a> · English</p>

<p align="center">
  <img src="docs/screenshot.png" width="720" alt="PassAny main window">
</p>

PassAny is a software KVM. Push the pointer off the edge of one screen and it shows up on the next machine, keyboard included. Copy on one, paste on the other. Drag a file across. Everything stays on your local network: no account, no relay server.

## Features

- **Mouse and keyboard sharing** between Windows and macOS: modifiers, F-keys, arrows, keypad and key repeat. The target OS handles its own input method, so Chinese/Japanese IMEs work as usual.
- **Arrange devices on a canvas.** Drag the device tiles; they snap flush to the left, right, top or bottom of each other, and that layout decides which edge leads where. Scroll or pinch to zoom, drag the background to pan, double-click to fit.
- **Edge crossing that doesn't misfire.** The pointer has to be within 2 px of the edge *and* still moving outward. Hovering near an edge never switches.
- **Hotkeys.** `Ctrl+Alt+1…9` (`Cmd+Alt+1…9` on a Mac) jumps to device N. `Ctrl+Alt+Shift+Esc` releases every key and takes control back locally.
- **Cmd/Ctrl mapping.** With *Map Cmd/Opt* on (the default), Cmd on a Mac acts as Ctrl on Windows and the other way round.
- **Clipboard sync:** text, HTML, RTF and images. Items marked private by password managers are skipped.
- **Files and folders:** copy and paste, or drag and drop, in both directions. Transfers are chunked and checked with SHA-256.
- **Finds peers by itself** over mDNS on the LAN; wired adapters are preferred over Wi-Fi, VPN and virtual adapters are ignored.
- **Pairing** with an 8-character code, plus an optional secret.
- **Tray app** with pause, start at login and 12 UI languages (简体中文, 繁體中文, English, 日本語, 한국어, Español, Français, Deutsch, Português, Русский, العربية, हिन्दी).
- **Small:** around 20–30 MB of memory when idle, near-zero CPU.
- **Packages:** Windows installer or portable zip, macOS DMG.

## Install

| Platform | Package | Notes |
| --- | --- | --- |
| Windows 7 SP1 or later (64-bit) | `PassAny-Setup-<ver>.exe` | Per-user install to `%LOCALAPPDATA%\Programs\PassAny`, shortcuts, start at sign-in, inbound firewall rule. |
| Windows 7 SP1 or later (64-bit) | `PassAny-<ver>-portable.zip` | Unzip and run. Settings stay in `passany-data` next to the exe; no registry, no firewall rule. |
| macOS 11+ | `PassAny-<ver>.dmg` | Drag PassAny into Applications. |

Download the latest packages from the [latest release](https://github.com/Dyaln2012516/passany/releases/latest): `PassAny-<ver>.dmg` for macOS, `PassAny-Setup-<ver>.exe` for the Windows installer, and `PassAny-<ver>-portable.zip` for the Windows portable build. You can also build the packages yourself (see below).

## Quick start

1. Run PassAny on both machines, connected to the same LAN.
2. On machine A, copy its pairing code (the copy button next to the code).
3. On machine B, click **+ Add device**, enter A's code (and A's secret, if A set one), then **Pair**. You'll see the result within 10 seconds.
4. Arrange the tiles to match your desk, then move the pointer across.

Paired machines reconnect by themselves on later launches.

### macOS permissions

PassAny needs **Accessibility** and **Input Monitoring** (System Settings → Privacy & Security). The status line at the bottom-left of the window tells you if either is missing. If macOS asks whether PassAny may accept incoming network connections, click **Allow**.

## Security

- **Mutual TLS with pinned certificates.** Every install generates its own certificate. After pairing, each side pins the other's SHA-256 fingerprint; unknown certificates only get a short pairing-only session and are dropped after 20 s.
- **SPAKE2 pairing.** The code and the optional secret never cross the wire. The exchange is bound to the TLS session, so it can't be replayed on another connection.
- **Pairing uses an Argon2id key**, salted with the certificate fingerprint. The local UI also stores the configured secret so it can restore the field after a restart.
- **Rate limits.** After 5 failed attempts an address is locked out for 30 s, doubling up to an hour, plus a global cap of 20 failures per 10 minutes.
- **LAN only, no server.** Discovery is mDNS (`_passany._udp.local`), traffic is QUIC on UDP 24800. Nothing leaves your network.

## Architecture

```mermaid
flowchart LR
  subgraph app["crates/passany (app)"]
    UI["Slint window + tray"]
    NET["net: sessions, pairing, sync"]
    CFG["config (passany.conf)"]
  end
  subgraph core["crates/core"]
    CTRL["control: edges, focus, keys"]
    TOPO["topology: layout, snapping"]
    PROTO["proto + QUIC/mTLS"]
    PAIR["pairing: SPAKE2, Argon2id"]
    XFER["clipboard + file transfer"]
  end
  subgraph plat["platforms/*"]
    WIN["windows: hooks, SendInput"]
    MAC["macos: event tap, CGEvent"]
    LNX["linux: X11 / Wayland"]
  end
  UI <--> NET
  NET --> CTRL
  NET --> PROTO
  NET --> PAIR
  CTRL --> TOPO
  NET --> XFER
  CTRL <--> plat
  PROTO <-. "QUIC, UDP 24800" .-> PEER(("peer"))
  NET -. "mDNS discovery" .-> PEER
```

| Path | Contents |
| --- | --- |
| `crates/core` | Protocol, QUIC/TLS, topology, key mapping, pairing, clipboard rules, file transfer |
| `crates/passany` | The app: Slint UI, tray, networking, config |
| `crates/passany-setup` | Windows installer |
| `platforms/windows` | Low-level hooks, `SendInput`, displays, clipboard, drag and drop, firewall rule |
| `platforms/macos` | CoreGraphics event tap, cursor, NSPasteboard, Finder drops, tray |
| `platforms/linux` | X11 and Wayland backends (not tested on hardware yet) |

## Build from source

Rust toolchain pinned in `rust-toolchain.toml`.

```bash
# macOS (writes dist/macos/PassAny.app and PassAny-<ver>.dmg)
cargo test
./scripts/package.sh
```

```powershell
# Windows (add -BumpPatch when publishing the next patch version)
cargo test
powershell -ExecutionPolicy Bypass -File .\scripts\package.ps1 -BumpPatch
```

`package.sh` signs the app with an Apple Development or Developer ID identity if your keychain has one (override with `PASSANY_SIGN_ID`), otherwise ad-hoc. A stable signature keeps the macOS permissions across updates.

## Configuration

Settings, the certificate and paired peers live in:

| OS | Location |
| --- | --- |
| Windows | `%APPDATA%\passany` |
| macOS | `~/Library/Application Support/passany` |
| Linux | `$XDG_CONFIG_HOME/passany` |
| Portable | `passany-data` next to the executable, if that folder exists |

Set `PASSANY_CONFIG` to use a different folder.

`passany.conf` is plain text, one `key=value` per line (`#` starts a comment). The UI writes most of it; these are the keys you may want to edit or check by hand:

| Key | Meaning |
| --- | --- |
| `name=…` | This device's name, as shown on the other machines. |
| `map_modifiers=false` | Turn off the Cmd/Ctrl mapping (on by default). |
| `lang=…` | UI language. |
| `edge=<device> <left\|right\|top\|bottom> <device>` | Pin which neighbour lies past one edge of a device. This wins over the canvas layout. |
| `manual=<host>:<port>` | A peer to contact directly, for networks where mDNS discovery doesn't work. |

Example:

```
edge=laptop right desktop
```

The file also holds the pairing code, the configured secret, its derived (Argon2id) form, and the paired peers. Don't copy it to another machine or publish it.

## Troubleshooting

- **Peers don't see each other.** Both machines must be on the same LAN/subnet, and UDP 24800 must be allowed. On Windows the installer adds the firewall rule; the portable build may trigger a Windows prompt instead.
- **macOS: pointer or keys don't move to the other machine.** Check Accessibility and Input Monitoring. After an update with a different signature, toggle PassAny off and on in both lists.
- **macOS: pairing times out.** A pending "accept incoming connections" prompt blocks traffic until you answer it.
- **Stuck modifier or lost control.** Press `Ctrl+Alt+Shift+Esc`.

## Built with Slint

The PassAny user interface is built with [Slint](https://slint.dev), used under the [Slint Royalty-free License 2.0](docs/third-party/Slint-Royalty-free-2.0.md). Other third-party components are listed in [docs/third-party](docs/third-party/README.md).

<p align="center"><a href="https://slint.dev"><img src="docs/third-party/MadeWithSlint-logo-whitebg.png" width="160" alt="Made with Slint"></a></p>

## Contributing

Contributions are welcome: bug reports, ideas, documentation and code. Please read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request, and follow the [Code of Conduct](CODE_OF_CONDUCT.md).

- Report bugs and request features with the [issue templates](https://github.com/Dyaln2012516/passany/issues/new/choose).
- Ask questions in [Discussions](https://github.com/Dyaln2012516/passany/discussions).
- Report security issues privately as described in [SECURITY.md](SECURITY.md).

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

If you redistribute PassAny or build on it, keep the NOTICE file and credit the original project: **PassAny by 猛码 (mengma)** — https://github.com/Dyaln2012516/passany
