<!-- SPDX-FileCopyrightText: 2026 AxLegacy Community -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

# 如何提交一份有效的 Bug Issue

感谢你查看这篇文档！

我们深知，Axolotl Legacy 仍是一个持续完善中的社区项目，难免存在缺陷与不足；因此，我们会认真查看大家提交的每一份 Bug 反馈。但在点击提交之前，请先了解提交 Bug Issue 的 **「四项原则」**。

---

## 提交前的四项原则

### 1. 问题的详细说明

请尽量说清楚三件事：**「我想要做什么」**、**「我已经做了什么」**、**「在什么操作的途中出了问题」**（预期结果与实际结果的差异）。

如果能附上稳定复现的步骤、录屏或相关配置截图就更好了——只发一张看不出报错信息的正常界面截图，开发者很难判断问题出在哪里。

### 2. 你的系统版本、启动器版本及运行环境

是的，哪怕对于 Windows 用户，这项信息也至关重要。

一个足以说服你的例子是：Axolotl Legacy 所依赖的 Tauri 在 Windows 上需要 **Microsoft Edge WebView2** 才能正常工作，但部分老旧的 Windows 10 及 LTSC 版本（如 Windows 10 Build 1709，低于最低支持的 Windows 10 22H2 / Windows 11）并不会内置它，也可能不会收到系统推送。只有拿到你系统的精确版本，我们才能快速判断是不是系统环境或缺失关键组件导致的问题。

- **启动器版本**：可在启动器 `设置 -> 关于` 页面查看。
- **游戏启动 / 崩溃类问题**：请一并写明 Minecraft 版本、模组加载器（如 Fabric / Forge / NeoForge / Quilt）与 Java 版本。

### 3. 完整日志

请提供**从问题发生前启动 Axolotl Legacy，直到问题复现并报错结束为止**的完整日志，切忌只截最后几行局部报错。日志是定位错误最有用的凭据，完整的日志能帮助开发者在最短时间内找到原因。

> **如何获取日志？**
>
> - **方式一：内置一键导出（推荐，启动器可正常打开时）**  
>   前往 `设置 -> 日志与诊断 -> 导出日志…`，选择覆盖问题时段的时间范围，勾选 **「系统与环境摘要」**（涉及游戏崩溃时请一并勾选 **「最近的实例日志」** 与 **「崩溃分析（检测到崩溃时）」**），将导出的日志压缩包直接拖进 Issue 编辑框即可。导出工具会自动替换账户凭据并隐藏日志中的 IP 地址。
> - **方式二：手动获取日志文件（启动器无法打开 / 闪退时）**  
>   可点击 `设置 -> 日志与诊断 -> 打开日志文件夹`，或直接前往系统默认日志目录找到最新的 `.log` 文件打包上传：
>   - **Windows**：`%APPDATA%\io.github.axlegacy.launcher\launcher_logs`
>   - **macOS**：`~/Library/Application Support/io.github.axlegacy.launcher/launcher_logs`
>   - **Linux**：`~/.local/share/io.github.axlegacy.launcher/launcher_logs`
>   - **便携版**：`<启动器目录>\.AxLegacy\launcher_logs`

### 4. 不要把原版 v1 启动器的问题提到这里来

Axolotl Legacy 已经提供了便捷的迁移向导来协助你转移数据。如果你希望获得持续维护与修复，请迁移至 Axolotl Legacy；如果仍在使用上游原版 v1，请将问题反馈至[上游官方仓库](https://github.com/Axolotl-Launcher/Axolotl)。

同样地，**请不要把 Axolotl Legacy 出现的问题提交到上游官方仓库**。

---

## 提交前再花 10 秒确认

- **先搜一下**：在新建 Issue 前，请先在 [Issues 列表](https://github.com/AxLegacy/AxolotLegacy/issues) 中搜索关键词，看看是否已经有人反馈过相同的问题。如果已有，直接在原帖下补充你的日志或点个 👍 即可，无需重复发帖。
- **注意隐私脱敏**：手动上传日志或截图（尤其是设置页面截图）前，请务必检查并抹去其中的个人敏感信息（如 **AI API Key、ChatGPT / 微软账号令牌、外置登录 Token、VPS 服务器 IP、SSH 密钥/密码** 等）。另外，使用内置「导出日志…」时，如果勾选了「网络连接」，网络连接报告中的 IP 地址会完整保留，上传前请留意。
- **别走错片场**：
  - 想提**新功能建议 / 想法探讨**？请前往 [Discussions - 想法交流](https://github.com/AxLegacy/AxolotLegacy/discussions/categories/%E6%83%B3%E6%B3%95%E4%BA%A4%E6%B5%81)
  - 只是**不会用 / 配置求助**？请前往 [Discussions - 问答求助](https://github.com/AxLegacy/AxolotLegacy/discussions/categories/%E9%97%AE%E7%AD%94%E6%B1%82%E5%8A%A9)

---

一切准备就绪后，就可以点击 [New Issue](https://github.com/AxLegacy/AxolotLegacy/issues/new/choose) 选择对应的模板提交了。再次感谢你帮助 Axolotl Legacy 变得更好！
