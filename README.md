<!-- SPDX-FileCopyrightText: Rinth, Inc. and Modrinth contributors -->
<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-FileCopyrightText: 2026 AxLegacy Community -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<div align="center">
  <img src="./.github/assets/AXLegacy_cover.png" height="512" alt="Axolotl Legacy" />
  <h1>Axolotl Legacy</h1>
  <p><strong>Axolotl Launcher Tauri 旧版架构的社区维护分支 —— 免费、开源、跨平台的 Minecraft Java 版启动器。</strong></p>

  <p>
    <a href="https://github.com/AxLegacy/AxolotLegacy/actions/workflows/axolotl-ci.yml">
      <img src="https://img.shields.io/github/actions/workflow/status/AxLegacy/AxolotLegacy/axolotl-ci.yml?style=for-the-badge&logo=github" alt="Desktop CI" />
    </a>
    <a href="https://github.com/AxLegacy/AxolotLegacy/releases">
      <img src="https://img.shields.io/github/downloads/AxLegacy/AxolotLegacy/total?style=for-the-badge&logo=github" alt="Downloads" />
    </a>
    <a href="https://github.com/AxLegacy/AxolotLegacy/stargazers">
      <img src="https://img.shields.io/github/stars/AxLegacy/AxolotLegacy?style=for-the-badge&logo=github&color=ffb800" alt="Stars" />
    </a>
    <a href="COPYING.md">
      <img src="https://img.shields.io/badge/License-GPL_3.0-blue.svg?style=for-the-badge" alt="License" />
    </a>
  </p>

  <p>
    <a href="https://github.com/AxLegacy/AxolotLegacy/releases/latest">下载最新版</a> ｜
    <a href="https://github.com/AxLegacy/AxolotLegacy/issues">反馈问题</a> ｜
    <a href="CONTRIBUTING.md">参与贡献</a> ｜
    <a href="CODE_OF_CONDUCT.md">行为准则</a> ｜
    <a href="https://github.com/Axolotl-Launcher/Axolotl">上游项目</a> ｜
    <a href="README_EN.md">For English Users</a>
  </p>
</div>

