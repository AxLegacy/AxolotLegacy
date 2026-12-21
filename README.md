<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-FileCopyrightText: 2026 AxLegacy Community -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<div align="center">
  <!-- <img src="./apps/app/icons/128x128.png" width="128" height="128" alt="Axolotl Legacy Logo" /> -->
  <img src="./.github/assets/AXLegacy_cover.png" height="512" alt="Axolotl Legacy" />
  <h1>Axolotl Legacy</h1>
</div>

> [!IMPORTANT]
> **Axolotl Legacy** 是由社区独立维护的 **Tauri 旧版分支**。如果你希望体验官方正在重构的 GPUI 新版，请移步至 [官方仓库](https://github.com/Axolotl-Launcher/Axolotl)。
>
> **使用 Legacy 版本时遇到的任何问题，请直接在本仓库的 [Issues](https://github.com/AxLegacy/AxolotLegacy/issues) 中反馈，切勿提交给官方仓库。**

## 简介

随着上游 Axolotl Launcher 计划弃用旧版架构并转向 GPUI 重构，本项目作为社区维护分支建立，旨在为习惯旧版界面或依赖 Tauri 版本的用户提供持续的维护、Bug 修复与基础功能支持。

## 下载与安装

前往本仓库的 [Releases 页面](https://github.com/AxLegacy/AxolotLegacy/releases) 下载对应系统的安装包。

## 系统要求

| 平台        | 支持架构                            | 最低 / 推荐环境                        | 说明                                                                                                                                            |
| :---------- | :---------------------------------- | :------------------------------------- | :---------------------------------------------------------------------------------------------------------------------------------------------- |
| **Windows** | `x64`、`ARM64`                      | Windows 10 (22H2) / Windows 11         | 需安装 [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)。不支持 32 位系统及 Windows 8.1 及更早版本。 |
| **Linux**   | `x64`、`ARM64`                      | Ubuntu 24.04 或较新的 glibc 桌面发行版 | 需桌面环境及 GTK 3、WebKitGTK 4.1、Ayatana AppIndicator。暂不支持 musl 发行版（如 Alpine）。                                                    |
| **macOS**   | `Universal` (Apple Silicon & Intel) | 较新的 macOS 桌面版本                  | 依赖系统自带 WebKit / WKWebView。旧版本 macOS 的兼容性尚未完整测试。                                                                            |

> [!NOTE]
> 各平台 CI 构建配置可参考仓库内的 [发布工作流](./.github/workflows/axolotl-release.yml) 与 [Tauri 配置](./apps/app/tauri.conf.json)。

## 开源协议与致谢

- 本项目基于 [Axolotl Launcher](https://github.com/Axolotl-Launcher/Axolotl) 衍生，遵循 **GNU General Public License v3.0 (GPL-3.0)** 协议开源，详见 [COPYING.md](./COPYING.md)。
- 感谢 Axolotl Launcher 原开发团队的开源贡献以及对社区分支继续维护的授权与支持。
- 本仓库保留的 Sponsor / 爱发电赞助入口（[爱发电 - Mystic-Stars](https://afdian.com/a/Mystic-Stars)）用于支持上游 **Axolotl Launcher 原开发团队**，并非本社区分支收款渠道。
