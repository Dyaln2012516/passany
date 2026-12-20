<p align="center">
  <img src="crates/passany/assets/icon.svg" width="112" alt="PassAny logo">
</p>

<h1 align="center">PassAny</h1>

<p align="center"><b>一套键鼠，控制桌上所有电脑。</b></p>

<p align="center">
  <img alt="Windows" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?logo=windows&logoColor=white">
  <img alt="macOS" src="https://img.shields.io/badge/macOS-11%2B-000000?logo=apple&logoColor=white">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-1.100-B7410E?logo=rust&logoColor=white">
  <img alt="仅局域网" src="https://img.shields.io/badge/network-LAN%20only-2ea44f">
  <img alt="mTLS" src="https://img.shields.io/badge/transport-QUIC%20%2B%20mTLS-6f42c1">
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-Apache--2.0-blue"></a>
  <a href="https://github.com/Dyaln2012516/passany/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Dyaln2012516/passany/actions/workflows/ci.yml/badge.svg?branch=master"></a>
</p>

<p align="center">简体中文 · <a href="README.md">English</a></p>

<p align="center">
  <img src="docs/screenshot.png" width="720" alt="PassAny 主窗口">
</p>

PassAny 是一个软件 KVM。鼠标移出一台电脑的屏幕边缘，就到了另一台电脑上，键盘跟着走。这边复制、那边粘贴，文件直接拖过去。所有数据只在局域网内传输：不用注册账号，也没有中转服务器。

## 功能

- **键鼠共享**：Windows 与 macOS 互控，支持修饰键、F 键、方向键、小键盘和长按连发。输入法由目标系统处理，中文、日文输入照常使用。
- **画布排列设备**：拖动设备卡片，自动吸附到另一张卡片的上下左右；排列方式决定从哪条边过去到哪台机器。滚轮或双指缩放，拖动空白处平移，双击适应窗口。
- **边缘切换不误触**：指针必须在边缘 2 像素内，并且仍在向外移动才会切换，只是停在边缘附近不会跳。
- **快捷键**：`Ctrl+Alt+1…9`（Mac 上为 `Cmd+Alt+1…9`）跳到第 N 台设备；`Ctrl+Alt+Shift+Esc` 松开所有按键并立即收回控制。
- **Cmd/Ctrl 映射**：开启“映射 Cmd/Opt”（默认开启）后，Mac 的 Cmd 在 Windows 上当 Ctrl 用，反之亦然。
- **剪贴板同步**：文本、HTML、RTF 和图片。密码管理器标记为私密的内容不会同步。
- **文件和文件夹**：复制粘贴或直接拖放，双向都行；分块传输并做 SHA-256 校验。
- **自动发现**：局域网内通过 mDNS 找到对方；优先有线网卡，忽略 VPN 和虚拟网卡。
- **配对**：8 位配对码，可另设秘钥。
- **托盘常驻**：暂停共享、开机自启，界面支持 12 种语言。
- **轻量**：空闲时内存约 20–30 MB，CPU 几乎为零。
- **安装包**：Windows 安装版或便携版，macOS DMG。

## 安装

| 平台 | 安装包 | 说明 |
| --- | --- | --- |
| Windows 7 SP1 或更高版本（64 位） | `PassAny-Setup-<ver>.exe` | 按用户安装到 `%LOCALAPPDATA%\Programs\PassAny`，创建快捷方式、开机启动并添加入站防火墙规则。 |
| Windows 7 SP1 或更高版本（64 位） | `PassAny-<ver>-portable.zip` | 解压即用，设置保存在 exe 旁的 `passany-data` 文件夹，不写注册表、不加防火墙规则。 |
| macOS 11+ | `PassAny-<ver>.dmg` | 把 PassAny 拖进“应用程序”。 |

