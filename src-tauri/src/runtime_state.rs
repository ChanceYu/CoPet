use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PetStateId {
    Idle,
    RunningRight,
    RunningLeft,
    Waving,
    Jumping,
    Failed,
    Waiting,
    Running,
    Review,
    Thinking,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeEvent {
    pub agent: String,
    pub kind: String,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default, alias = "tool_input")]
    pub tool_input: Option<Value>,
    #[serde(default, alias = "session_id")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub timestamp: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DerivedPetState {
    pub state: PetStateId,
    pub since_ms: u64,
    pub idle_after_ms: Option<u64>,
}

impl DerivedPetState {
    pub fn idle() -> Self {
        Self {
            state: PetStateId::Idle,
            since_ms: 0,
            idle_after_ms: None,
        }
    }
}

const MIN_DWELL_MS: u64 = 200;
const MIN_PROMPT_JUMP_MS: u64 = 600;
const TEMP_STATE_IDLE_AFTER_MS: u64 = 1_500;
/// Watchdog fallback timeout for span-based active states (`Thinking`, `Waiting`,
/// `Running`, `Review`). Normal completion transitions immediately via paired
/// `tool.after`, `tool.failure`, `turn.interrupt`, or `session.stop` events;
/// this 3-minute ceiling keeps long builds/tests/deep-thinking turns visually
/// active while still recovering if an agent process crashes mid-step.
pub const ACTIVE_SPAN_WATCHDOG_MS: u64 = 180_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolCategory {
    Read,
    Edit,
    Write,
    Shell,
    Grep,
    Glob,
    WebFetch,
    Subagent,
    AskUser,
    Mcp,
    Other,
}

pub fn classify_tool(tool_name: &str) -> ToolCategory {
    let lowered = tool_name.trim().to_ascii_lowercase();
    match lowered.as_str() {
        "read" | "read_file" | "view" | "view_file" | "view_image" | "read_resource"
        | "fetchmcpresource" | "readlints" | "read_lints" | "notebookread" | "notebook_read" => {
            ToolCategory::Read
        }
        "edit"
        | "edit_file"
        | "delete"
        | "delete_file"
        | "search_replace"
        | "strreplace"
        | "str_replace"
        | "hashline_edit"
        | "multiedit"
        | "multi_edit"
        | "apply_patch"
        | "editnotebook"
        | "notebookedit"
        | "notebook_edit"
        | "replace_file_content"
        | "multi_replace_file_content" => ToolCategory::Edit,
        "write" | "write_file" | "create" | "create_file" | "write_to_file" => ToolCategory::Write,
        "bash"
        | "shell"
        | "powershell"
        | "run_command"
        | "run_terminal_cmd"
        | "run_terminal_command"
        | "exec_command"
        | "awaitshell"
        | "writeshellstdin"
        | "get_command_or_subagent_output"
        | "monitor" => ToolCategory::Shell,
        "grep" | "grep_search" | "ripgrep" | "search" | "codebase_search" => ToolCategory::Grep,
        "glob" | "glob_file_search" | "list" | "list_dir" | "listdir" | "ls" | "find"
        | "find_by_name" | "list_resources" | "listmcpresources" | "file_search"
        | "tool_search" | "toolsearch" => ToolCategory::Glob,
        "web_fetch" | "webfetch" | "fetch" | "websearch" | "web_search" | "search_web"
        | "read_url_content" => ToolCategory::WebFetch,
        "task"
        | "agent"
        | "invoke_subagent"
        | "define_subagent"
        | "manage_subagents"
        | "send_message"
        | "spawn_agent"
        | "spawn_subagent"
        | "sendsubagentmessage"
        | "send_subagent_message"
        | "send_input"
        | "wait"
        | "run_workflow"
        | "swarm" => ToolCategory::Subagent,
        "ask_question"
        | "askquestion"
        | "cursor/ask_question"
        | "askuserquestion"
        | "ask_user_question"
        | "ask_followup_question"
        | "ask_user"
        | "request_user_input" => ToolCategory::AskUser,
        "call_mcp_tool" | "callmcptool" | "getmcptools" => ToolCategory::Mcp,
        _ if lowered.starts_with("mcp__") || lowered.starts_with("mcp_") => ToolCategory::Mcp,
        _ => ToolCategory::Other,
    }
}

