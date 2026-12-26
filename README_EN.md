<!-- SPDX-FileCopyrightText: Rinth, Inc. and Modrinth contributors -->
<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-FileCopyrightText: 2026 AxLegacy Community -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<div align="center">
  <img src="./.github/assets/AXLegacy_cover.png" height="512" alt="Axolotl Legacy" />
  <h1>Axolotl Legacy</h1>
  <p><strong>A community-maintained fork of the Tauri-based legacy Axolotl Launcher — a free, open-source, cross-platform Minecraft: Java Edition launcher.</strong></p>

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
    <a href="https://github.com/AxLegacy/AxolotLegacy/releases/latest">Latest Release</a> |
    <a href="https://github.com/AxLegacy/AxolotLegacy/issues">Report an Issue</a> |
    <a href="CONTRIBUTING.md">Contributing</a> |
    <a href="CODE_OF_CONDUCT.md">Code of Conduct</a> |
    <a href="https://github.com/Axolotl-Launcher/Axolotl">Upstream Project</a> |
    <a href="README.md">简体中文</a>
  </p>
</div>

> [!IMPORTANT]
> **Axolotl Legacy** is an independently maintained community fork of the **Tauri-based legacy architecture**. If you are looking for the official GPUI rewrite, please visit the [upstream repository](https://github.com/Axolotl-Launcher/Axolotl).
>
> **Please report all issues encountered in Axolotl Legacy directly to [this repository's Issues](https://github.com/AxLegacy/AxolotLegacy/issues) — do not submit them to the upstream repository.**

## Overview

**Axolotl Legacy** is a free, open-source, cross-platform third-party launcher for Minecraft: Java Edition. It lets you search, install, and update mods, modpacks, resource packs, and shaders from both Modrinth and CurseForge in a single client, alongside instance management, flexible account authentication, deep customization, and built-in Lab utilities. Built on the codebase of [Modrinth App](https://github.com/modrinth/code) with commercial ad modules removed, it focuses on a clean, ad-free desktop experience.

As upstream Axolotl Launcher phases out the legacy Tauri architecture in favor of a GPUI rewrite, **Axolotl Legacy** was created by the community to provide ongoing maintenance, bug fixes, and continued support for users who prefer the classic interface or rely on the Tauri version.

- This fork is independent from the upstream project: upstream branding, official services, and Garbage Human Studio / Axolotl Team attributions belong to the upstream project, while this fork uses its own Axolotl Legacy branding and release channels.
- This project is not affiliated with Axolotl Client.
- This project is an independent client using public APIs from Modrinth, CurseForge, and other providers. It is not affiliated with Rinth, Inc., Mojang Studios, or Microsoft, and is not endorsed by them.

## Key Features

- **Cross-Platform Desktop Support**: Native builds for Windows (`x64` / `ARM64`), macOS (Apple Silicon only; no official `x86-64` installers), and mainstream Linux distributions (`x64` / `ARM64`).
- **Modern Content Ecosystem**: Integrated Modrinth and CurseForge browsing, installation, and updates for modpacks, mods, resource packs, and shaders; supports Fabric, Forge, NeoForge, Quilt, and other common mod loaders, with built-in Chinese search aliases (powered by snapshots from MCMOD and PCL).
- **Flexible Authentication & Legacy v1 Migration**: Supports Microsoft accounts, Yggdrasil third-party auth servers (such as LittleSkin and compatible services), and offline accounts, with multi-account switching, skin management, and a built-in migration wizard to import instances, accounts, and settings from upstream Axolotl Launcher v1.
- **Deep Personalization & Theme Packs**: Customize theme colors, custom backgrounds, fonts, layout options, theme packs, and offline skins.
- **AI Assistant, Crash Diagnosis & Developer Tooling**: Multi-provider AI integration, local LogAgent crash log analysis, and optional loopback MCP tool servers and OTLP observability.
- **All-in-One Lab Toolbox**: Built-in Seed Map, schematic 3D preview, recipe generator, command generator, mod translation, banner designer, gradient text generator, and stronghold locator — no external web tools required.
- **Clean & Continuously Maintained**: Ad-free by design with telemetry uploads disabled by default; currently distributed as full standalone installers and portable archives, with ongoing community maintenance for the Tauri architecture.

## Architecture & Tech Stack

Axolotl Legacy uses a hybrid architecture combining a native Rust runtime with a Vue 3 web frontend:

- **Native Desktop Runtime (Rust / Tauri 2)**
  - **Core Library (`packages/app-lib`, crate `theseus`)**: Handles instance and version management, SQLite state persistence and migrations, concurrent downloads, Java runtime management, and Minecraft launch orchestration.
  - **Desktop Shell (`apps/app`)**: Lightweight Tauri 2 native container managing IPC bindings, window and OS integration, installer integration, and optional updater support.
  - **Installer UI (`apps/installer-ui`)**: Standalone Windows modern installer and portable updater UI.
  - **Local MCP & Observability (`packages/launcher-tools`, `launcher-mcp`, `launcher-observability`, `launcher-observability-mcp`)**: Loopback MCP tool contracts and optional OTLP / local diagnostics capture.
- **Modern Web Frontend (Vue 3 / Tailwind CSS v3)**
  - Desktop client (`apps/app-frontend`) and shared UI library (`packages/ui`) built on a unified design system and theme tokens, paired with `packages/assets` and `packages/utils`.
- **Open Content & Ecosystem Packages**
  - `packages/content-management` and `packages/api-client` integrate Modrinth and CurseForge public APIs for cross-provider search, dependency resolution, installation, and updates.
  - `packages/daedalus` handles Minecraft version metadata parsing, `packages/async-minecraft-ping` handles server status queries, and `packages/server` provides dedicated server configuration schemas and log parsing.
- **Monorepo Tooling**: Managed via pnpm workspaces + Turborepo for JavaScript/TypeScript packages and Cargo workspace for Rust crates, backed by unified scripts and CI checks for code quality, brand isolation, and license compliance.

## Download & Installation

Download the latest release for your operating system from [GitHub Releases](https://github.com/AxLegacy/AxolotLegacy/releases). Releases are currently published as full installers and portable archives (background auto-updates are disabled in the current release configuration and may be enabled in future channels).

| Platform                            | Recommended Download                                                 |
| ----------------------------------- | -------------------------------------------------------------------- |
| **Windows** (10/11 `x64` / `ARM64`) | `_modern-setup.exe` (modern installer) or `_portable.zip` (portable) |
| **macOS** (Apple Silicon only)      | `.dmg` disk image (`ARM64` only; no official `x86-64` installer)     |
| **Linux** (`x64` or `ARM64`)        | `.deb` or `.rpm` package                                             |

> [!NOTE]
> The upstream AUR packages, APT repository (`ppa.axlmc.org`), and Nix Cachix cache belong to upstream Axolotl Launcher, **not** this Legacy fork. Do not mix them to avoid installing the wrong version — always obtain Axolotl Legacy builds from this repository's Releases.
>
> Intel (`x86-64`) Mac users who wish to build a local installer can follow the [macOS Intel Build Guide (Chinese)](docs/macos-intel-build.md).

## System Requirements

| Platform    | Supported Architectures           | Minimum / Recommended Environment       | Notes                                                                                                                                                                             |
| :---------- | :-------------------------------- | :-------------------------------------- | :-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Windows** | `x64`, `ARM64`                    | Windows 10 (22H2) / Windows 11          | Requires [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/). 32-bit systems and Windows 8.1 or earlier are not supported.                |
| **Linux**   | `x64`, `ARM64`                    | Ubuntu 24.04 or recent glibc desktop OS | Requires a desktop environment with GTK 3, WebKitGTK 4.1, and Ayatana AppIndicator. musl-based distributions (such as Alpine) are not currently supported.                        |
| **macOS**   | `ARM64` (Apple Silicon, M-series) | Recent macOS desktop releases           | **No official macOS `x86-64` (Intel) installer** ([build from source](docs/macos-intel-build.md)). Uses the system WebKit / WKWebView; older macOS versions are not fully tested. |

> [!NOTE]
> For platform CI build configurations, see the [release workflow](./.github/workflows/axolotl-release.yml) and [Tauri configuration](./apps/app/tauri.conf.json).

## Local Development & Contributing

Axolotl Legacy thrives on community feedback and contributions. If you encounter a bug or have a feature idea, please review our [Bug Reporting Guide (Chinese)](docs/bug-report-guide.md) before opening an issue.

Before submitting code, please read the [Contributing Guide (CONTRIBUTING.md)](CONTRIBUTING.md) and [Code of Conduct (CODE_OF_CONDUCT.md)](CODE_OF_CONDUCT.md). To start the local development environment:

1. Initialize Git submodules and install frontend dependencies (requires Node.js 24.15+, pnpm 10, and the Rust toolchain; see `CONTRIBUTING.md` for details):

   ```bash
   git submodule update --init --recursive
   corepack enable
   pnpm install --frozen-lockfile
   ```

2. Launch the desktop development server:

   ```bash
   pnpm app:dev
   ```

## Code Signing Policy

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

- Windows code signing via **SignPath Foundation** is currently pending onboarding (pre-onboarding `Beta` builds are distributed unsigned and can be verified against the SHA-256 digests on GitHub Releases).
- For signed artifact scope, GitHub Actions build provenance, team roles (Committers / Reviewers / Approvers), and our privacy policy, see [docs/code-signing-policy.md](docs/code-signing-policy.md).

## License & Acknowledgements

- Derived from [Axolotl Launcher](https://github.com/Axolotl-Launcher/Axolotl) and built upon [Modrinth App](https://github.com/modrinth/code) (Theseus), this project is licensed under the **GNU General Public License v3.0 (GPL-3.0)** — see [LICENSE](./LICENSE) and [COPYING.md](./COPYING.md) for details. Third-party attributions and licenses can be found in subdirectory `COPYING.md` files and the `LICENSES/` directory.
- Huge thanks to the original Axolotl Launcher team for their open-source work and blessing for community maintenance, as well as the Modrinth community for the underlying foundation.
- The retained Sponsor / Afdian link ([Afdian - Mystic-Stars](https://afdian.com/a/Mystic-Stars)) supports the **original upstream Axolotl Launcher team** and is not a donation channel for this community fork.

## Contributors & Star History

Thank you to every developer and community member who has contributed to upstream Axolotl Launcher and the Axolotl Legacy fork! See the full list on [Contributors](https://github.com/AxLegacy/AxolotLegacy/graphs/contributors).

<a href="https://www.star-history.com/?repos=AxLegacy%2FAxolotLegacy">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=AxLegacy/AxolotLegacy&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=AxLegacy/AxolotLegacy&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=AxLegacy/AxolotLegacy&type=date&legend=top-left" />
 </picture>
</a>
