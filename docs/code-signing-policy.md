<!-- SPDX-FileCopyrightText: 2026 AxLegacy Community -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

# Code Signing Policy / 代码签名政策

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

---

## English

### Current Status

- **Status**: Application pending onboarding with SignPath Foundation.
- **Publisher Identity**: Once SignPath signing is active in the release pipeline, Windows will display **SignPath Foundation** as the verified publisher.
- **Pre-adoption & Beta Releases**: Releases published prior to SignPath integration (including `v1.0.0-beta.1`) are distributed unsigned and may trigger Windows SmartScreen prompts. Users can verify artifact integrity against the SHA-256 digests published on [GitHub Releases](https://github.com/AxLegacy/AxolotLegacy/releases).

### Scope of Signed Artifacts

Only official first-party Windows binaries compiled directly from source code in [`AxLegacy/AxolotLegacy`](https://github.com/AxLegacy/AxolotLegacy) are eligible for signing:

- Main desktop launcher executable (`Axolotl Legacy.exe`)
- Bundled seed-map native library compiled from source (`axolotl-cubiomes.dll`)
- Windows installer and portable updater executables (`axolotl-installer-ui.exe`, `axolotl-updater.exe`, `Axolotl_Legacy_*_modern-setup.exe`, and `Axolotl_Legacy_*_nsis-setup.exe`)

Third-party runtimes (such as Microsoft Edge WebView2 or user-installed Java runtimes) retain their original vendor signatures or remain unsigned; they are never signed with the project's SignPath certificate.

### Build Provenance & Pipeline Security

- **Automated CI Builds Only**: Every official release is built exclusively on GitHub Actions ([`.github/workflows/axolotl-release.yml`](../.github/workflows/axolotl-release.yml)) from tagged source commits in this repository.
- **No Local Signing**: Binaries built on developer workstations are never signed or published as official releases.
- **HSM Key Protection**: Private signing keys are generated and stored inside SignPath's Hardware Security Module (HSM) and are never exported or exposed to maintainers or CI runners.

### Team Roles & Access Control

- **Committers and Reviewers**: Members of the [AxLegacy](https://github.com/AxLegacy) organization with write access to the repository. Code changes undergo review and automated CI verification before release.
- **Approvers**: Designated [AxLegacy](https://github.com/AxLegacy) release maintainers ([ZhonX07](https://github.com/ZhonX07)) authorized to verify release artifacts and approve signing requests on SignPath.
- **Multi-Factor Authentication**: Multi-factor authentication (2FA / MFA) is required for all team members holding commit, review, or approval privileges on both GitHub and SignPath.

### Privacy Policy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.

- Upstream telemetry reporting and background automatic update checks are **disabled by default** in official Axolotl Legacy builds.
- Network connections occur solely to fulfill user-initiated features, such as Minecraft account authentication, downloading game files or community content from Mojang, Modrinth, or CurseForge, or connecting to user-configured multiplayer, WebDAV backup, or AI provider endpoints.

---

## 中文说明

由 [SignPath.io](https://about.signpath.io/) 提供免费代码签名服务，证书由 [SignPath Foundation](https://signpath.org/) 颁发。

### 当前状态

- **接入进度**：正在向 SignPath Foundation 申请开源项目代码签名接入。
- **发布者显示**：接入完成后，Windows 系统在安装或验证属性中会将已验证发布者显示为 **SignPath Foundation**。
- **早期与测试版本**：在签名流水线正式启用前发布的版本（含 `v1.0.0-beta.1`）暂未附带 Windows 数字签名，首次运行可能出现 SmartScreen 提示；玩家可对照 [GitHub Releases](https://github.com/AxLegacy/AxolotLegacy/releases) 页面公示的 SHA-256 校验值核验安装包完整性。

### 签名范围与构建溯源

- 仅对由本仓库源码通过 GitHub Actions（[`.github/workflows/axolotl-release.yml`](../.github/workflows/axolotl-release.yml)）自动编译产出的官方 Windows 二进制文件与安装包（`Axolotl Legacy.exe`、`axolotl-cubiomes.dll`、安装器与便携版更新器 `.exe`）进行签名，绝不对开发者本地编译产物或第三方运行时重签名。
- 签名私钥全程托管于 SignPath 硬件安全模块（HSM）内，所有具备仓库写入、审核及签名审批权限的 [AxLegacy](https://github.com/AxLegacy) 维护者账号均强制启用双重身份验证（2FA / MFA）。

### 隐私声明

除非用户或安装、操作本程序的人员明确请求，否则本程序不会向任何其他网络系统传输任何信息。官方构建默认关闭遥测上报与后台自动更新请求，仅在用户主动登录游戏账号、下载游戏与模组资源，或使用自行配置的联机、备份与 AI 服务时发起对应网络请求。