impl PetStateId {
    fn automatic_idle_delay_ms(self) -> Option<u64> {
        match self {
            Self::Idle => None,
            Self::Thinking | Self::Waiting | Self::Running | Self::Review => {
                Some(ACTIVE_SPAN_WATCHDOG_MS)
            }
            Self::RunningRight
            | Self::RunningLeft
            | Self::Waving
            | Self::Jumping
            | Self::Failed => Some(TEMP_STATE_IDLE_AFTER_MS),
        }
    }
}

pub struct EventStateEngine {
    current: DerivedPetState,
    pending_thinking_at_ms: Option<(u64, u64)>,
}

impl EventStateEngine {
    pub fn new() -> Self {
        Self {
            current: DerivedPetState {
                state: PetStateId::Idle,
                since_ms: 0,
                idle_after_ms: None,
            },
            pending_thinking_at_ms: None,
        }
    }

    pub fn current(&self) -> DerivedPetState {
        self.current.clone()
    }

    pub fn next_deadline_ms(&self) -> Option<u64> {
        match (
            self.pending_thinking_at_ms.map(|(switch_at, _)| switch_at),
            self.current.idle_after_ms,
        ) {
            (Some(left), Some(right)) => Some(left.min(right)),
            (Some(left), None) => Some(left),
            (None, Some(right)) => Some(right),
            (None, None) => None,
        }
    }

    pub fn apply_event(&mut self, event: RuntimeEvent, now_ms: u64) -> DerivedPetState {
        if event.kind == "turn.interrupt" {
            self.pending_thinking_at_ms = None;
            return self.set_state(PetStateId::Idle, now_ms, None);
        }

        let Some(next) = map_event_to_state(&event) else {
            return self.current();
        };
        if next == PetStateId::Idle {
            self.pending_thinking_at_ms = None;
            return self.request_idle(now_ms);
        }

        if next == PetStateId::Thinking && self.current.state == PetStateId::Jumping {
            let jump_until = self.current.since_ms.saturating_add(MIN_PROMPT_JUMP_MS);
            if now_ms < jump_until {
                let thinking_idle_after = now_ms.saturating_add(ACTIVE_SPAN_WATCHDOG_MS);
                self.pending_thinking_at_ms = Some((jump_until, thinking_idle_after));
                return self.current();
            }
        }

        self.pending_thinking_at_ms = None;
        let idle_after_ms = next
            .automatic_idle_delay_ms()
            .map(|delay_ms| now_ms.saturating_add(delay_ms));
        self.set_state(next, now_ms, idle_after_ms)
    }

    pub fn advance_time(&mut self, now_ms: u64) -> DerivedPetState {
        if let Some((switch_at_ms, thinking_idle_after_ms)) = self.pending_thinking_at_ms {
            if now_ms >= switch_at_ms {
                self.pending_thinking_at_ms = None;
                return self.set_state(PetStateId::Thinking, now_ms, Some(thinking_idle_after_ms));
            }
        }

        if self
            .current
            .idle_after_ms
            .is_some_and(|idle_after| now_ms >= idle_after)
        {
            self.pending_thinking_at_ms = None;
            self.set_state(PetStateId::Idle, now_ms, None);
        }

        self.current()
    }

    fn request_idle(&mut self, now_ms: u64) -> DerivedPetState {
        if self.current.state == PetStateId::Idle {
            return self.current();
        }

        if !matches!(
            self.current.state,
            PetStateId::Running | PetStateId::Review | PetStateId::Thinking
        ) {
            return self.set_state(PetStateId::Idle, now_ms, None);
        }

        let minimum_until = self.current.since_ms + MIN_DWELL_MS;
        if now_ms < minimum_until {
            self.current.idle_after_ms = Some(minimum_until);
            return self.current();
        }

        self.set_state(PetStateId::Idle, now_ms, None)
    }

