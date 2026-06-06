# 架构设计 — webseek-tui

## 模块图

```
lib.rs (编排层)
 ├── error.rs    ── AppError 结构化错误 (thiserror, 9 变体)
 ├── skills.rs   ── Skill 可插拔技能系统 (3 内置技能)
 ├── agent.rs    ── Agent 循环编排 (最高 15 轮, 5 次错误上限, 防死循环)
 ├── state.rs    ── AppConfig · Pricing · TokenPoint · MonitorSnapshot · SharedState
 ├── tools.rs    ── 5 工具 + LazyLock 注册表 + 安全策略
 ├── llm.rs      ── LlmClient trait · DeepSeekClient (SSE + 工具调用)
 ├── server.rs   ── axum HTTP 服务 (6 endpoints, 输入验证, Agent 循环)
 ├── tray.rs     ── 系统托盘菜单
 ├── mica.rs     ── Windows 11 Mica 毛玻璃
 └── commands.rs ── Tauri IPC 桥接
```

## 模块详解

### `error.rs` — 结构化错误类型

通过 `thiserror` 派生，提供统一的 `AppError` 枚举：

| 变体 | 说明 |
|------|------|
| `Llm` | LLM API 调用错误 |
| `Tool` | 工具执行错误 |
| `PathEscape` | 路径越界 (工作目录外访问) |
| `NoApiKey` | API 密钥未配置 |
| `Io` | 文件 I/O 错误 |
| `Json` | 序列化/反序列化错误 |
| `Http` | HTTP 请求错误 |
| `SecurityDenied` | 安全策略拦截 (黑名单命令等) |

类型别名：`AppResult<T> = Result<T, AppError>`。

### `skills.rs` — 可插拔技能系统

| 类型 | 用途 |
|------|------|
| `Skill` | 技能定义：`id`, `name`, `description`, `system_prompt`, `allowed_tools` |
| `find_skill()` | 按 id 查询技能 |
| `skill_ids()` | 返回所有已注册技能 id |
| `build_system_prompt()` | 为指定技能构建完整的 system prompt |

3 个内置技能：
- **coding** — 全权限 (读/写/执行/搜索)
- **file-ops** — 只读 (读/列/搜索，禁止写和执行)
- **shell-safe** — 安全执行 (允许 exec_shell，禁止 write_file)

### `agent.rs` — Agent 循环编排

独立的 Agent 循环模块，从 `server.rs` 中抽取：

- 最高 15 轮迭代
- 5 次连续错误上限，防死循环
- UTF-8 安全截断 (`truncate()`)
- `AGENT_SYSTEM_PROMPT` 常量

### `state.rs` — 共享应用状态

整个应用的唯一数据源。通过 `Arc<Mutex<T>>` 同时被 Tauri IPC 层和 axum HTTP 服务器访问。

| 类型 | 用途 |
|------|------|
| `AppConfig` | API 端点、密钥、模型名、定价 |
| `Pricing` | 按 token 类型定价（输入/输出/缓存命中，每百万 token） |
| `TokenPoint` | 时间序列数据点：`node`, `input`, `output`, `cache_hit`, `cumulative`, `timestamp` |
| `MonitorSnapshot` | 实时 token 统计，提供 `add_usage()` 方法累加；包含 `token_history: Vec<TokenPoint>` 用于面积图 |
| `SharedState` | 组合体：`config` + `snapshot` + `server_handle` |

### `tools.rs` — Agent 工具系统

实现 OpenAI 函数调用协议：

1. **工具定义**：`agent_tools()` 返回 DeepSeek 期望格式的 `Vec<ToolDef>`
2. **工具执行**：`execute(name, args, workspace)` 通过 `LazyLock<HashMap>` 注册表分发到各工具处理函数
3. **调用解析**：`ToolCall` / `ToolCallFunction` 结构体附带 Serde 派生，同时支持序列化（发送定义）和反序列化（解析 LLM 响应）
4. **注册表**：`LazyLock<HashMap<&str, fn>>` 替代硬编码 `match` 分发，提供 `has_tool()` 查询 API

安全常量：

| 常量 | 值 | 说明 |
|------|-----|------|
| `DANGEROUS_PATTERNS` | 11 个正则模式 | `exec_shell` 命令黑名单 |
| `SHELL_TIMEOUT` | 30s | 命令超时 (thread+channel) |
| `MAX_COMMAND_LEN` | 4096 | 命令最大长度 |
| `MAX_FILE_SIZE` | 10MB | 文件读写上限 |

可用工具：
- `read_file` — 读取文件内容，带行号（拒绝目录，10MB 限制）
- `write_file` — 写入内容，自动创建父目录（10MB 限制）
- `list_dir` — 排序目录列表，目录后缀 `/`（拒绝非目录）
- `exec_shell` — 通过 `powershell.exe` 在工作目录执行命令（30s 超时，黑名单过滤，4096 字符限制）
- `grep_files` — 递归大小写不敏感搜索，最大深度 3，跳过 `.` 和 target/node_modules

### `llm.rs` — LLM 客户端抽象

