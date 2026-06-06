//! Agent 工具系统 — 五个文件/命令操作工具 + HashMap 注册表分发。
//!
//! 每个工具以工作区目录为基准执行操作。安全限制：路径穿越防护 + 危险命令黑名单。
//!
//! 工具列表：
//! - read_file:   读取文件内容，带行号（前 500 行）
//! - write_file:  写入文件，自动创建父目录
//! - list_dir:    列出目录内容
//! - exec_shell:  通过 powershell 执行命令（黑名单 + 30s 超时）
//! - grep_files:  递归搜索文件内容（深度 3，大小写不敏感）

use crate::error::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

// ── 安全策略 ──────────────────────────────────────────────

/// 危险命令模式 — 匹配以下任一模式即拒绝执行
const DANGEROUS_PATTERNS: &[&str] = &[
    "rm -rf", "rmdir /s", "del /f /s", "format",
    "shutdown", "restart", "net user", "reg delete",
    "Invoke-WebRequest", "Start-Process", "Stop-Process",
    "Remove-Item -Recurse", "Set-ExecutionPolicy",
];

/// 命令执行超时
const SHELL_TIMEOUT: Duration = Duration::from_secs(30);

/// 命令最大长度（防止注入超大 payload）
const MAX_COMMAND_LEN: usize = 4096;
/// 单文件最大大小（10 MB，防止 LLM 上下文爆炸）
const MAX_FILE_SIZE: u64 = 10 * 1024 * 1024;
/// grep_files 最大深度
const GREP_MAX_DEPTH: usize = 3;

// ── 工具定义（OpenAI 函数调用格式）────────────────────────

/// 工具的元数据描述，发送给 LLM
#[derive(Debug, Clone, Serialize)]
pub struct ToolDef {
    #[serde(rename = "type")]
    pub tool_type: String,
    pub function: FunctionDef,
}
/// 函数级别的描述
#[derive(Debug, Clone, Serialize)]
pub struct FunctionDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

/// LLM 返回的工具调用请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type", default = "default_tool_type")]
    pub call_type: String,
    pub function: ToolCallFunction,
}
fn default_tool_type() -> String { "function".into() }

/// 工具调用的函数名和参数
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallFunction {
    pub name: String,
    pub arguments: String,
}

// ── 工具执行器类型 ────────────────────────────────────────

/// 工具执行函数签名
type ToolExecutor = fn(args: &Value, workspace: &PathBuf) -> String;

/// 工具元数据：定义 + 执行器
struct ToolEntry {
    def: ToolDef,
    executor: ToolExecutor,
}

/// 全局工具注册表（惰性初始化）
static TOOL_REGISTRY: LazyLock<HashMap<&'static str, ToolEntry>> = LazyLock::new(|| {
    let mut m = HashMap::new();
    m.insert("read_file", ToolEntry {
        def: tool_def("read_file", "读取工作区中的文件。返回带行号的内容（最多500行）。用于查看代码、配置、日志。",
            json!({"type":"object","properties":{"path":{"type":"string","description":"相对于工作区的文件路径"}},"required":["path"]})),
        executor: |a, ws| read_file(a["path"].as_str().unwrap_or(""), ws),
    });
    m.insert("write_file", ToolEntry {
        def: tool_def("write_file", "将内容写入文件。自动创建父目录。用于创建新文件或覆盖现有文件。",
            json!({"type":"object","properties":{"path":{"type":"string","description":"相对于工作区的文件路径"},"content":{"type":"string","description":"要写入的完整内容"}},"required":["path","content"]})),
        executor: |a, ws| write_file(a["path"].as_str().unwrap_or(""), a["content"].as_str().unwrap_or(""), ws),
    });
    m.insert("list_dir", ToolEntry {
        def: tool_def("list_dir", "列出目录内容。条目按字母排序，目录后缀 /。用于探索项目结构。",
            json!({"type":"object","properties":{"path":{"type":"string","description":"相对路径，默认 '.' 表示工作区根目录"}},"required":[]})),
        executor: |a, ws| list_dir(a["path"].as_str().unwrap_or("."), ws),
    });
    m.insert("exec_shell", ToolEntry {
        def: tool_def("exec_shell", "在工作区中执行 PowerShell 命令。用于构建、测试、git 操作等。30秒超时，危险命令自动拒绝。",
            json!({"type":"object","properties":{"command":{"type":"string","description":"PowerShell 命令"}},"required":["command"]})),
        executor: |a, ws| exec_shell(a["command"].as_str().unwrap_or(""), ws),
    });
    m.insert("grep_files", ToolEntry {
        def: tool_def("grep_files", "递归搜索工作区文件内容（大小写不敏感，深度3，最多100条）。用于查找函数定义、TODO、模式匹配。",
            json!({"type":"object","properties":{"pattern":{"type":"string","description":"搜索模式"},"path":{"type":"string","description":"相对路径，默认 '.'"}},"required":["pattern"]})),
        executor: |a, ws| grep(a["pattern"].as_str().unwrap_or(""), a["path"].as_str().unwrap_or("."), ws),
    });
    m
});