    fn set_state(
        &mut self,
        state: PetStateId,
        now_ms: u64,
        idle_after_ms: Option<u64>,
    ) -> DerivedPetState {
        if self.current.state == state {
            self.current.idle_after_ms = idle_after_ms;
            return self.current();
        }

        self.current = DerivedPetState {
            state,
            since_ms: now_ms,
            idle_after_ms,
        };
        self.current()
    }
}

impl Default for EventStateEngine {
    fn default() -> Self {
        Self::new()
    }
}

pub fn normalize_runtime_event(mut event: RuntimeEvent) -> RuntimeEvent {
    if let Some(agent) = canonical_agent_id(&event.agent) {
        event.agent = agent.to_string();
    }
    if let Some(kind) = canonical_event_kind(&event.kind) {
        event.kind = kind.to_string();
    }
    event
}

pub fn canonical_agent_id(agent: &str) -> Option<&'static str> {
    match agent.trim().to_ascii_lowercase().as_str() {
        "claude" | "claude_code" | "claudecode" => Some("claude-code"),
        "grok-build" | "grok_build" | "grokbuild" => Some("grok"),
        "cursor-agent" | "cursor_agent" | "cursoragent" => Some("cursor"),
        "open-code" | "open_code" => Some("opencode"),
        "pi-agent" | "pi_agent" | "piagent" => Some("pi"),
        _ => None,
    }
}

pub fn canonical_event_kind(kind: &str) -> Option<&'static str> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "user.prompt"
        | "userpromptsubmit"
        | "userpromptsubmitted"
        | "beforesubmitprompt"
        | "before_agent_start"
        | "tui.prompt.append" => Some("user.prompt"),
        "thinking" | "premodelrequest" | "pre_model_request" | "posttoolbatch"
        | "post_tool_batch" => Some("thinking"),
        "tool.before" | "pretooluse" | "pre_tool_use" | "tool.execute.before" | "tool_call" => {
            Some("tool.before")
        }
        "tool.after" | "posttooluse" | "post_tool_use" | "tool.execute.after" | "tool_result" => {
            Some("tool.after")
        }
        "tool.failure" | "posttoolusefailure" | "post_tool_use_failure" => Some("tool.failure"),
        "permission.waiting" | "session.waiting" | "permissionrequest" | "permission_request"
        | "notification" | "elicitation" | "permission.asked" => Some("permission.waiting"),
        "session.stop" | "session.end" | "stop" | "agentstop" | "sessionend" | "session_end"
        | "session.idle" | "agent_end" | "session_shutdown" => Some("session.stop"),
        "turn.interrupt" | "interrupt" | "stopcancelled" | "stop_cancelled" => {
            Some("turn.interrupt")
        }
        "session.error" | "stopfailure" | "stop_failure" | "erroroccurred" => Some("session.error"),
        _ => None,
    }
}

pub fn agent_display_name(agent: &str) -> &str {
    match agent {
        "antigravity" => "Antigravity",
        "codex" => "Codex",
        "claude-code" => "Claude Code",
        "copilot" => "Copilot CLI",
        "cursor" => "Cursor",
        "grok" => "Grok Build",
        "opencode" => "OpenCode",
        "pi" => "Pi",
        _ => agent,
    }
}

fn is_test_command(tool_input: Option<&Value>) -> bool {
    let Some(command) = tool_input
        .and_then(|input| input.get("command"))
        .and_then(Value::as_str)
    else {
        return false;
    };

    let lowered = command.to_ascii_lowercase();
    const TEST_NEEDLES: &[&str] = &[
        "cargo test",
        "cargo nextest",
        "pnpm test",
        "npm test",
        "yarn test",
        "pytest",
        "go test",
        "jest",
        "vitest",
        "playwright test",
        "mocha",
        "rspec",
        "phpunit",
        "dotnet test",
        "gradle test",
        "mvn test",
    ];
    TEST_NEEDLES.iter().any(|needle| lowered.contains(needle))
}

