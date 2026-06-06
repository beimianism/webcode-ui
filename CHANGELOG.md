# Changelog

## v0.0.2 (unreleased)

### Added
- **Skills system** (`skills.rs`): 3 built-in skills — coding (full access), file-ops (read-only), shell-safe (exec without write). Skill registry with `find_skill()`, `skill_ids()`, `build_system_prompt()`.
- **Structured errors** (`error.rs`): `AppError` enum with 9 variants + `AppResult<T>` type alias via `thiserror`.
- **Token history** (`state.rs`): `TokenPoint` struct + `MonitorSnapshot.token_history` field for time-series area chart.
- **Log10 area chart** (`stats/index.html`): Canvas-based per-node token consumption chart with 8-level HSL color gradient (10⁰→10⁸) and log10 Y-axis.
- **i18n** (stats/index.html + web/index.html): Auto-detect `navigator.language` for zh-CN / English bilingual UI.
- **Tool registry** (`tools.rs`): `LazyLock<HashMap>` replaces hardcoded `match` dispatch. `has_tool()` query API.
- `GET /api/models` endpoint: fetch model list from DeepSeek API with builtin fallback.
- `POST /api/monitor/toggle` endpoint: toggle monitor window from web UI.

### Changed
- Rust edition: `2021` → `2024`.
- `exec_shell`: added 30s timeout via thread+channel, command blacklist (11 dangerous patterns), max command length 4096.
- `read_file`: added directory rejection, 10MB file size limit.
- `write_file`: added 10MB content size limit.
- `list_dir`: added non-directory rejection.
- Server `chat` handler: message count limit (50), per-message length truncation (32KB), empty message rejection.
- SSE parser: skip SSE comment lines (`:`), truncate error response bodies to 500 chars.
- `agent.rs`: `Arc<DeepSeekClient>` removed (unnecessary), UTF-8 safe `truncate()`, `AGENT_SYSTEM_PROMPT` extracted as constant.
- `lib.rs`: now 9 modules (added `error`, `skills`).

## v0.0.1
- Initial release: Tauri 2 desktop app with axum HTTP server, DeepSeek Agent loop, 5 tools, system tray, Mica acrylic monitor panel, NodeChat web UI with graph visualization.
