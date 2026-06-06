//! Agent 技能系统 — 可插拔的技能卡片。
//!
//! 借鉴 mattpocock-skills 的分桶知识管理思想：每个 Skill 封装了
//! 特定领域的 system prompt 片段、推荐的模型和工具子集。
//!
//! 技能列表：
//! - coding:     通用编程助手（全工具 + 标准 prompt）
//! - file-ops:   文件操作（只读工具，无 exec_shell）
//! - shell-safe: 受限 Shell（白名单命令，无 write_file）

use serde::Serialize;

// ── Skill 定义 ────────────────────────────────────────────

/// 可插拔的技能定义
#[derive(Debug, Clone, Serialize)]
pub struct Skill {
    /// 技能唯一标识
    pub id: &'static str,
    /// 显示名称
    pub name: &'static str,
    /// 简短描述
    pub description: &'static str,
    /// 注入 system prompt 的领域提示
    pub prompt_snippet: &'static str,
    /// 允许使用的工具列表（None = 全部）
    pub allowed_tools: Option<&'static [&'static str]>,
}

impl Skill {
    pub const fn new(
        id: &'static str, name: &'static str, description: &'static str,
        prompt_snippet: &'static str, allowed_tools: Option<&'static [&'static str]>,
    ) -> Self {
        Self { id, name, description, prompt_snippet, allowed_tools }
    }
}

// ── 内置技能注册表 ────────────────────────────────────────

/// 通用编程助手（默认）
pub const SKILL_CODING: Skill = Skill::new(
    "coding", "通用编程", "全部工具可用，标准编程助手行为",
    "你是编程助手。用工具完成任务。收到工具结果后分析并继续。回答简洁。",
    None, // 全部工具
);

/// 文件操作（只读 + 搜索，无 shell 无写入）
pub const SKILL_FILE_OPS: Skill = Skill::new(
    "file-ops", "文件浏览", "只读模式：仅浏览文件、搜索代码、列出目录",
    "你是文件浏览助手。你只能读取和搜索文件，不能修改或执行命令。\
     分析代码结构、解释逻辑、查找模式。回答时引用文件路径和行号。",
    Some(&["read_file", "list_dir", "grep_files"]),
);

/// 受限 Shell（允许执行但禁止写入文件）
pub const SKILL_SHELL_SAFE: Skill = Skill::new(
    "shell-safe", "安全 Shell", "可执行命令和读取文件，但不能写入",
    "你是 Shell 助手。你可以执行命令（git, cargo, npm, python 等）和读取文件，\
     但不能修改任何文件。主要用于构建、测试、诊断。回答时引用命令输出。",
    Some(&["read_file", "list_dir", "exec_shell", "grep_files"]),
);

/// 所有内置技能
pub const BUILTIN_SKILLS: &[Skill] = &[SKILL_CODING, SKILL_FILE_OPS, SKILL_SHELL_SAFE];

// ── Skill 工具函数 ────────────────────────────────────────

/// 根据 ID 查找技能
pub fn find_skill(id: &str) -> Option<&'static Skill> {
    BUILTIN_SKILLS.iter().find(|s| s.id == id)
}

/// 返回所有技能 ID 列表
pub fn skill_ids() -> Vec<&'static str> {
    BUILTIN_SKILLS.iter().map(|s| s.id).collect()
}

/// 构建带技能的完整 system prompt
pub fn build_system_prompt(skill: &Skill, workspace: &str) -> String {
    let tool_hint = match skill.allowed_tools {
        Some(tools) => format!("可用工具: {}。", tools.join(", ")),
        None => "工具: read_file, write_file, list_dir, exec_shell, grep_files。".into(),
    };
    format!(
        "{prompt}\n工作区: '{ws}'。{tool_hint}",
        prompt = skill.prompt_snippet,
        ws = workspace,
        tool_hint = tool_hint,
    )
}