fn map_event_to_state(event: &RuntimeEvent) -> Option<PetStateId> {
    match event.kind.as_str() {
        "user.prompt" => Some(PetStateId::Jumping),
        "tool.before" => {
            let category = event.tool.as_deref().map(classify_tool);
            match category {
                Some(ToolCategory::AskUser) => Some(PetStateId::Waiting),
                Some(
                    ToolCategory::Read
                    | ToolCategory::Grep
                    | ToolCategory::Glob
                    | ToolCategory::WebFetch,
                ) => Some(PetStateId::Review),
                Some(ToolCategory::Shell) if is_test_command(event.tool_input.as_ref()) => {
                    Some(PetStateId::Review)
                }
                _ if is_test_command(event.tool_input.as_ref()) => Some(PetStateId::Review),
                _ => Some(PetStateId::Running),
            }
        }
        "tool.after" => Some(PetStateId::Idle),
        "tool.failure" => Some(PetStateId::Failed),
        "permission.waiting" | "session.waiting" => Some(PetStateId::Waiting),
        "session.stop" | "session.end" => Some(PetStateId::Waving),
        "turn.interrupt" => Some(PetStateId::Idle),
        "session.error" => Some(PetStateId::Failed),
        "thinking" => Some(PetStateId::Thinking),
        _ => None,
    }
}

pub struct TokenBucket {
    sustained_per_second: f64,
    burst: f64,
    tokens: f64,
    last_refill_ms: u64,
}

impl TokenBucket {
    pub fn new(sustained_per_second: u32, burst: u32) -> Self {
        let burst = burst as f64;
        Self {
            sustained_per_second: sustained_per_second as f64,
            burst,
            tokens: burst,
            last_refill_ms: 0,
        }
    }

    pub fn allow(&mut self, now_ms: u64) -> bool {
        self.refill(now_ms);
        if self.tokens < 1.0 {
            return false;
        }

        self.tokens -= 1.0;
        true
    }

    fn refill(&mut self, now_ms: u64) {
        if now_ms <= self.last_refill_ms {
            return;
        }

        let elapsed_ms = now_ms - self.last_refill_ms;
        let refill = (elapsed_ms as f64 / 1_000.0) * self.sustained_per_second;
        self.tokens = (self.tokens + refill).min(self.burst);
        self.last_refill_ms = now_ms;
    }
}

pub struct BoundedEventQueue {
    events: VecDeque<RuntimeEvent>,
    capacity: usize,
}

impl BoundedEventQueue {
    pub fn new(capacity: usize) -> Self {
        Self {
            events: VecDeque::new(),
            capacity,
        }
    }