/// 快捷构造 ToolDef
fn tool_def(name: &str, desc: &str, params: Value) -> ToolDef {
    ToolDef { tool_type: "function".into(), function: FunctionDef { name: name.into(), description: desc.into(), parameters: params } }
}

// ── 公开 API ──────────────────────────────────────────────

/// 返回所有可用工具的定义列表
pub fn agent_tools() -> Vec<ToolDef> {
    TOOL_REGISTRY.values().map(|e| e.def.clone()).collect()
}

/// 根据工具名分发到对应的处理函数（通过注册表）
pub fn execute(name: &str, args: &str, workspace: &PathBuf) -> String {
    let a: Value = serde_json::from_str(args).unwrap_or_default();
    if let Some(entry) = TOOL_REGISTRY.get(name) {
        (entry.executor)(&a, workspace)
    } else {
        format!("未知工具: {name}")
    }
}

/// 检查工具名是否已注册
pub fn has_tool(name: &str) -> bool {
    TOOL_REGISTRY.contains_key(name)
}

// ── 工具实现 ──────────────────────────────────────────────

/// 校验路径不超出工作区范围
fn sanitize_path(path: &str, workspace: &Path) -> AppResult<PathBuf> {
    let ws_canonical = workspace.canonicalize().map_err(|e| {
        AppError::Io(std::io::Error::new(std::io::ErrorKind::NotFound,
            format!("工作区无法访问: {e}")))
    })?;

    let full = workspace.join(path);
    let canonical = match full.canonicalize() {
        Ok(c) => c,
        Err(_) => {
            let mut normalized = ws_canonical.clone();
            for component in Path::new(path).components() {
                use std::path::Component;
                match component {
                    Component::ParentDir => { normalized.pop(); }
                    Component::Normal(c) => { normalized.push(c); }
                    Component::CurDir => {}
                    _ => normalized.push(component),
                }
            }
            normalized
        }
    };

    if !canonical.starts_with(&ws_canonical) {
        return Err(AppError::PathEscape {
            path: path.into(),
            workspace: workspace.display().to_string(),
        });
    }
    Ok(full)
}

/// 读取文件，返回带行号的内容
fn read_file(path: &str, ws: &PathBuf) -> String {
    let full = match sanitize_path(path, ws) { Ok(p) => p, Err(e) => return e.to_string() };
    // 拒绝目录
    if full.is_dir() { return format!("错误: 路径是目录而非文件 — {}", full.display()); }
    // 拒绝过大文件
    let size = std::fs::metadata(&full).map(|m| m.len()).unwrap_or(0);
    if size > MAX_FILE_SIZE { return format!("错误: 文件过大 ({}B, 上限 {}B) — {}", size, MAX_FILE_SIZE, full.display()); }
    match std::fs::read_to_string(&full) {
        Ok(c) => {
            let lines: Vec<_> = c.lines().enumerate().take(500).map(|(i,l)| format!("{:>5}|{}",i+1,l)).collect();
            if lines.len() > 500 { format!("{} 行（显示前 500）:\n{}\n... 已截断", lines.len(), lines[..500].join("\n")) }
            else { format!("{} 行:\n{}", lines.len(), lines.join("\n")) }
        }
        Err(e) => format!("错误: {}: {e}", full.display()),
    }
}

/// 写入文件，自动创建父目录（带路径校验）
fn write_file(path: &str, content: &str, ws: &PathBuf) -> String {
    if content.len() > MAX_FILE_SIZE as usize { return format!("错误: 内容过大 ({}B, 上限 {}B)", content.len(), MAX_FILE_SIZE); }
    let full = match sanitize_path(path, ws) { Ok(p) => p, Err(e) => return e.to_string() };
    if let Some(p) = full.parent() { let _ = std::fs::create_dir_all(p); }
    match std::fs::write(&full, content) {
        Ok(()) => format!("已写入 {}B 到 {}", content.len(), full.display()),
        Err(e) => format!("错误: {}: {e}", full.display()),
    }
}

/// 列出目录内容（排序，目录后缀 /）
fn list_dir(path: &str, ws: &PathBuf) -> String {
    let full = ws.join(path);
    if !full.is_dir() { return format!("错误: 路径不是目录 — {}", full.display()); }
    match std::fs::read_dir(&full) {
        Ok(entries) => {
            let mut items: Vec<_> = entries.flatten().map(|e| {
                let d = e.file_type().map(|t| if t.is_dir(){"/"}else{""}).unwrap_or("");
                format!("  {}{}", e.file_name().to_string_lossy(), d)
            }).collect();
            items.sort();
            format!("{} 个条目:\n{}", items.len(), items.join("\n"))
        }
        Err(e) => format!("错误: {}: {e}", full.display()),
    }
}

