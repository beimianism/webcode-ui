# webseek-tui v0.1.0

> 本项目主要基于 CodeWhale 完成，DeepSeek 开发。属于其二次开发。
> 本项目为大学生创作且处于极早期阶段，一切并不明确，谨慎使用。

桌面 AI 编程助手。一个 `webseek.exe` — 双击启动，自动缩至系统托盘。
打开浏览器访问 `http://localhost:8088`，即可与一个能读取文件、执行命令、编写代码的 Agent 对话。

## 功能特性

- **Agent 模式** — LLM 被赋予工具权限（读文件、写文件、列目录、执行命令、搜索代码），自主循环完成任务
- **节点图谱聊天** — Open Design NodeChat 界面：每条消息都是对话树中的一个节点
- **系统托盘** — 应用静默运行在通知区域；右键可打开聊天页或切换监控面板
- **Mica 监控面板** — 可切换的 Windows 11 Mica 半透明面板，实时显示 token 输入/输出、缓存命中率和费用
- **SSE 流式传输** — Agent 回复和工具执行结果通过 Server-Sent Events 实时推送
- **网页内输入 API Key** — 在浏览器中直接粘贴 DeepSeek 密钥，无需设置环境变量
- **技能系统** — 3 个内置技能：coding（全权限）、file-ops（只读）、shell-safe（安全执行）
- **安全防护** — 命令黑名单、文件大小限制、命令超时、输入验证、路径越界检测
- **国际化** — 自动检测浏览器语言，支持中文/英文双语界面

## 快速开始

### 前置条件

- Windows 11（内置 WebView2）或 Windows 10（需安装 [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)）
- 一个 [DeepSeek API key](https://platform.deepseek.com/)
- [Rust](https://rustup.rs) 1.75+（从源码构建时需要）

### 构建

```powershell
cd src-tauri
cargo build --release
```

编译产物位于 `target/release/webseek-tui.exe`。

### 运行

双击 `webseek-tui.exe`。程序会出现在系统托盘（任务栏右下角）。

右键托盘图标：
- **Open Chat in Browser** → 打开 `http://localhost:8088`
- **Toggle Monitor** → 显示/隐藏桌面 token 监控面板
- **Quit** → 退出程序

在浏览器中：
1. 在顶部栏粘贴 DeepSeek API key
2. 开始对话 — Agent 会自动调用工具读取文件、执行命令等

### Agent 指令示例

```
"列出所有 .rs 文件"           → Agent 执行 list_dir
"读取 Cargo.toml 内容"       → Agent 执行 read_file
"运行 cargo check"           → Agent 执行 exec_shell
"在代码中搜索 'TODO'"        → Agent 执行 grep_files
"创建一个新文件"              → Agent 执行 write_file
```

## 项目架构

```
webseek-tui/
├── src-tauri/                # Tauri 2 + Rust 后端
│   ├── Cargo.toml            # 依赖声明
│   ├── tauri.conf.json       # 窗口与托盘配置
│   └── src/
│       ├── main.rs           # Windows 入口
│       ├── lib.rs            # 编排层（9 个模块，~30 行）
│       ├── error.rs          # 结构化错误 (thiserror, 9 变体)
│       ├── skills.rs         # 可插拔技能系统 (3 内置技能)
│       ├── agent.rs          # Agent 循环编排
│       ├── state.rs          # 应用配置、定价、TokenPoint、监控快照、共享状态
│       ├── llm.rs            # LLM 客户端抽象 + DeepSeek 实现（含工具调用）
│       ├── server.rs         # axum HTTP 服务：Agent 循环 + SSE (6 endpoints)
│       ├── tools.rs          # 5 个工具 + LazyLock 注册表 + 安全策略
│       ├── tray.rs           # 系统托盘菜单
│       ├── mica.rs           # Windows 11 Mica 毛玻璃效果
│       └── commands.rs       # Tauri IPC 桥接
├── web/index.html            # 聊天界面（编译进二进制）
├── stats/index.html          # Mica 监控面板 (含 log10 面积图)
└── docs/                     # 技术文档
    ├── ARCHITECTURE.md       # 架构设计
    └── API.md                # 接口文档
```

## 数据流

```
┌─────────────┐   POST /api/chat (SSE)    ┌──────────┐   POST /v1/chat/completions  ┌──────────────┐
│   浏览器     │ ────────────────────────→ │  axum    │ ──────────────────────────→ │  DeepSeek API│
│ (localhost)  │ ←── SSE: delta·usage·tool│  服务器   │ ←── SSE: content·usage·tool │              │
└─────────────┘                          └────┬─────┘                             └──────────────┘
                                              │
                                      Agent 循环 (≤15 轮)
                                      工具调用 → 执行 → 结果 → LLM
                                              │
                                      ┌───────┴───────┐
                                      │   文件系统     │
                                      │   Shell       │
                                      └───────────────┘
```

## v0.0.2 更新内容 (unreleased)

- **技能系统** — 3 个内置技能（coding / file-ops / shell-safe），通过 Skill registry 管理
- **结构化错误** — `AppError` 枚举 (thiserror)，9 个变体统一错误处理
- **Token 历史** — `TokenPoint` 时间序列 + log10 面积图可视化
- **工具注册表** — `LazyLock<HashMap>` 替代硬编码分发
- **安全增强** — 命令黑名单 (11 模式)、30s 超时、10MB 读写限制、路径越界检测、输入验证
- **新端点** — `GET /api/models`、`POST /api/monitor/toggle`
- **国际化** — 中英双语自动切换
- **Rust 2024** — 升级至 Rust edition 2024

详见 [CHANGELOG.md](CHANGELOG.md)。

## 许可证

MIT — 详见 [LICENSE](LICENSE)