    pub fn push(&mut self, event: RuntimeEvent) {
        if self.capacity == 0 {
            return;
        }

        while self.events.len() >= self.capacity {
            self.events.pop_front();
        }

        self.events.push_back(event);
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn pop_front(&mut self) -> Option<RuntimeEvent> {
        self.events.pop_front()
    }
}

const USER_PROMPT_CONTAINER_TAGS: &[&str] =
    &["user_request", "user-request", "user_query", "user-query"];

const STRIP_BLOCK_TAGS: &[&str] = &[
    "t3_code_instructions",
    "t3_code_orchestration_instructions",
    "runtime_info",
    "pull_request_linking",
    "workspace_folders",
    "composer_selection",
    "composer_before",
    "composer_after",
    "additional_metadata",
    "system_message",
    "context_summary",
    "system-reminder",
    "system_reminder",
    "system_instruction",
    "system_instructions",
    "environment_context",
    "permissions instructions",
    "permissions_instructions",
    "collaboration_mode",
    "timestamp",
    "current_datetime",
    "attached_files",
    "cursor_rules",
    "open_and_recently_viewed_files",
    "git_status",
    "linter_errors",
    "ide_opened_file",
    "ide_selection",
];

/// Strips IDE / orchestrator XML instruction wrappers (such as T3 Code's
/// `<t3_code_instructions>`, `<runtime_info>`, `<pull_request_linking>`, Cursor/Grok's
/// `<timestamp>` + `<user_query>`, or Claude/Codex's `<system-reminder>` and
/// `<environment_context>`) and extracts the human-authored prompt subject.
pub fn sanitize_prompt_subject(raw: &str) -> Option<String> {
    let mut current = strip_known_harness_blocks(raw);
    for _ in 0..4 {
        let Some(inner) = extract_outer_user_prompt_container(&current) else {
            break;
        };
        current = strip_known_harness_blocks(inner);
    }

    let after_handoff = strip_t3_context_handoff_prefix(&current);
    let collapsed = after_handoff
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

fn strip_t3_context_handoff_prefix(input: &str) -> &str {
    let trimmed = input.trim_start();
    if !trimmed.starts_with("Context handoff (")
        && !trimmed.starts_with("Provider context handoff.")
    {
        return input;
    }

    for marker in ["\nUser message:\n", "\r\nUser message:\r\n"] {
        if let Some(idx) = trimmed.rfind(marker) {
            return &trimmed[idx + marker.len()..];
        }
    }
    input
}

fn strip_known_harness_blocks(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;

    while pos < bytes.len() {
        if bytes[pos] == b'<' {
            if let Some((dyn_tag, open_end)) = match_dynamic_harness_tag(input, pos) {
                if let Some((_close_start, close_end)) = find_close_tag(bytes, open_end, dyn_tag) {
                    out.push(' ');
                    pos = close_end;
                    continue;
                }
                return out;
            }

            let mut matched_strip = false;
            for tag in STRIP_BLOCK_TAGS {
                if let Some(open_end) = match_open_tag(bytes, pos, tag) {
                    if let Some((_close_start, close_end)) = find_close_tag(bytes, open_end, tag) {
                        out.push(' ');
                        pos = close_end;
                        matched_strip = true;
                        break;
                    }
                    // Unclosed harness block (e.g. upstream truncated a large
                    // `<t3_code_instructions>` header): discard to EOF rather than
                    // leaking system instructions into the pet bubble.
                    return out;
                }
                if let Some(close_end) = match_close_tag(bytes, pos, tag) {
                    out.push(' ');
                    pos = close_end;
                    matched_strip = true;
                    break;
                }
            }
            if matched_strip {
                continue;
            }
        }

        let Some(ch) = input[pos..].chars().next() else {
            break;
        };
        out.push(ch);
        pos += ch.len_utf8();
    }

    out
}

fn extract_outer_user_prompt_container(input: &str) -> Option<&str> {
    let bytes = input.as_bytes();
    let mut blocks: Vec<&str> = Vec::new();
    let mut active_tag: Option<&str> = None;
    let mut depth: usize = 0;
    let mut inner_start: usize = 0;
    let mut pos: usize = 0;

    while pos < bytes.len() {
        if bytes[pos] == b'<' {
            if let Some(tag) = active_tag {
                if let Some(close_end) = match_close_tag(bytes, pos, tag) {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        blocks.push(&input[inner_start..pos]);
                        active_tag = None;
                    }
                    pos = close_end;
                    continue;
                }
                if is_at_line_start(bytes, pos) {
                    if let Some(open_end) = match_open_tag(bytes, pos, tag) {
                        depth += 1;
                        pos = open_end;
                        continue;
                    }
                }
            } else if is_at_line_start(bytes, pos) {
                if let Some((tag, open_end)) = match_any_container_open_tag(bytes, pos) {
                    active_tag = Some(tag);
                    depth = 1;
                    inner_start = open_end;
                    pos = open_end;
                    continue;
                }
            }
        }
        pos += 1;
    }

    if let Some(last_block) = blocks.last().copied() {
        return Some(last_block);
    }
    if depth > 0 && inner_start <= input.len() {
        return Some(&input[inner_start..]);
    }

    // Fallback if a wrapper `<user_request>...</user_request>` was placed inline
    // without a preceding newline (e.g. immediately after another tag).
    for tag in USER_PROMPT_CONTAINER_TAGS {
        let mut search_from = 0;
        while search_from < bytes.len() {
            let Some(rel_lt) = bytes[search_from..].iter().position(|&b| b == b'<') else {
                break;
            };
            let idx = search_from + rel_lt;
            if let Some(open_end) = match_open_tag(bytes, idx, tag) {
                if let Some((close_start, _close_end)) = find_close_tag(bytes, open_end, tag) {
                    return Some(&input[open_end..close_start]);
                }
            }
            search_from = idx + 1;
        }
    }

    None
}

fn match_any_container_open_tag<'a>(bytes: &[u8], pos: usize) -> Option<(&'static str, usize)> {
    for tag in USER_PROMPT_CONTAINER_TAGS {
        if let Some(open_end) = match_open_tag(bytes, pos, tag) {
            return Some((*tag, open_end));
        }
    }
    None
}

