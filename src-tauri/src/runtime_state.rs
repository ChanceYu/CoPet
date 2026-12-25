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