可从[最新发布页](https://github.com/Dyaln2012516/passany/releases/latest)下载安装包：macOS 用 `PassAny-<ver>.dmg`，Windows 安装版用 `PassAny-Setup-<ver>.exe`，Windows 便携版用 `PassAny-<ver>-portable.zip`。也可以按下文自行打包。

## 快速上手

1. 两台电脑都运行 PassAny，并连在同一个局域网。
2. 在 A 上复制配对码（配对码旁边的复制按钮）。
3. 在 B 上点 **+ 添加设备**，填入 A 的配对码（A 设了秘钥的话一并填上），点 **配对**，10 秒内会显示结果。
4. 按桌面实际位置排列卡片，然后把鼠标移过去。

配对过的设备之后启动会自动重连。

### macOS 权限

需要在“系统设置 → 隐私与安全性”中允许 **辅助功能** 和 **输入监控**，窗口左下角会提示缺少哪项。如果系统询问是否允许 PassAny 接受传入的网络连接，请点 **允许**。

## 安全

- **双向 TLS + 证书固定**：每次安装生成独立证书，配对后双方固定对方的 SHA-256 指纹；陌生证书只能进入配对专用会话，20 秒内未配对即断开。
- **SPAKE2 配对**：配对码和秘钥都不会在网络上传输，握手与 TLS 会话绑定，无法在其他连接上重放。
- **配对使用 Argon2id 派生值**，以证书指纹加盐。为了重启后恢复界面，本机配置也会保存已设置的秘钥。
- **限速**：同一地址失败 5 次后锁定 30 秒，之后逐次翻倍，最长 1 小时；另有全局上限，10 分钟内最多 20 次失败。
- **只走局域网，没有服务器**：发现用 mDNS（`_passany._udp.local`），数据走 UDP 24800 上的 QUIC，不出你的网络。

## 架构

```mermaid
flowchart LR
  subgraph app["crates/passany（应用）"]
    UI["Slint 窗口 + 托盘"]
    NET["net：会话、配对、同步"]
    CFG["配置 passany.conf"]
  end
  subgraph core["crates/core"]
    CTRL["control：边缘、焦点、按键"]
    TOPO["topology：排列、吸附"]
    PROTO["协议 + QUIC/mTLS"]
    PAIR["pairing：SPAKE2、Argon2id"]
    XFER["剪贴板 + 文件传输"]
  end
  subgraph plat["platforms/*"]
    WIN["windows：钩子、SendInput"]
    MAC["macos：事件 tap、CGEvent"]
    LNX["linux：X11 / Wayland"]
  end
  UI <--> NET
  NET --> CTRL
  NET --> PROTO
  NET --> PAIR
  CTRL --> TOPO
  NET --> XFER
  CTRL <--> plat
  PROTO <-. "QUIC，UDP 24800" .-> PEER(("对端"))
  NET -. "mDNS 发现" .-> PEER
```

| 路径 | 内容 |
| --- | --- |
| `crates/core` | 协议、QUIC/TLS、拓扑、按键映射、配对、剪贴板规则、文件传输 |
| `crates/passany` | 应用本体：Slint 界面、托盘、网络、配置 |
| `crates/passany-setup` | Windows 安装程序 |
| `platforms/windows` | 底层钩子、`SendInput`、显示器、剪贴板、拖放、防火墙规则 |
| `platforms/macos` | CoreGraphics 事件 tap、光标、NSPasteboard、Finder 拖放、托盘 |
| `platforms/linux` | X11 和 Wayland 后端（尚未在真机上测试） |

## 从源码构建

Rust 版本固定在 `rust-toolchain.toml`。

```bash
# macOS（输出 dist/macos/PassAny.app 和 PassAny-<ver>.dmg）
cargo test
./scripts/package.sh
```

```powershell
# Windows（发布下一个补丁版本时加上 -BumpPatch）
cargo test
powershell -ExecutionPolicy Bypass -File .\scripts\package.ps1 -BumpPatch
```

钥匙串里有 Apple Development 或 Developer ID 证书时，`package.sh` 会用它签名（可用 `PASSANY_SIGN_ID` 指定），否则使用临时签名。签名稳定，更新后 macOS 权限就不会失效。

## 配置

设置、证书和已配对设备保存在：

| 系统 | 位置 |
| --- | --- |
| Windows | `%APPDATA%\passany` |
| macOS | `~/Library/Application Support/passany` |
| Linux | `$XDG_CONFIG_HOME/passany` |
| 便携版 | 可执行文件旁的 `passany-data` 文件夹（存在时） |

设置环境变量 `PASSANY_CONFIG` 可以改用其他文件夹。

`passany.conf` 是纯文本，每行一个 `key=value`（`#` 开头为注释）。大部分内容由界面写入，下面这些可以手动修改或查看：

| 键 | 含义 |
| --- | --- |
| `name=…` | 本机名称，显示在其他电脑上。 |
| `map_modifiers=false` | 关闭 Cmd/Ctrl 映射（默认开启）。 |
| `lang=…` | 界面语言。 |
| `edge=<设备> <left\|right\|top\|bottom> <设备>` | 指定某台设备的某条边通向哪台设备，优先级高于画布排列。 |
| `manual=<主机>:<端口>` | 直接连接的对端地址，用于 mDNS 自动发现不可用的网络。 |

示例：

```
edge=laptop right desktop
```

文件里还保存着配对码、已设置的秘钥、派生（Argon2id）后的秘钥和已配对的设备。不要把它复制到别的电脑或公开。

## 常见问题

- **两台电脑互相找不到**：必须在同一个局域网/网段，并放行 UDP 24800。Windows 安装版会自动添加防火墙规则，便携版首次运行时 Windows 可能会弹窗询问。
- **macOS 上鼠标或键盘过不去**：检查辅助功能和输入监控权限。如果更新后签名变了，在两个列表里把 PassAny 关掉再打开。
- **macOS 配对超时**：“是否接受传入连接”的弹窗没点之前，网络会被拦住。
- **按键卡住或失去控制**：按 `Ctrl+Alt+Shift+Esc`。

## 基于 Slint 构建

PassAny 的界面使用 [Slint](https://slint.dev) 构建，依据 [Slint Royalty-free License 2.0](docs/third-party/Slint-Royalty-free-2.0.md) 使用。其他第三方组件见 [docs/third-party](docs/third-party/README.md)。

<p align="center"><a href="https://slint.dev"><img src="docs/third-party/MadeWithSlint-logo-whitebg.png" width="160" alt="Made with Slint"></a></p>

## 参与贡献

欢迎提交问题反馈、建议、文档和代码。发起 pull request 前请阅读[贡献指南](CONTRIBUTING.zh-CN.md)，并遵守[行为准则](CODE_OF_CONDUCT.md)。

- 反馈问题和提出功能建议，请使用 [issue 模板](https://github.com/Dyaln2012516/passany/issues/new/choose)。
- 使用方面的问题，请到 [Discussions](https://github.com/Dyaln2012516/passany/discussions) 交流。
- 安全问题请按 [SECURITY.md](SECURITY.md) 私下报告。

## 许可证

Apache License 2.0，详见 [LICENSE](LICENSE) 和 [NOTICE](NOTICE)。

转载、分发或基于本项目二次开发时，请保留 NOTICE 文件并注明原项目：**PassAny，作者 猛码 (mengma)** — https://github.com/Dyaln2012516/passany