> [!IMPORTANT]
> **Axolotl Legacy** 是由社区独立维护的 **Tauri 旧版分支**。如果你希望体验官方正在重构的 GPUI 新版，请移步至 [官方仓库](https://github.com/Axolotl-Launcher/Axolotl)。
>
> **使用 Legacy 版本时遇到的任何问题，请直接在本仓库的 [Issues](https://github.com/AxLegacy/AxolotLegacy/issues) 中反馈，切勿提交给官方仓库。**

## 简介

**Axolotl Launcher（美西螈启动器）** 是一款免费、开源、跨平台的 Minecraft Java 版第三方启动器，支持在一个客户端中搜索、安装和更新来自 Modrinth 与 CurseForge 的模组、整合包、资源包和光影，并提供实例管理、多种账户认证、个性化外观与实验室工具。项目基于 [Modrinth App](https://github.com/modrinth/code) 构建，移除了商业化广告模块，专注于纯净、无广告的桌面启动体验。

随着上游 Axolotl Launcher 计划弃用 Tauri 旧架构并转向 GPUI 重构，**Axolotl Legacy** 作为社区维护分支建立，旨在为习惯旧版界面或依赖 Tauri 版本的用户提供持续的维护、Bug 修复与基础功能支持。

- 本分支与上游官方相互独立：上游品牌、官方服务及 Garbage Human Studio / Axolotl Team 署名归上游项目所有，本分支使用独立的 Axolotl Legacy 品牌与发布渠道。
- 本项目与客户端项目 Axolotl Client 无任何关联。
- 本项目是调用 Modrinth、CurseForge 等公开 API 的独立客户端，与 Rinth, Inc. 无任何关联，也与 Mojang Studios 或 Microsoft 无关联、未获其认可。

## 核心特性

- **跨平台体验**：原生支持 Windows（x64 / ARM64）、macOS（仅 Apple Silicon，不提供 x86-64 安装包）及主流 Linux 发行版（x64 / ARM64）。
- **现代化内容生态**：集成 Modrinth 与 CurseForge，可在启动器中一键浏览、安装与升级整合包、模组、资源包及光影；支持 Fabric、Forge、NeoForge、Quilt 等常见模组加载器，并内置中文内容名称检索（含来自 MC 百科与 PCL 的词库快照）。
- **灵活的账户认证与旧版迁移**：支持 Microsoft 正版登录、Yggdrasil 外置登录（如 LittleSkin 等兼容服务）以及离线模式，支持多账户切换与皮肤管理；内置迁移向导可自动探测并导入上游 Axolotl Launcher v1 的实例、账户与配置。
- **高度个性化与主题包**：主题色调、背景图片、字体、界面布局、主题包（Theme Packs）与离线皮肤均可自由定制。
- **AI 助手、崩溃诊断与开发者工具**：支持接入多种 AI 服务商与本地 LogAgent 崩溃日志分析，并提供本地回环 MCP 工具与 OTLP 可观测性扩展能力。
- **All-in-One 实验室工具箱**：内置种子地图、投影预览、配方生成器、命令生成器、模组翻译、旗帜设计器、渐变文本与要塞定位等实用工具，无需额外网页即可辅助游戏与创作。
- **纯净与持续维护**：无内置广告、默认关闭遥测上报；当前发布渠道以完整安装包与便携包形式分发，并由社区持续修复与维护 Tauri 架构。

## 核心架构与技术栈

Axolotl Legacy 采用混合架构（Hybrid Architecture），以 Rust 原生运行时提供性能与系统能力，以 Vue 3 Web 前端提供灵活的交互界面：

- **桌面运行时核心（Rust / Tauri 2）**
  - **后端核心库（`packages/app-lib`，crate 名 `theseus`）**：负责游戏实例与版本管理、SQLite 状态持久化与迁移、多线程并发下载、Java 运行时管理及游戏启动流程。
  - **原生桌面壳（`apps/app`）**：基于 Tauri 2 构建的轻量原生容器，负责 IPC 桥接、窗口与系统集成、安装器联动及可选更新机制。
  - **安装器界面（`apps/installer-ui`）**：独立的 Windows 现代安装与便携更新界面。
  - **本地 MCP 与可观测性（`packages/launcher-tools`、`launcher-mcp`、`launcher-observability`、`launcher-observability-mcp`）**：提供本地工具协议与可选的 OTLP / 本地诊断捕获能力。
- **现代化前端界面（Vue 3 / Tailwind CSS v3）**
  - 桌面客户端（`apps/app-frontend`）与共享组件库（`packages/ui`）采用统一设计系统与主题变量，配合 `packages/assets`、`packages/utils` 提供图标与通用工具。
- **开放内容与生态集成**
  - `packages/content-management` 与 `packages/api-client` 深度集成 Modrinth 与 CurseForge 公开 API，支持跨来源内容检索、依赖解析、安装与更新。
  - `packages/daedalus` 提供 Minecraft 版本元数据解析，`packages/async-minecraft-ping` 提供服务器状态查询，`packages/server` 提供开服配置模型与日志解析。
- **Monorepo 工程化**：使用 pnpm workspaces + Turborepo 管理前端与共享包，使用 Cargo workspace 管理 Rust 包，并通过统一的脚本与 CI 保障代码质量、品牌隔离和许可证合规。

## 下载与安装

请前往本仓库的 [GitHub Releases](https://github.com/AxLegacy/AxolotLegacy/releases) 页面下载适合你操作系统的最新安装包。当前默认以完整安装包与便携包形式发布（自动更新功能已默认关闭，后续如按发布渠道启用签名更新将以版本说明为准）。

| 系统平台                          | 推荐下载文件                                                      |
| --------------------------------- | ----------------------------------------------------------------- |
| **Windows**（10/11 x64 或 ARM64） | `_modern-setup.exe`（现代安装程序）或 `_portable.zip`（便携版包） |
| **macOS**（仅 Apple Silicon）     | `.dmg` 镜像文件（仅提供 ARM64 版本，不提供 x86-64 安装包）        |
| **Linux**（x64 或 ARM64）         | `.deb` 或 `.rpm` 安装包                                           |

> [!NOTE]
> 上游官方提供的 AUR 包、APT 软件源（`ppa.axlmc.org`）与 Nix Cachix 缓存均对应上游 Axolotl Launcher 而非本 Legacy 分支，请勿混用以避免装错版本。本分支的安装包与更新请统一以本仓库 Releases 为准。
>
> 使用 Intel（x86-64）Mac 的用户如需使用本启动器，请参阅 [macOS Intel 自行编译安装包指南](docs/macos-intel-build.md)。

## 系统要求

| 平台        | 支持架构                         | 最低 / 推荐环境                        | 说明                                                                                                                                                    |
| :---------- | :------------------------------- | :------------------------------------- | :------------------------------------------------------------------------------------------------------------------------------------------------------ |
| **Windows** | `x64`、`ARM64`                   | Windows 10 (22H2) / Windows 11         | 需安装 [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)。不支持 32 位系统及 Windows 8.1 及更早版本。         |
| **Linux**   | `x64`、`ARM64`                   | Ubuntu 24.04 或较新的 glibc 桌面发行版 | 需桌面环境及 GTK 3、WebKitGTK 4.1、Ayatana AppIndicator。暂不支持 musl 发行版（如 Alpine）。                                                            |
| **macOS**   | `ARM64`（Apple Silicon，M 系列） | 较新的 macOS 桌面版本                  | **不提供 macOS x86-64（Intel）安装包**（[可自行编译](docs/macos-intel-build.md)）。依赖系统自带 WebKit / WKWebView；旧版本 macOS 的兼容性尚未完整测试。 |

> [!NOTE]
> 各平台 CI 构建配置可参考仓库内的 [发布工作流](./.github/workflows/axolotl-release.yml) 与 [Tauri 配置](./apps/app/tauri.conf.json)。

## 本地开发与参与贡献

Axolotl Legacy 的进步离不开社区的反馈与贡献。如果遇到 Bug 或有新的功能建议，欢迎先阅读 [如何提交一份有效的 Bug Issue](docs/bug-report-guide.md)，再在本仓库提交 Issue。

在提交代码前，请阅读 [贡献指南 (CONTRIBUTING.md)](CONTRIBUTING.md) 与 [行为准则 (CODE_OF_CONDUCT.md)](CODE_OF_CONDUCT.md)。本地快速启动开发环境：

1. 初始化 Git 子模块并安装前端依赖（需要 Node.js 24.15+、pnpm 10 及 Rust 工具链，详见贡献指南）：

   ```bash
   git submodule update --init --recursive
   corepack enable
   pnpm install --frozen-lockfile
   ```

2. 启动桌面开发服务器：

   ```bash
   pnpm app:dev
   ```

## 代码签名政策 (Code Signing Policy)

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

- 本项目正在向 **SignPath Foundation** 申请开源项目 Windows 代码签名（在签名正式接入前发布的 `Beta` 测试版暂未附带 Windows 数字签名，可核对 Releases 页面的 SHA-256 校验值）。
- 签名范围、GitHub Actions 构建溯源、团队角色（Committers / Reviewers / Approvers）与隐私声明详见 [代码签名政策 (docs/code-signing-policy.md)](docs/code-signing-policy.md)。

## 开源协议与致谢

- 本项目基于 [Axolotl Launcher](https://github.com/Axolotl-Launcher/Axolotl) 衍生，并沿用了 [Modrinth App](https://github.com/modrinth/code)（Theseus）的代码基础，遵循 **GNU General Public License v3.0 (GPL-3.0)** 协议开源，详见 [LICENSE](./LICENSE) 与 [COPYING.md](./COPYING.md)。部分第三方组件的归属与许可见各子目录的 `COPYING.md` 或 `LICENSES/` 目录。
- 感谢 Axolotl Launcher 原开发团队的开源贡献以及对社区分支继续维护的授权与支持，也感谢 Modrinth 社区的底层工作。
- 本仓库保留的 Sponsor / 爱发电赞助入口（[爱发电 - Mystic-Stars](https://afdian.com/a/Mystic-Stars)）用于支持上游 **Axolotl Launcher 原开发团队**，并非本社区分支收款渠道。

## 贡献者与 Star History

感谢所有为上游 Axolotl Launcher 及本 Legacy 社区分支做出贡献的开发者与社区伙伴！完整贡献者名单请查看 [Contributors](https://github.com/AxLegacy/AxolotLegacy/graphs/contributors)。

<a href="https://www.star-history.com/?repos=AxLegacy%2FAxolotLegacy">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=AxLegacy/AxolotLegacy&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=AxLegacy/AxolotLegacy&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=AxLegacy/AxolotLegacy&type=date&legend=top-left" />
 </picture>
</a>
