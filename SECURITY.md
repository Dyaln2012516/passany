# Security Policy

## Supported versions

| Version | Supported |
| --- | --- |
| 0.1.x | Yes |
| < 0.1 | No |

Only the latest release receives security fixes.

## Reporting a vulnerability

**Please do not report security vulnerabilities in public issues, pull requests or discussions.**

Report them privately through GitHub's private vulnerability reporting: open the [Security tab](https://github.com/Dyaln2012516/passany/security) and choose **Report a vulnerability**, or go directly to [Report a vulnerability](https://github.com/Dyaln2012516/passany/security/advisories/new).

Please include:

- the PassAny version and the operating systems involved;
- a description of the issue and its impact;
- steps or a proof of concept to reproduce it;
- any suggested fix, if you have one.

Remove pairing codes, secrets and other private data that are not needed to reproduce the issue.

## What to expect

- We aim to acknowledge a report within 7 days.
- We will keep you informed while we investigate and prepare a fix.
- Once a fix is released, we will publish a security advisory and credit you, unless you prefer to stay anonymous.
- Please give us reasonable time to release a fix before disclosing the issue publicly.

PassAny is maintained by a small team, so response times may vary.

## Scope

PassAny runs on the local network and handles input across machines. Reports in these areas are especially relevant:

- **Pairing:** the SPAKE2 pairing exchange, pairing codes and secrets, brute-force protection and rate limits.
- **Transport and TLS:** QUIC connections, mutual TLS, certificate generation and fingerprint pinning, and accepting connections from unpaired peers.
- **Input injection:** ways for an unpaired or untrusted peer to inject keyboard or mouse input, or to read or alter the clipboard or transferred files.
- **Local privilege and data:** exposure of stored secrets, certificates or configuration, and the installer's firewall rule.

Issues that require an attacker to already control the machine, or that only affect unsupported versions, are generally out of scope.

---

# 安全策略

## 支持的版本

| 版本 | 是否支持 |
| --- | --- |
| 0.1.x | 支持 |
| < 0.1 | 不支持 |

只有最新版本会收到安全修复。

## 报告漏洞

**请不要在公开的 issue、pull request 或 discussion 中报告安全漏洞。**

请通过 GitHub 的私密漏洞报告功能私下报告：打开 [Security 页面](https://github.com/Dyaln2012516/passany/security)，选择 **Report a vulnerability**，或直接访问 [报告漏洞](https://github.com/Dyaln2012516/passany/security/advisories/new)。

请尽量提供：

- PassAny 版本和涉及的操作系统；
- 问题描述及其影响；
- 复现步骤或概念验证；
- 如有，修复建议。

请删除与复现无关的配对码、密钥等隐私信息。

## 响应时间

- 我们会尽量在 7 天内确认收到报告。
- 调查和准备修复期间，我们会及时告知进展。
- 修复发布后，我们会发布安全公告，并在你同意的情况下致谢。
- 在修复发布之前，请给我们合理的时间，不要公开披露问题。

PassAny 由小团队维护，响应时间可能有所不同。

## 范围

PassAny 运行在局域网内，并在多台机器之间传递输入。以下方面的问题尤其值得关注：

- **配对：** SPAKE2 配对过程、配对码和密钥、防暴力破解和频率限制。
- **传输和 TLS：** QUIC 连接、双向 TLS、证书生成和指纹固定，以及是否接受未配对设备的连接。
- **输入注入：** 未配对或不可信的对端能否注入键盘或鼠标输入，或读取、篡改剪贴板和传输的文件。
- **本地权限和数据：** 已保存的密钥、证书或配置是否泄露，以及安装程序添加的防火墙规则。

需要攻击者已经控制本机的问题，或只影响不再支持的版本的问题，通常不在范围内。
