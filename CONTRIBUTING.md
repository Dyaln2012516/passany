# Contributing to PassAny

Thanks for your interest in PassAny. Bug reports, ideas, documentation and code are all welcome. [简体中文版](CONTRIBUTING.zh-CN.md)

By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Reporting bugs and asking questions

- **Bugs:** open a [bug report](https://github.com/Dyaln2012516/passany/issues/new?template=bug_report.yml). Include the PassAny version, the OS and version of each machine, and steps to reproduce. Remove pairing codes, secrets, IP addresses and other private data from logs before posting.
- **Feature requests:** open a [feature request](https://github.com/Dyaln2012516/passany/issues/new?template=feature_request.yml).
- **Questions:** use [Discussions](https://github.com/Dyaln2012516/passany/discussions).
- **Security issues:** do not open a public issue. Follow [SECURITY.md](SECURITY.md).

Issues labelled [`good first issue`](https://github.com/Dyaln2012516/passany/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22) and [`help wanted`](https://github.com/Dyaln2012516/passany/issues?q=is%3Aissue+is%3Aopen+label%3A%22help+wanted%22) are good places to start.

For larger changes, open an issue first so the approach can be agreed before you spend time on code.

## Development setup

Requirements:

- The Rust toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml) (installed automatically by `rustup`).
- Git.

### macOS

Xcode Command Line Tools (`xcode-select --install`). Packaging a DMG also needs ImageMagick (`brew install imagemagick`).

```bash
cargo build -p passany
cargo test -p passany-core -p passany -p passany-setup -p passany-macos
./scripts/package.sh    # dist/macos/PassAny.app and PassAny-<ver>.dmg
```

Running the app needs **Accessibility** and **Input Monitoring** permission for the terminal or for `PassAny.app`.

### Windows

Rust with the MSVC toolchain and the Visual Studio Build Tools (C++ workload).

```powershell
cargo build -p passany
cargo test -p passany-core -p passany -p passany-setup -p passany-windows
powershell -ExecutionPolicy Bypass -File .\scripts\package.ps1   # installer and portable zip in dist\windows
```

### Linux

The Linux backend is not tested on hardware yet. Build dependencies on Debian/Ubuntu:

```bash
sudo apt-get install -y pkg-config libfontconfig1-dev libwayland-dev libxkbcommon-dev libx11-dev
```

```bash
cargo build -p passany
cargo test -p passany-core -p passany -p passany-setup -p passany-linux
./scripts/package.sh    # dist/linux/passany
```

Some platform crates contain code that only compiles on their own OS, so build the packages for the OS you are on, as listed above.

## Code style

- Format with `cargo fmt --all`. CI checks `cargo fmt --all --check`.
- Run `cargo clippy` on the packages for your OS (see above, with `clippy` instead of `test`, plus `--all-targets`) and don't introduce new warnings.
- Keep changes focused. Match the style of the surrounding code.
- Keep the license header on new source files.

## Tests

Run `cargo test` for the packages of your OS before opening a pull request. Add tests for logic that can be tested without hardware (protocol, topology, key mapping, pointer math).

## Testing on real hardware

PassAny captures and injects input at the OS level, so unit tests can't cover everything. Changes to input capture, pointer motion, edge switching, keyboard mapping, clipboard or drag and drop must be tried between two real machines, ideally including:

- slow and fast pointer movement across the edge in both directions;
- a Bluetooth mouse and a trackpad on macOS, and a wired mouse on Windows;
- modifiers, IME input, clipboard text and images, and file copy or drag in both directions;
- reconnecting after one side restarts.

Say in the pull request which machines and input devices you tested.

## Commits

- Write commit messages in the imperative mood, summarising what changed and why, for example `Fix pointer drift after edge crossing`.
- Keep commits reasonably small and self-contained.

## Pull requests

1. Fork the repository and create a branch from `master`.
2. Make your change, run the checks above, and commit.
3. Push to your fork and open a pull request against `master`.
4. Fill in the pull request template: summary, linked issue, platforms tested, checklist.
5. CI (format, clippy, build and test on macOS, Windows and Linux) must pass. Maintainers review the change and may ask for updates. Please resolve review conversations once addressed.

Pull requests are normally squash-merged, so the pull request title becomes the commit message on `master`.

## License

PassAny is licensed under the [Apache License 2.0](LICENSE). Unless you state otherwise, any contribution you intentionally submit for inclusion in PassAny is licensed under Apache-2.0, without additional terms or conditions, as described in section 5 of the license. No CLA is required.

You may optionally sign off your commits with `git commit -s` ([Developer Certificate of Origin](https://developercertificate.org/)) to state that you have the right to submit the change.