| 类型 | 角色 |
|------|------|
| `LlmClient` trait | `async fn stream_chat(messages, tools) -> Receiver<StreamEvent>` |
| `DeepSeekClient` | 实现 `LlmClient`，含 SSE 解析和工具调用累积 |
| `ChatMessage` | OpenAI 兼容消息，含 `tool_calls` 和 `tool_call_id` 字段 |
| `StreamEvent` | `Delta` · `ToolCalls` · `Usage` · `Done` · `Error` |

工具调用在流式 delta 中逐步到达。客户端用 `HashMap<usize, ToolCallAccum>` 以 `index` 为键累积，流结束后发送合并的 `ToolCalls` 事件。

SSE 解析器跳过注释行（`:` 开头），错误响应体截断至 500 字符。

### `server.rs` — HTTP 服务 + Agent 循环

路由：

| 方法 | 路径 | 说明 |
|--------|------|------|
| `GET` | `/` | 聊天 HTML 界面 |
| `POST` | `/api/chat` | **Agent 端点** — SSE 流式 + 工具调用循环，含输入验证 |
| `GET` | `/api/usage` | 当前 `MonitorSnapshot` JSON |
| `GET` `/POST` | `/api/config` | 设置/查询 API key |
| `POST` | `/api/monitor/toggle` | 切换监控面板显示 |
| `GET` | `/api/models` | 获取模型列表 (DeepSeek API + 内置 fallback) |

**输入验证**（`/api/chat`）：
- 消息数量上限：50 条
- 单条消息截断：32KB
- 空消息拒绝

**Agent 循环**（在 `chat` 处理器中）：

```
1. 构建消息：system prompt + 对话历史
2. 带工具发送给 LLM
3. 接收：delta 文本 → SSE 推送给客户端
          tool_calls → 执行工具 → 追加工具结果 → 回到步骤 2
          无 tool_calls → 发送 done，退出
4. 每条用户消息最多 15 轮
```

SSE 事件类型：

| 事件 | 数据 |
|-------|------|
| `delta` | `{ "content": "..." }` |
| `tool_start` | `{ "name": "read_file" }` |
| `tool_end` | `{ "name": "read_file", "result": "1|use serde..." }` |
| `usage` | `{ "input_tokens": 100, "output_tokens": 50, "cache_hit_tokens": 30 }` |
| `done` | `{}` |
| `error` | `{ "message": "..." }` |

HTTP 服务器运行在独立 `std::thread` 中，拥有自己的 Tokio runtime，避免与 Tauri 的 runtime 冲突。

### `tray.rs` — 系统托盘

右键菜单："Open Chat" → 打开浏览器，"Toggle Monitor" → 切换 Mica 面板，"Quit" → 退出。

### `mica.rs` — Windows 11 Mica 效果

调用 `DwmSetWindowAttribute(hwnd, 38, &2)` 为监控窗口启用 Mica 毛玻璃。非 Windows 平台为空操作。

### `commands.rs` — Tauri IPC

两个供监控面板 webview 调用的 Tauri 命令：
- `get_snapshot` — 返回当前 `MonitorSnapshot`
- `set_api_config` — 更新 API 配置

## 关键设计决策

1. **使用 `std::sync::Mutex` 而非 `tokio::sync::Mutex`**：监控 webview 在 Tauri 主线程运行，HTTP 服务器在独立线程。`std::sync::Mutex` 跨线程可用。锁守卫在 `.await` 之间通过作用域管理生命周期。

2. **HTTP 服务器使用独立 Tokio runtime**：通过 `std::thread::spawn` + `tokio::runtime::Runtime::new()` 避免与 Tauri 内置 async runtime 冲突。

3. **SSE 而非 WebSocket**：Server-Sent Events 提供单向服务端到客户端流式传输，对此场景比 WebSocket 更简单。

4. **Agent 循环放在 server 而非 LLM client 中**：Agent 编排逻辑（决定何时调用工具、组装结果）放在 `server.rs`，因为它需要同时访问 LLM 客户端和文件系统 — 两个 LLM trait 不应拥有的依赖。

5. **工作目录默认为启动目录**：Agent 的工作目录默认为 exe 启动时的目录。Web UI 可通过 chat 请求的 `workspace` 字段覆盖。

6. **`LazyLock` 工具注册表**：用 `LazyLock<HashMap>` 替代硬编码 `match`，使工具注册与分发解耦，新增工具只需在注册表中添加一条映射。

7. **结构化错误**：`thiserror` 派生的 `AppError` 枚举统一了整个应用的错误处理，避免了 `Box<dyn Error>` 的模糊性。

## 依赖说明

| Crate | 用途 |
|-------|------|
| `tauri` 2 | 桌面窗口、托盘、webview |
| `axum` 0.7 | HTTP 服务器（轻量级、基于 tower） |
| `reqwest` 0.12 | DeepSeek API HTTP 客户端 |
| `serde` / `serde_json` | 全项目序列化 |
| `tokio` | 异步运行时 |
| `tower-http` | CORS 层（允许浏览器访问） |
| `async-trait` | `#[async_trait]` 支持 `LlmClient` |
| `thiserror` | `AppError` 派生宏 |
| `open` | 从托盘打开浏览器 |
| `windows` 0.58 | `DwmSetWindowAttribute` 实现 Mica |