fn is_at_line_start(bytes: &[u8], pos: usize) -> bool {
    let mut idx = pos;
    while idx > 0 {
        let prev = bytes[idx - 1];
        if prev == b'\n' || prev == b'\r' {
            return true;
        }
        if prev != b' ' && prev != b'\t' {
            return false;
        }
        idx -= 1;
    }
    true
}

fn match_open_tag(bytes: &[u8], pos: usize, tag: &str) -> Option<usize> {
    if bytes.get(pos) != Some(&b'<') {
        return None;
    }
    let name_start = pos + 1;
    let name_end = name_start.checked_add(tag.len())?;
    if !bytes
        .get(name_start..name_end)?
        .eq_ignore_ascii_case(tag.as_bytes())
    {
        return None;
    }
    let next = *bytes.get(name_end)?;
    if next != b'>' && !next.is_ascii_whitespace() {
        return None;
    }
    let rel_gt = bytes[name_end..].iter().position(|&b| b == b'>')?;
    Some(name_end + rel_gt + 1)
}

fn match_close_tag(bytes: &[u8], pos: usize, tag: &str) -> Option<usize> {
    if bytes.get(pos..pos.checked_add(2)?) != Some(b"</") {
        return None;
    }
    let name_start = pos + 2;
    let name_end = name_start.checked_add(tag.len())?;
    if !bytes
        .get(name_start..name_end)?
        .eq_ignore_ascii_case(tag.as_bytes())
    {
        return None;
    }
    let mut idx = name_end;
    while bytes.get(idx).is_some_and(u8::is_ascii_whitespace) {
        idx += 1;
    }
    if bytes.get(idx) == Some(&b'>') {
        Some(idx + 1)
    } else {
        None
    }
}

fn find_close_tag(bytes: &[u8], from: usize, tag: &str) -> Option<(usize, usize)> {
    let mut idx = from;
    while idx < bytes.len() {
        if bytes[idx] == b'<' {
            if let Some(end) = match_close_tag(bytes, idx, tag) {
                return Some((idx, end));
            }
        }
        idx += 1;
    }
    None
}

fn match_dynamic_harness_tag(input: &str, pos: usize) -> Option<(&str, usize)> {
    let bytes = input.as_bytes();
    if bytes.get(pos) != Some(&b'<') {
        return None;
    }
    let name_start = pos + 1;
    let rest = bytes.get(name_start..)?;
    if rest.len() <= 8 || !rest[..8].eq_ignore_ascii_case(b"t3_code_") {
        return None;
    }
    let mut name_len = 8;
    while name_len < rest.len()
        && (rest[name_len].is_ascii_alphanumeric() || matches!(rest[name_len], b'_' | b'-'))
    {
        name_len += 1;
    }
    let name_end = name_start + name_len;
    let next = *bytes.get(name_end)?;
    if next != b'>' && !next.is_ascii_whitespace() {
        return None;
    }
    let rel_gt = bytes[name_end..].iter().position(|&b| b == b'>')?;
    Some((&input[name_start..name_end], name_end + rel_gt + 1))
}