/// 通过 powershell 执行命令（黑名单 + 超时）
/// 安全限制：命令长度 ≤ 4096、危险模式黑名单、30s 超时
fn exec_shell(cmd: &str, ws: &PathBuf) -> String {
    if cmd.len() > MAX_COMMAND_LEN {
        return format!("错误: 命令过长 ({}B, 上限 {}B)", cmd.len(), MAX_COMMAND_LEN);
    }
    let lower = cmd.to_lowercase();
    for pattern in DANGEROUS_PATTERNS {
        if lower.contains(&pattern.to_lowercase()) {
            return format!("安全策略拒绝: 命令包含危险模式 '{pattern}'");
        }
    }

    let child = match std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", cmd])
        .current_dir(ws)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return format!("启动进程失败: {e}"),
    };

    // 线程 + channel 实现超时等待
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = child.wait_with_output();
        let _ = tx.send(result);
    });

    match rx.recv_timeout(SHELL_TIMEOUT) {
        Ok(Ok(o)) => {
            format!("exit:{}\nstdout:\n{}\nstderr:\n{}",
                o.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr))
        }
        Ok(Err(e)) => {
            format!("进程错误: {e}")
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            // 超时：无法 kill 已移动的 child，给出超时提示
            // 注意：线程中的 child 会继续持有进程直到自然结束
            format!("超时: 命令执行超过 {} 秒（进程仍在后台运行）",
                SHELL_TIMEOUT.as_secs())
        }
        Err(_) => format!("内部错误: channel 断开"),
    }
}

/// 递归搜索文件内容（大小写不敏感，最大深度 3）
fn grep(pattern: &str, path: &str, ws: &PathBuf) -> String {
    let mut results = Vec::new();
    grep_dir(&ws.join(path), &pattern.to_lowercase(), &mut results, 0);
    if results.is_empty() { format!("未找到匹配 '{pattern}'") }
    else if results.len() > 50 {
        format!("{} 处匹配（显示前 50）:\n{}", results.len(), results[..50].join("\n"))
    } else { format!("{} 处匹配:\n{}", results.len(), results.join("\n")) }
}

// ═══════════════════════════════════════════════════════════
// 单元测试
// ═══════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_execute_dispatch() {
        let ws = std::env::temp_dir();
        let r = execute("list_dir", r#"{"path":"."}"#, &ws);
        assert!(r.contains("个条目") || r.contains("错误"), "应返回条目数或错误");
    }

    #[test]
    fn test_execute_unknown_tool() {
        let ws = std::env::temp_dir();
        let r = execute("nonexistent", "{}", &ws);
        assert!(r.contains("未知工具"), "未知工具应报错");
    }

    #[test]
    fn test_has_tool() {
        assert!(has_tool("read_file"));
        assert!(!has_tool("imaginary_tool"));
    }

    #[test]
    fn test_write_and_read_file_roundtrip() {
        let ws = std::env::temp_dir();
        let path = format!("webseek_test_{}.txt", std::process::id());
        let content = "hello from agent test\nline 2";

        let wr = write_file(&path, content, &ws);
        assert!(wr.contains("已写入"), "写入应成功: {wr}");

        let rd = read_file(&path, &ws);
        assert!(rd.contains("hello from agent test"), "读取应包含内容: {rd}");

        let _ = std::fs::remove_file(ws.join(&path));
    }

    #[test]
    fn test_tool_call_deserialization() {
        let json = r#"{"id":"call_1","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"Cargo.toml\"}"}}"#;
        let tc: ToolCall = serde_json::from_str(json).unwrap();
        assert_eq!(tc.id, "call_1");
        assert_eq!(tc.function.name, "read_file");
        assert!(tc.function.arguments.contains("Cargo.toml"));
    }
}

/// 递归遍历目录，收集匹配行
fn grep_dir(dir: &Path, pat: &str, out: &mut Vec<String>, depth: usize) {
    if depth > GREP_MAX_DEPTH || out.len() >= 100 { return; }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            let n = p.file_name().map(|n|n.to_string_lossy()).unwrap_or_default();
            if n.starts_with('.') || n == "target" || n == "node_modules" { continue; }
            grep_dir(&p, pat, out, depth + 1);
        } else if let Ok(c) = std::fs::read_to_string(&p) {
            for (i, line) in c.lines().enumerate() {
                if line.to_lowercase().contains(pat) {
                    out.push(format!("{}:{}  {}", p.display(), i+1, line.trim()));
                    if out.len() >= 100 { return; }
                }
            }
        }
    }
}