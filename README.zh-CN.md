<p align="center">
  <img src="src/assets/app-icon.png" alt="Pebble logo" width="120">
</p>

<h1 align="center">Pebble</h1>

<p align="center">
  本地优先的桌面邮件客户端，让收件箱更安静、更私密。
</p>

<p align="center">
  <a href="README.md">English</a>
  ·
  <a href="https://github.com/QingJ01/Pebble/releases">下载</a>
  ·
  <a href="CHANGELOG.md">更新日志</a>
  ·
  <a href="LICENSE">许可证</a>
</p>

<p align="center">
  <a href="https://github.com/QingJ01/Pebble/releases"><img src="https://img.shields.io/github/v/release/QingJ01/Pebble?style=flat-square&color=d4714e" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue?style=flat-square" alt="License"></a>
  <a href="https://github.com/QingJ01/Pebble/actions"><img src="https://img.shields.io/github/actions/workflow/status/QingJ01/Pebble/ci.yml?style=flat-square&label=build" alt="Build"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey?style=flat-square" alt="Platform">
</p>

<p align="center">
  <a href="https://trendshift.io/repositories/109712" target="_blank" rel="noopener noreferrer"><img src="https://img.shields.io/badge/Trendshift-%2312%20daily%20%C2%B7%20Oct%202026-d4714e?style=flat-square" alt="Trendshift: #12 daily, October 2026"></a>
</p>

<p align="center">
  <img src="site/screenshots/zh/inbox.png" alt="Pebble 的聚合收件箱：三个账户、账户筛选标签，右侧打开一封邮件">
</p>

## 简介

Pebble 是用 Rust、Tauri 和 React 构建的桌面邮件客户端。邮件、搜索索引、附件、规则和设置都保存在你自己的设备上，除了你配置的邮件服务器和服务，不会向任何地方发送数据。

- **所有账户一个收件箱。** Gmail、Outlook、IMAP 和 POP3 放在一起，每一行都带账户颜色和首字母标识。
- **默认安静。** 远程图片和追踪像素先拦截，按邮件或按发件人放行。
- **把邮件当待办。** 稍后提醒、规则、看板和可撤销的操作互相配合。
- **大邮箱也快。** 游标分页的列表、可续传的首次同步、本地全文索引。
- **内置助手，AI 按需开启。** 跟进、截止日期、等你回复的邮件，Pebble 在本机就能帮你盯着。接入本地或云端模型后，可以直接和助手聊你的邮件；也可以让 Claude Desktop 等 AI 应用通过 MCP 读取邮件，每个应用都需要你批准。

> 截图中的示例数据均为虚构。

## 功能

### 阅读与整理

- 多账户聚合收件箱，可用顶部标签筛选到单个账户，并显示各账户未读数。
- 邮件视图和会话视图；会话按账户区分，不会混在一起。
- **只看未读**筛选，邮件视图和会话视图都能用。
- 归档、删除、标记垃圾邮件、星标、标记已读，可单封也可批量，都能**撤销**。
- 新建、重命名文件夹；用「移动到文件夹」或**直接拖到侧栏文件夹**移动邮件，Gmail 标签会保留。
- 稍后提醒；看板（待办、等待中、已完成）管理需要处理的邮件。
- 规则：新邮件到达时自动打标签、移动、标为已读、归档或放进看板。
- 全文搜索，可按发件人、收件人、主题、时间范围、附件和文件夹筛选。
- 邮件行右键菜单；常用操作都有快捷键。

### 写邮件

- 支持富文本、Markdown 和 HTML 源码三种编辑模式；草稿会保留收件人、密送和附件，回复引用直接在编辑器里。
- **撤销发送**和**定时发送**。待发送的邮件加密保存在本地，重启后依然有效。
- 收件人自动补全，优先通讯录，其次最近联系人。
- 其他应用的 `mailto:` 链接会直接打开新邮件；在 Windows 上可以把 Pebble 注册为默认邮件应用（设置 → 通用）。

### 助手与通知

- 侧栏的**助手**视图里，Pebble 会主动告诉你：每日简报、似乎在等你回复的邮件、发出后没等到回复的跟进，以及从中英文邮件里找到的截止日期（到期前提醒一次）。用**去回复**、**明天再提醒我**、**不跟了**等快捷回复处理。
- 在阅读区点铃铛跟进一个会话，或发信时打开「N 天没回复就提醒我」：对方回复时 Pebble 告诉你，没回复时提醒你。
- **智能通知**（设置 → 通知）：全部新邮件、智能、仅重要三种模式，可全局设置也可按账户设置。智能模式下，你写过信的人、回复你的邮件、跟进中的会话和 VIP 会通知；订阅邮件和陌生发件人进入摘要。
- 安静时段、VIP 和静音发件人，以及一份记录每封邮件为什么通知或不通知的日志。
- 以上功能都在本机运行，不需要 AI 模型。

