# 接口文档 — webseek-tui

所有端点位于 `http://127.0.0.1:8088`。已开放所有来源的 CORS 访问。

## REST 端点

### `GET /` — 聊天界面

返回聊天 Web UI（带 Agent 支持的 NodeChat 界面）。

**响应**：`text/html`

---

### `POST /api/config` — 设置/查询 API 密钥

支持 `GET` 和 `POST` 两种方法。

**请求**：
```json
{ "api_key": "sk-your-key-here" }
```

**响应**：
```json
{ "configured": true }
```

密钥仅存于内存中（重启后丢失）。在打开聊天页时调用一次即可。

发送空 body 可查询是否已设置：
```json
{}
```
响应：`{ "configured": true }` 或 `{ "configured": false }`。

---

### `GET /api/usage` — 获取 token 统计

返回当前 token/用量统计。

**响应**：
```json
{
  "input_tokens": 45000,
  "output_tokens": 12000,
  "cached_tokens": 28000,
  "reasoning_tokens": 0,
  "cost_usd": 0.0234,
  "turns": 12,
  "cache_hit_rate": 0.62,
  "connected": true,
  "status_text": "agent",
  "token_history": [
    { "node": "grep_files", "input": 120, "output": 45, "cache_hit": 0, "cumulative": 165, "timestamp": "21:30:10" }
  ],
  "last_updated": "21:30:15"
}
```

| 字段 | 类型 | 说明 |
|-------|------|------|
| `input_tokens` | `u64` | 累计输入 token 数 |
| `output_tokens` | `u64` | 累计输出 token 数 |
| `cached_tokens` | `u64` | 累计缓存命中 token 数 |
| `reasoning_tokens` | `u64` | 累计推理（思考）token 数 |
| `cost_usd` | `f64` | 美元估算费用 |
| `turns` | `u64` | LLM 轮次数（含 Agent 循环迭代） |
| `cache_hit_rate` | `f64` | 缓存命中率（0.0 - 1.0） |
| `connected` | `bool` | 服务器运行时始终为 `true` |
| `status_text` | `string` | 当前状态标签 |
| `token_history` | `[TokenPoint]` | 时间序列 token 消费历史 (用于面积图) |
| `last_updated` | `string` | 最后更新时间戳（HH:MM:SS） |

---

### `GET /api/models` — 获取模型列表

从 DeepSeek API 获取可用模型列表，含内置 fallback。

**响应**：
```json
{
  "models": [
    { "id": "deepseek-chat", "name": "DeepSeek Chat" },
    { "id": "deepseek-reasoner", "name": "DeepSeek Reasoner" }
  ]
}
```

API 不可用时返回内置静态列表，确保 UI 始终可用。

---

### `POST /api/monitor/toggle` — 切换监控面板

从 Web UI 远程切换 Mica 监控面板的显示/隐藏状态。

**请求**：空 body（无需参数）

**响应**：
```json
{ "visible": true }
```

`visible` 表示切换后的新状态。

---

### `POST /api/chat` — Agent 对话（SSE 流式）

主 Agent 端点。发送消息，接收含工具执行的流式响应。

**请求**：
```json
{
  "messages": [
    { "role": "user", "content": "列出所有 .rs 文件" }
  ],
  "workspace": "C:\\Users\\x1908\\Documents\\my-project"
}
```

| 字段 | 类型 | 必填 | 说明 |
|-------|------|------|------|
| `messages` | `[{role, content}]` | 是 | 对话历史。role：`"user"` 或 `"assistant"` |
| `workspace` | `string` | 否 | 工具工作目录，默认为 exe 启动目录 |

**输入验证**：

| 规则 | 说明 |
|------|------|
| 消息数量上限 | 最多 50 条消息，超出部分丢弃 |
| 单条消息截断 | 每条消息截断至 32KB |
| 空消息拒绝 | 最后一条消息的 content 为空时返回 400 错误 |

**响应**：`text/event-stream` (SSE)

---

## SSE 事件

聊天端点流式推送以下事件。每个事件含 `type` 字段和对应数据。

### `delta` — 文本内容

Agent 回复的文本片段。

```
event: delta
data: {"type":"delta","content":"以下是我找到的 Rust 文件：\n"}
```

### `tool_start` — 工具开始执行

Agent 即将执行一个工具。

```
event: tool_start
data: {"type":"tool_start","name":"list_dir"}
```

### `tool_end` — 工具执行完成

包含工具的输出结果。

```
event: tool_end
data: {"type":"tool_end","name":"list_dir","result":"5 个条目：\n  src/\n  Cargo.toml\n  src/main.rs\n  src/lib.rs\n  target/"}
```

`result` 字段截断至 2000 字符。

### `usage` — Token 用量

当前 LLM 调用的 token 统计。

```
event: usage
data: {"type":"usage","input_tokens":150,"output_tokens":42,"cache_hit_tokens":120}
```

### `done` — 对话完成

Agent 已完成回复（无需更多工具调用）。

```
event: done
data: {"type":"done"}
```

### `error` — 错误

```
event: error
data: {"type":"error","message":"HTTP 401: 无效的 API key"}
```

---

## Agent 循环伪代码

```
收到用户消息：
    messages = [system_prompt, ...对话历史]
    循环 0..15 轮：
        stream = llm.stream_chat(messages, tools)
        tool_calls = []
        遍历 stream 中的事件：
            如果是 delta → 推送给客户端
            如果是 usage → 更新统计，推送给客户端
            如果是 tool_calls → 收集
        如果 tool_calls 为空 → 发送 done，跳出循环
        遍历每个 tool_call：
            result = execute(name, args, workspace)
            发送 tool_start + tool_end 给客户端
            将工具结果加入 messages
        继续下一轮
```

## Tauri IPC 命令

监控面板（webview）可通过 `window.__TAURI__.invoke()` 调用。

### `get_snapshot` — 获取监控快照

```js
const snap = await invoke("get_snapshot");
// { input_tokens: 45000, output_tokens: 12000, ... }
```

### `set_api_config` — 更新 API 配置

```js
await invoke("set_api_config", {
  endpoint: "https://api.deepseek.com/v1/chat/completions",
  apiKey: "sk-...",
  model: "deepseek-chat"
});
```
