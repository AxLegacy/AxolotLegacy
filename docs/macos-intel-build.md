<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-FileCopyrightText: 2026 AxLegacy Community -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

# macOS Intel（x86-64）自行编译安装包指南

Axolotl Legacy 官方发布渠道**不提供 macOS x86-64（Intel）安装包**，仅发布 Apple Silicon（ARM64）版本。Intel Mac 用户可以按照本指南在本地从源码构建适用于自己机器的 `.dmg` 安装包，或直接生成 `.app` 应用。

> [!NOTE]
>
> - 本文所有命令均在 **macOS 的「终端」（Terminal）** 中执行，且未特别说明时均在 **仓库根目录** 下运行。
> - 自编译包默认使用临时（ad-hoc）签名、未经 Apple 公证，首次打开时需要手动允许（见下文）。仅建议从你信任的本仓库源码自行构建，不要把构建好的未签名包分发给他人充当“官方包”。

## 一、准备编译环境

### 1. Xcode 命令行工具

Rust 编译、Clang（用于链接器调用及编译内置 C 扩展 `cubiomes`）与系统 SDK 都依赖它：

```bash
xcode-select --install
```

如果提示已安装，可检查 `xcode-select -p` 确认路径有效（例如 `/Library/Developer/CommandLineTools` 或 Xcode.app 内路径）。

### 2. Homebrew 与 LLD 链接器

仓库的 `.cargo/config.toml` 强制 macOS 使用 Mach-O LLD 链接（`-fuse-ld=lld`），必须通过 Homebrew 安装 `lld@21` 并把 `ld64.lld` 所在目录加入 `PATH`：

```bash
# 未安装 Homebrew 可先访问 https://brew.sh 安装；Intel Mac 默认前缀通常为 /usr/local
brew install lld@21
export PATH="$(brew --prefix lld@21)/bin:$PATH"

# 验证链接器能被找到
which ld64.lld
```

> 每次新开终端窗口编译前，都需要重新执行 `export PATH="$(brew --prefix lld@21)/bin:$PATH"`（也可以把这一行追加到 `~/.zprofile` 中持久生效）。

### 3. Node.js、pnpm 与 Rust

仓库锁定了工具链版本：