### AI（可选）

- **自选模型。** 在「设置 → AI 与翻译」里把每个 AI 服务配置一次：任意 OpenAI 兼容接口（包括 Ollama、LM Studio 里的本地模型），或者用 **Continue with ChatGPT** 登录，使用你的 ChatGPT Plus / Pro 套餐。助手和 LLM 翻译各自选择连接和模型。
- **和助手聊邮件。** 让助手找邮件、总结会话、起草回复；阅读区工具栏的**问 Pebble 这封邮件**会针对当前邮件提问。助手能搜索、阅读邮件，并提出草稿供你在写信窗口里检查，但不能发送、删除、移动或转发邮件。对话加密保存。
- **AI 辅助判断通知**，按账户开启：规则没有决定的邮件，由模型判断是立即通知还是放进摘要。它永远不能隐藏邮件；模型慢或不可用时由规则决定。你在摘要或日志里做的纠正会作为示例。
- **AI 总结**：助手的邮件卡片上用一行字说明邮件内容；每日简报开头也可以加一段简短总结。

配置方法和每个功能具体发送什么，见 [AI 与 MCP](#ai-与-mcp)。

### MCP 服务

- 在「设置 → 连接」里打开**允许 MCP 客户端使用 Pebble**（默认关闭），本机支持 MCP 的 AI 应用（如 Claude Desktop、Cursor）就能通过 Pebble 搜索和阅读你的邮件。
- 每个应用都要在 Pebble 里批准，只能访问你选的账户和权限级别，从只能搜索到读取正文并提出草稿。权限随时可以修改或撤销。
- MCP 客户端永远不能发送、转发、移动或删除邮件，也不能打开附件。它们提出的草稿会留在助手里，由你在写信窗口打开。
- 调用有频率限制，审计日志只记录每次请求的类型和结果，不记录邮件内容。

### 隐私与本地优先

- SQLite 数据库、Tantivy 搜索索引和附件都保存在你的配置目录中。
- 默认拦截远程图片和追踪像素，一键**加载图片**、**信任图片**或**信任发件人**。
- HTML 邮件经过清理，邮件里的 CSS 只作用于邮件区域。
- 密码和 OAuth 令牌用设备专属密钥加密，不会传给界面层。
- 没有遥测。联网只限于邮件同步、你自己开启的翻译、AI 模型、代理和 WebDAV 备份，以及每天向 GitHub 查询一次新版本（可在「设置 → 关于」中关闭）。

### 使用体验

- 浅色、深色、跟随系统三种主题，可设置壁纸；**暗色主题下的 HTML 邮件**可选：保持发件人的浅色设计、简单邮件转暗色，或全部转暗色。
- 侧栏可按账户分组或使用经典样式；窗口变窄时自动切换为紧凑图标栏。
- 内置翻译，可用 DeepL、DeepLX、通用翻译 API 或 AI 模型，支持双语对照阅读。
- 图片和 PDF 附件预览，一键全部保存。
- 中文和英文界面。
- 托盘模式：关闭窗口后仍在后台同步；可设置启动时隐藏到托盘。

### 账户、备份与数据

- Gmail 和 Outlook 使用 OAuth 登录；其他邮箱使用 IMAP/SMTP 或 POP3。
- 输入邮箱地址后，**自动填好服务器设置**，覆盖约 30 家常用邮箱（Outlook、iCloud、Yahoo、QQ、网易 163/126、139、新浪、阿里邮箱等）。
- 每个账户可单独设置同步范围、HTTP 代理，自建服务器可允许自签名证书。
- 本地通讯录，支持收藏、备注和 vCard（`.vcf`）导入导出。
- 本地邮件库，支持 EML 和 mbox 导入导出。
- 设置、规则、联系人和看板卡片可加密备份到文件或 WebDAV，也可定时自动备份。

## 截图

<table>
  <tr>
    <td><img src="site/screenshots/zh/threads.png" alt="会话视图"><br><b>会话视图</b></td>
    <td><img src="site/screenshots/zh/kanban.png" alt="看板"><br><b>看板</b></td>
  </tr>
  <tr>
    <td><img src="site/screenshots/zh/dark.png" alt="暗色主题：HTML 邮件已转暗色并拦截了追踪器"><br><b>暗色主题</b></td>
    <td><img src="site/screenshots/zh/settings.png" alt="外观设置"><br><b>设置</b></td>
  </tr>
</table>

## 安装

在 [Releases](https://github.com/QingJ01/Pebble/releases) 下载最新版本：

| 平台 | 文件 |
| --- | --- |
| Windows | `Pebble_<版本>_x64-setup.exe`（安装版）或 `Pebble_<版本>_x64-portable.zip`（解压后运行 `Pebble.exe`） |
| macOS（Apple 芯片） | `Pebble_<版本>_aarch64-arm64.dmg` |
| macOS（Intel） | `Pebble_<版本>_x64-x64.dmg` |
| Linux | `pebble-mail_<版本>_amd64.AppImage`、`pebble-mail_<版本>_amd64.deb`、`pebble-mail-<版本>-1.x86_64.rpm` |

每个文件都附有对应的 `.sha256` 校验文件。

macOS 版本没有签名。把 Pebble 拷到「应用程序」后，首次打开前运行一次：

```bash
sudo xattr -cr /Applications/Pebble.app
```

Arch Linux 用户可以从 AUR 安装 `pebble-bin`：

```bash
yay -S pebble-bin
```

在 Fedora 等基于 rpm 的发行版上，旧版本的软件包名为 `pebble`，而 Fedora 的 Let's Encrypt ACME 测试服务器也使用这个名字，因此 `dnf upgrade` 可能会把 Pebble 替换掉（[#114](https://github.com/QingJ01/Pebble/issues/114)）。现在软件包名为 `pebble-mail`。切换时先安装新的 rpm，邮件和设置都会保留：

```bash
sudo dnf install ./pebble-mail-<版本>-1.x86_64.rpm
```

然后查看系统中名为 `pebble` 的软件包是什么（如果有的话）：

```bash
rpm -qi pebble
```

只有当它是旧的 Pebble 邮件客户端，即 `Version` 以 `0.` 开头（例如 `0.2.1`）时，才用 `sudo dnf remove pebble` 卸载它。如果它是 Let's Encrypt 的 ACME 测试服务器，或者你不确定，就保留它，它不会影响 `pebble-mail`。

如果之前把 Pebble 固定在了程序坞或任务栏，切换后请重新固定。如果 Pebble 是默认邮件应用，旧软件包卸载后，Pebble 会在下次启动时把该设置改到新软件包上。

### 添加账户

- **Gmail / Outlook：** 使用登录按钮。如果 Google 拦截了你账户的登录，可以改用[应用专用密码](https://myaccount.google.com/apppasswords)手动添加，参见 [#86](https://github.com/QingJ01/Pebble/issues/86)。
- **其他邮箱：** 输入邮箱地址后，常见邮箱会自动填好服务器设置。QQ、163、126、139、新浪等国内邮箱以及 iCloud 一般需要在网页版设置里开启 IMAP/SMTP 并生成**授权码**，填授权码而不是登录密码。

### 数据保存位置

Pebble 默认把数据库、搜索索引、附件、日志和偏好设置保存在系统的应用数据目录。如需换个位置，请在启动 Pebble 前：

- 设置环境变量 `PEBBLE_PROFILE_DIR` 为一个绝对路径；或
- 在程序旁边放一个 `pebble-profile.txt`，第一行写绝对路径或相对于程序目录的路径；或
- 在程序旁边新建 `pebble-profile` 文件夹，数据就放在程序旁边。

下次启动时生效。

## AI 与 MCP

配置模型之前，所有 AI 功能都不会工作；MCP 在你打开之前一直关闭。跟进、提醒、截止日期、每日简报和智能通知不依赖它们。

### 配置模型

1. 打开「设置 → AI 与翻译」。
2. 在**模型连接**里选择**添加 API 服务**，填写 OpenAI 兼容接口地址、API Key 和名称；或者选择 **Continue with ChatGPT**，在浏览器里登录。
3. 用**测试**检查连接，然后为助手（以及可选的翻译）选择连接和模型。

Ollama、LM Studio 等本地模型能让邮件留在本机。局域网地址（如 `http://192.168.1.10:3425`、`10.x`、`.local` 域名）可以用 HTTP，并且不走全局代理；公网地址必须用 HTTPS。删除连接时会列出正在使用它的功能，这些功能会停下，而不是自动换到另一个可能收费的服务。

**ChatGPT 套餐。** 只在你主动使用时消耗套餐额度：向助手提问、**问 Pebble 这封邮件**、点击翻译。通知辅助、AI 总结、简报和 MCP 永远不会用它，也不会退回到付费 API；这些功能需要给助手配一个 API 连接。登录信息保存在本机 Pebble 的加密存储里，不会进入备份。断开连接即退出登录。

### 发送了什么、什么时候发送

| 功能 | 何时发送 | 发给模型的内容 |
| --- | --- | --- |
| 聊天、**问 Pebble 这封邮件** | 你提问时 | 你的问题，以及助手为回答而搜索或阅读的邮件。 |
| LLM 翻译 | 你点击翻译时 | 要翻译的文字。 |
| AI 辅助判断通知 | 你开启的账户收到新邮件时 | 发件人、主题、你是否在收件人里。只有你允许时才附上正文开头，验证码等会打码。 |
| AI 总结邮件 | 邮件卡片第一次在助手里显示时；配置模型后默认开启 | 发件人、主题和正文开头，验证码等会打码。 |
| 简报里的 AI 总结 | 每天一次，默认关闭 | 简报里的发件人和主题，验证码等会打码。 |

「设置 → 通知」会显示每个自动功能发送到的地址，AI 总结也可以在那里关闭。

目前 Gmail 账户不参与聊天、**问 Pebble 这封邮件**、AI 辅助判断通知、AI 总结和 MCP。跟进、提醒和 Pebble 自己识别的截止日期对 Gmail 同样有效。

### 连接 MCP 客户端

1. 启动 Pebble，在「设置 → 连接」里打开**允许 MCP 客户端使用 Pebble**。客户端连接时 Pebble 需要在运行。
2. 把那里显示的命令填到 MCP 客户端里，或把 **Claude Desktop 配置**粘贴进 Claude Desktop 的配置文件。格式如下；真实路径和 endpoint 因电脑和配置目录而异，请从 Pebble 里复制：

   ```json
   {
     "mcpServers": {
       "pebble": {
         "command": "<Pebble 程序路径>",
         "args": ["--mcp", "--endpoint", "<Pebble 里显示的 endpoint>"]
       }
     }
   }
   ```

3. 客户端第一次连接时，Pebble 会询问是否允许，并让你为每个账户选择权限级别。

| 权限级别 | 客户端可用的工具 |
| --- | --- |
| 搜索（发件人、主题、日期） | `mail_list_accounts`、`mail_search`、`mail_list_recent`、`mail_list_open_items` |
| 搜索并显示摘要 | 同上，结果里附带摘要 |
| 读取正文 | 另加 `mail_get_thread`、`mail_get_message` |
| 读取正文并提出草稿 | 另加 `mail_propose_draft`、`mail_proposal_status`、`mail_follow_up` |

允许读取正文后，邮件内容会交给该应用及其 AI 模型，Pebble 无法控制它在那边的去向。只批准你刚刚亲自配置的应用：应用名称由应用自己报告，Pebble 无法确认到底是哪个程序；一旦批准，你账户下运行的任何程序都能使用这个连接。已连接的应用、权限和审计日志都在「设置 → 连接」里，可以随时修改权限或断开。

## 开发

### 环境要求

- Rust（stable）
- Node.js 22.18 及以上
- pnpm 9
- 对应平台的 [Tauri 系统依赖](https://tauri.app/start/prerequisites/)

### 从源码运行

```bash
git clone https://github.com/QingJ01/Pebble.git
cd Pebble
pnpm install
cp .env.example .env   # 可选：Gmail / Outlook 的 OAuth 客户端 ID
pnpm dev
```

`pnpm dev` 会同时启动 Vite 前端和 Tauri 应用。

### OAuth 配置

Gmail 和 Outlook 登录需要在 `.env` 里填写你自己的 OAuth 客户端 ID；IMAP 和 POP3 账户不需要。

| 变量 | 说明 |
| --- | --- |
| `GOOGLE_CLIENT_ID` | Google OAuth 客户端 ID（「桌面应用」类型）。 |
| `GOOGLE_CLIENT_SECRET` | 可选。如果 Google 换取令牌时报 `client_secret is missing`，请填写。 |
| `MICROSOFT_CLIENT_ID` | Microsoft 公共/原生客户端 ID，重定向 URI 为 `http://localhost`。 |
| `MICROSOFT_CLIENT_SECRET` | 可选；公共客户端（PKCE）留空即可。 |

构建时会把这些值编译进应用，优先取环境变量，没有再取 `.env`；只有调试构建会在运行时再次读取。

### 常用命令

| 命令 | 用途 |
| --- | --- |
| `pnpm dev` | 以开发模式运行桌面应用。 |
| `pnpm dev:frontend` | 只运行 Vite 前端。 |
| `pnpm verify` | 运行 CI 的全部检查（Rust 格式、lint 和测试；前端测试和构建）。 |
| `pnpm test` | 前端测试（Vitest）。 |
| `pnpm check:i18n` | 检查中英文文案是否一致。 |
| `pnpm build:frontend` | 类型检查并构建前端。 |
| `pnpm build` | 构建当前平台的桌面应用。 |
| `pnpm build:windows` / `pnpm build:macos` / `pnpm build:linux` | 构建指定平台的安装包（NSIS；`.app` + `.dmg`；AppImage、deb 和 rpm）。 |
| `cargo test --workspace` | Rust 测试。 |

安装包输出在 `target/release/bundle/`。

### 项目结构

```text
Pebble/
|-- src/                    React 前端
|   |-- app/                应用外壳、标题栏、启动逻辑
|   |-- assets/             应用图标
|   |-- components/         通用组件（列表、阅读区、侧栏、对话框）
|   |-- features/           收件箱、写信、搜索、看板、联系人、
|   |                       稍后提醒、星标、邮件库、助手、AI、
|   |                       MCP 连接、通知、设置
|   |-- hooks/              React hooks、查询与变更
|   |-- lib/                IPC 接口、i18n、工具函数
|   |-- locales/            中英文文案
|   |-- stores/             Zustand 状态
|   `-- styles/             全局 CSS 和表单样式
|-- src-tauri/              Tauri 应用、IPC 命令、助手与 MCP 服务
|-- crates/
|   |-- pebble-core/        公共类型与错误
|   |-- pebble-store/       SQLite 存储与迁移
|   |-- pebble-mail/        IMAP、SMTP、POP3、Gmail 和 Outlook 同步
|   |-- pebble-search/      Tantivy 搜索索引
|   |-- pebble-privacy/     HTML 清理与追踪拦截
|   |-- pebble-crypto/      凭据加密
|   |-- pebble-oauth/       OAuth 2.0（PKCE）
|   |-- pebble-rules/       规则引擎
|   |-- pebble-notify/      智能通知分级与截止时间
|   |-- pebble-notify-eval/ 智能通知评测工具
|   |-- pebble-mcp/         本地 MCP 桥接（stdio）
|   |-- pebble-translate/   翻译服务
|   |-- pebble-webdav/      WebDAV 备份
|   `-- pebble-bench/       列表、搜索和渲染的基准测试
|-- tests/                  前端测试
`-- site/                   项目网站与截图
```

### 技术栈

| 层 | 技术 |
| --- | --- |
| 桌面外壳 | Tauri 2 |
| 后端 | Rust |
| 前端 | React 19、TypeScript |
| 状态管理 | Zustand、TanStack Query |
| 数据库 | SQLite（rusqlite） |
| 搜索 | Tantivy |
| 样式 | Tailwind CSS 4 与应用 CSS |
| 国际化 | i18next |

## 快捷键

| 快捷键 | 操作 |
| --- | --- |
| `J` / `K` | 下一封 / 上一封 |
| `Enter` | 打开邮件 |
| `E` | 归档 |
| `S` | 星标 |
| `R` / `A` / `F` | 回复 / 回复全部 / 转发 |
| `C` | 写新邮件 |
| `/` | 聚焦搜索框 |
| `Ctrl+K` | 命令面板 |
| `Ctrl+Shift+I` / `Ctrl+Shift+K` | 收件箱 / 看板 |
| `Ctrl+Shift+F` | 搜索 |
| `T` | 翻译选中文本 |
| `Ctrl+Shift+T` | 双语对照 |
| `Esc` | 关闭或返回 |

所有快捷键都可以在「设置 → 快捷键」中修改。

## Pebble Web

更喜欢用浏览器？**[Pebble Web](https://github.com/QingJ01/Pebble-Web)** 是可自行部署的网页版，用 Docker 运行，和桌面版共用 Rust 核心与 React 前端。

```bash
curl -fsSL https://raw.githubusercontent.com/QingJ01/Pebble-Web/main/docker-compose.yml -o docker-compose.yml && docker compose up -d
```

## 项目状态

Pebble 仍在积极开发中，可以日常使用，但邮件客户端处理的是敏感数据，各家服务商的行为也不尽相同。请备份重要邮件；升级前看一下[更新日志](CHANGELOG.md)，部分版本首次启动时会迁移数据库（迁移前会自动备份）。

## 参与贡献

欢迎提交 Issue 和 Pull Request。请让改动保持聚焦，行为变化尽量附上测试。提交 PR 前请运行 `pnpm verify`，它和 CI 跑的检查相同。

## 许可证

Pebble 使用 [GNU Affero General Public License v3.0](LICENSE) 许可证。

---

<p align="center">
  由 <a href="https://github.com/QingJ01">QingJ</a> 开发。
</p>
