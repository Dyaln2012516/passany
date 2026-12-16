# 参与 PassAny 开发

感谢你关注 PassAny。欢迎提交问题反馈、建议、文档和代码。[English version](CONTRIBUTING.md)

参与本项目即表示你同意遵守[行为准则](CODE_OF_CONDUCT.md)。

## 反馈问题和提问

- **问题反馈：** 提交 [bug report](https://github.com/Dyaln2012516/passany/issues/new?template=bug_report.yml)，写明 PassAny 版本、每台机器的系统和版本，以及复现步骤。发布日志前请删除配对码、密钥、IP 地址等隐私信息。
- **功能建议：** 提交 [feature request](https://github.com/Dyaln2012516/passany/issues/new?template=feature_request.yml)。
- **使用问题：** 请到 [Discussions](https://github.com/Dyaln2012516/passany/discussions) 交流。
- **安全问题：** 不要提交公开 issue，请按 [SECURITY.md](SECURITY.md) 私下报告。

标有 [`good first issue`](https://github.com/Dyaln2012516/passany/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22) 和 [`help wanted`](https://github.com/Dyaln2012516/passany/issues?q=is%3Aissue+is%3Aopen+label%3A%22help+wanted%22) 的 issue 适合作为起点。

较大的改动请先开 issue 讨论方案，确认后再动手写代码。

## 开发环境

需要：

- [`rust-toolchain.toml`](rust-toolchain.toml) 中固定的 Rust 工具链（`rustup` 会自动安装）。
- Git。

### macOS

需要 Xcode Command Line Tools（`xcode-select --install`）。打包 DMG 还需要 ImageMagick（`brew install imagemagick`）。

```bash
cargo build -p passany
cargo test -p passany-core -p passany -p passany-setup -p passany-macos
./scripts/package.sh    # 输出 dist/macos/PassAny.app 和 PassAny-<ver>.dmg
```

运行时需要给终端或 `PassAny.app` 授予**辅助功能**和**输入监控**权限。

### Windows

需要 MSVC 工具链的 Rust 和 Visual Studio Build Tools（C++ 工作负载）。

```powershell
cargo build -p passany
cargo test -p passany-core -p passany -p passany-setup -p passany-windows
powershell -ExecutionPolicy Bypass -File .\scripts\package.ps1   # 安装程序和便携版 zip 输出到 dist\windows
```

### Linux

Linux 后端尚未在真实设备上测试。Debian/Ubuntu 上的构建依赖：

```bash
sudo apt-get install -y pkg-config libfontconfig1-dev libwayland-dev libxkbcommon-dev libx11-dev
```

```bash
cargo build -p passany
cargo test -p passany-core -p passany -p passany-setup -p passany-linux
./scripts/package.sh    # 输出 dist/linux/passany
```

部分平台 crate 含有只能在对应系统上编译的代码，因此请按上面列出的、与当前系统对应的包进行编译。

## 代码风格

- 用 `cargo fmt --all` 格式化。CI 会检查 `cargo fmt --all --check`。
- 对当前系统对应的包运行 `cargo clippy`（把上面命令中的 `test` 换成 `clippy`，并加上 `--all-targets`），不要引入新的警告。
- 改动尽量聚焦，风格与周围代码保持一致。
- 新增源文件请保留许可证头。

## 测试

提交 pull request 前，请对当前系统对应的包运行 `cargo test`。对于不依赖硬件的逻辑（协议、布局、按键映射、指针计算），请补充测试。

## 在真实设备上测试

PassAny 在系统层面捕获和注入输入，单元测试无法覆盖所有情况。涉及输入捕获、指针移动、跨屏切换、按键映射、剪贴板或拖放的改动，必须在两台真实机器之间测试，最好包括：

- 两个方向上缓慢和快速地把指针移过屏幕边缘；
- macOS 上的蓝牙鼠标和触控板，Windows 上的有线鼠标；
- 修饰键、输入法输入、剪贴板文本和图片，以及两个方向的文件复制和拖放；
- 一端重启后能否自动重连。

请在 pull request 中写明测试用的机器和输入设备。

## 提交

- 提交说明用祈使句，概括改了什么、为什么改，例如 `Fix pointer drift after edge crossing`。
- 每个提交尽量小而完整。

## Pull request

1. Fork 本仓库，从 `master` 创建分支。
2. 完成修改，运行上面的检查，然后提交。
3. 推送到你的 fork，向 `master` 发起 pull request。
4. 填写 pull request 模板：概述、关联 issue、已测试平台、检查清单。
5. CI（在 macOS、Windows 和 Linux 上进行格式、clippy、编译和测试）必须通过。维护者会审核改动，可能会提出修改意见。处理完后请将对应的讨论标记为已解决。

Pull request 通常以 squash 方式合并，因此 pull request 的标题会成为 `master` 上的提交说明。

## 许可证

PassAny 使用 [Apache License 2.0](LICENSE)。除非你另有说明，你有意提交并纳入 PassAny 的任何贡献，均按该许可证第 5 条的规定以 Apache-2.0 许可发布，不附加其他条款。不需要签署 CLA。

你也可以选择用 `git commit -s` 为提交添加签名（[Developer Certificate of Origin](https://developercertificate.org/)），声明你有权提交该改动，但这不是必需的。