- **Node.js**：以根目录 [`.nvmrc`](../.nvmrc) 为准（当前 `24.15.0`）。推荐使用 `nvm` / `fnm` / `mise` 管理。
- **pnpm**：由 Node.js 自带 Corepack 按根目录 `package.json` 中的 `packageManager` 字段自动启用（当前 `pnpm@10.33.2`）。
- **Rust**：通过 [rustup](https://www.rust-lang.org/tools/install) 安装。进入仓库目录后，`rustup` 会自动读取根目录 `rust-toolchain.toml` 使用指定版本（当前 `1.95.0`）。
- **Java 17（可选但推荐）**：编译过程中会自动运行 Gradle 构建 `theseus.jar` 与 `authlib-injector.jar`（工具链要求 Java 17）。如果本机没有 JDK 17，Gradle 内置的 foojay-resolver 会自动下载匹配的 JDK；网络不佳时建议提前安装：

```bash
brew install openjdk@17
sudo ln -sfn "$(brew --prefix openjdk@17)/libexec/openjdk.jdk" /Library/Java/JavaVirtualMachines/openjdk-17.jdk
```

安装并启用 Corepack：

```bash
corepack enable
```

## 二、获取源码

克隆本仓库并初始化子模块（**必须初始化子模块**，否则 `apps/app/vendor/cubiomes` 缺失会导致编译直接失败）：

```bash
git clone https://github.com/AxLegacy/AxolotLegacy.git
cd AxolotLegacy

# 建议切换到具体发布标签以获得稳定版本，例如 git checkout vX.Y.Z
# 列出最近标签：git tag --sort=-creatordate | head -n 10

git submodule update --init --recursive
pnpm install --frozen-lockfile
```

请注意：

- `packages/app-lib/.env` 已随仓库提供默认的公共 Modrinth API 地址，无需额外申请 Modrinth 密钥或手动创建；如后续修改过该文件，请确认其中的地址未被误改。
- 仓库自带的 SQLx 离线查询元数据位于 `packages/app-lib/.sqlx`，编译时设置 `SQLX_OFFLINE=true` 即可避免连接数据库校验查询。
- **CurseForge API 密钥**：本地源码默认不包含 `CURSEFORGE_API_KEY`（官方 CI 构建时才注入私有密钥）。没有密钥的自编译包仍能正常编译，但无法调用 CurseForge 官方 API（搜索、项目页与安装）。你有三种解决方式（优先级从高到低）：
  1. 启动后在启动器的资源管理设置页中找到 **「CurseForge API 密钥」**，填入你自己申请的 [CurseForge API Key](https://console.curseforge.com/) 并保存（无需重新编译）。
  2. 运行启动器前设置环境变量 `AXOLOTL_CURSEFORGE_API_KEY`。
  3. 编译前在终端执行 `export CURSEFORGE_API_KEY="你的密钥"`，将密钥直接编译进二进制（注意不要对外分发含你私有密钥的包）。

## 三、构建 x86-64 安装包

### 方式 A：在 Intel Mac 上本机构建（最常见）

在仓库根目录执行：

```bash
export PATH="$(brew --prefix lld@21)/bin:$PATH"

SQLX_OFFLINE=true pnpm --filter @modrinth/app tauri build \
  --ci \
  --target x86_64-apple-darwin \
  --bundles dmg \
  --config tauri-release.conf.json
```

该命令会自动完成以下步骤：

1. 通过 `beforeBuildCommand` 构建 Vue 前端（`apps/app-frontend/dist`）。
2. 自动调用 Gradle 编译 Java 资源（`theseus.jar`、`authlib-injector.jar`）。
3. 使用 `ld64.lld` 链接编译 `x86_64-apple-darwin` 架构的 Rust 主程序。
4. 生成 `.app` 并打包为 `.dmg` 镜像，**不生成 updater 更新包，也不启用自动更新覆盖逻辑**（`tauri-release.conf.json` 中 `createUpdaterArtifacts: false` 且未启用 `updater` feature）。

首次编译涉及约数百个 Rust crate 与 Java/Gradle 依赖下载，视机器性能与网速通常需要 **15～40 分钟**。

### 方式 B：在 Apple Silicon（M 系列）Mac 上交叉编译给 Intel Mac 用

命令与方式 A 完全相同（同样显式指定了 `--target x86_64-apple-darwin`）。只需先确保已安装交叉目标标准库：

```bash
rustup target add x86_64-apple-darwin
```

Xcode 自带的 macOS SDK 同时包含两种架构的系统库，配合 `ld64.lld` 即可完成交叉链接。构建出的 DMG 是 x86-64 单架构版本，**只能给 Intel Mac 使用**（Apple Silicon 用户不要误装此包）。

## 四、找到产物并安装

构建成功后，产物位于 `target/x86_64-apple-darwin/release/bundle/` 下：

- DMG 安装镜像：`target/x86_64-apple-darwin/release/bundle/dmg/` 下的 `Axolotl Legacy_*.dmg`
- 直接可运行的 App：`target/x86_64-apple-darwin/release/bundle/macos/Axolotl Legacy.app`

安装与验证步骤：

1. **验证二进制架构**（确认确实是 x86_64 而非 arm64）：

   ```bash
   file "target/x86_64-apple-darwin/release/bundle/macos/Axolotl Legacy.app/Contents/MacOS/Axolotl Legacy"
   ```

   预期输出包含：`Mach-O 64-bit executable x86_64`。

2. **安装**：双击挂载 `.dmg`，把 `Axolotl Legacy` 拖入 `Applications`（应用程序）文件夹。
3. **首次打开（Gatekeeper 提示）**：由于本地构建未使用 Apple Developer 证书签名与公证，首次启动请**右键点击应用图标 → 选择「打开」**，并在弹窗中再次点击「打开」。
4. 如果仍提示「应用已损坏，无法打开」或无法绕过隔离属性，可在终端执行：

   ```bash
   xattr -cr "/Applications/Axolotl Legacy.app"
   ```

## 五、数据目录隔离（可选但推荐）

自编译包与正式安装版的应用标识符默认都是 `io.github.axlegacy.launcher`，会**共用同一份用户数据目录与实例库**。如果你希望自编译版本独立运行、不影响正式版存档和配置，有两种方式：

- **编译期隔离（写死独立标识）**：在构建命令前加上环境变量（后缀仅允许字母、数字和下划线）：

  ```bash
  AXOLOTL_DATA_DIR_SUFFIX=intel_local SQLX_OFFLINE=true pnpm --filter @modrinth/app tauri build \
    --ci --target x86_64-apple-darwin --bundles dmg --config tauri-release.conf.json
  ```

  注意：编译进二进制的后缀在后续不带该变量重新编译时会被移除，应用会切回原数据目录。

- **运行期隔离（临时指定路径）**：不要用 `open` 启动，而是直接在终端调用 `.app` 内的可执行文件并传入 `THESEUS_CONFIG_DIR`：

  ```bash
  THESEUS_CONFIG_DIR="$HOME/.axlegacy-intel-dev" \
    "/Applications/Axolotl Legacy.app/Contents/MacOS/Axolotl Legacy"
  ```

- **便携模式**：在可执行文件同级目录（即 `.app` 内的 `Contents/MacOS/`）放置名为 `.AxLegacy` 的文件夹，启动器会自动把数据存入该目录。此方式会随 App 移动，升级替换 `.app` 时记得备份。

## 六、常见问题排查

| 现象                                                                   | 原因与解决办法                                                                                                                                                                 |
| :--------------------------------------------------------------------- | :----------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 报错 `cannot find 'ld64.lld'` 或 `-fuse-ld=lld` 失败                   | 未安装 `lld@21` 或 `PATH` 未生效。重新执行 `brew install lld@21` 与 `export PATH="$(brew --prefix lld@21)/bin:$PATH"`。                                                        |
| 报错提示无法读取 `loot/loot_functions.h` 或缺少 `vendor/cubiomes` 文件 | Git 子模块未初始化。执行 `git submodule update --init --recursive` 后重新构建。                                                                                                |
| SQLx 编译报错提示需要 `DATABASE_URL`                                   | 缺少 `SQLX_OFFLINE=true` 环境变量。请在 `pnpm ... tauri build` 前加上 `SQLX_OFFLINE=true`。                                                                                    |
| Gradle 下载 JDK 17 或 Maven 依赖超时/失败                              | 检查网络或代理；也可设置环境变量 `AXOLOTL_MAVEN_CENTRAL_MIRROR` 指向可用的 Maven Central 镜像地址（如 `https://maven.aliyun.com/repository/central`）后重试。                  |
| 链接阶段内存不足、进程被系统杀死（尤其 16GB 及以下内存机器）           | 降低并行编译数：`export CARGO_BUILD_JOBS=2` 后再执行构建命令。                                                                                                                 |
| 启动后 CurseForge 搜索/下载报错或无结果，Modrinth 正常                 | 自编译未内置 CurseForge API Key。按第二节末尾说明，在设置中填入你自己的 CurseForge API 密钥即可。                                                                              |
| 自编译版本提示有新版本/如何升级                                        | 本文构建命令未启用 `updater` 自动更新功能。后续版本升级请进入仓库目录执行 `git pull`（或切换到新 tag）、`git submodule update --init --recursive` 后重新运行第三节的构建命令。 |

## 参考

- 仓库贡献与环境说明：[CONTRIBUTING.md](../CONTRIBUTING.md)
- 官方发布构建流程（CI 仅构建 ARM64 目标，供对照打包参数）：[.github/workflows/axolotl-release.yml](../.github/workflows/axolotl-release.yml)
- Tauri 2 打包文档：[https://v2.tauri.app/distribute/](https://v2.tauri.app/distribute/)
