use std::{
    env, fs,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::{json, Map, Value};

use crate::runtime_state::{sanitize_prompt_subject, RuntimeEvent};

const MAX_STDIN_BYTES: usize = 256 * 1024;
const MAX_PROMPT_SUBJECT_CHARS: usize = 240;
const EVENTS_PATH: &str = "/v1/events";
const LOOPBACK_TIMEOUT: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Default)]
pub struct HookEnvContext {
    pub grok_hook_event: Option<String>,
    pub grok_session_id: Option<String>,
    pub is_t3code_host: bool,
    pub is_cursor_hook_env: bool,
}

impl HookEnvContext {
    pub fn from_env() -> Self {
        let mut is_t3code_host = false;
        let mut is_cursor_hook_env = false;

        for (key, value) in env::vars_os() {
            if value.is_empty() {
                continue;
            }
            let Some(key_str) = key.to_str() else {
                continue;
            };
            if key_str.starts_with("T3CODE_")
                || key_str.starts_with("T3_ACP_")
                || (key_str == "__CFBundleIdentifier"
                    && value
                        .to_str()
                        .is_some_and(|bundle| bundle.starts_with("com.t3tools.t3code")))
            {
                is_t3code_host = true;
            }
            if matches!(key_str, "CURSOR_VERSION" | "CURSOR_PROJECT_DIR") {
                is_cursor_hook_env = true;
            }
        }

        Self {
            grok_hook_event: env::var("GROK_HOOK_EVENT")
                .ok()
                .filter(|value| !value.is_empty()),
            grok_session_id: env::var("GROK_SESSION_ID")
                .ok()
                .filter(|value| !value.is_empty()),
            is_t3code_host,
            is_cursor_hook_env,
        }
    }

    fn is_grok_host(&self) -> bool {
        self.grok_hook_event.is_some() || self.grok_session_id.is_some()
    }

    fn is_t3code_cursor_sdk_host(&self) -> bool {
        self.is_t3code_host && self.is_cursor_hook_env
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookEvaluation {
    pub event: Option<RuntimeEvent>,
    pub stdout: &'static str,
}

pub fn default_stdout_for(agent: &str, cli_event: &str) -> &'static str {
    match agent {
        "antigravity"
            if matches!(
                cli_event,
                "PreToolUse" | "Stop" | "tool.before" | "session.stop"
            ) =>
        {
            r#"{"decision":"allow"}"#
        }
        "grok" if matches!(cli_event, "PreToolUse" | "pre_tool_use" | "tool.before") => {
            r#"{"decision":"allow"}"#
        }
        "cursor" | "grok-t3" if matches!(cli_event, "beforeSubmitPrompt" | "user.prompt") => {
            r#"{"continue":true}"#
        }
        _ => "{}",
    }
}

pub fn try_run_cli_from_env() -> bool {
    let mut args = env::args();
    let _program = args.next();
    let Some(subcommand) = args.next() else {
        return false;
    };
    if subcommand != "hook" {
        return false;
    }

    let agent = args.next().unwrap_or_else(|| "unknown".to_string());
    let cli_event = args.next().unwrap_or_else(|| "unknown".to_string());

    let mut stdin_bytes = Vec::with_capacity(4096);
    let _ = io::stdin()
        .take((MAX_STDIN_BYTES + 1) as u64)
        .read_to_end(&mut stdin_bytes);

    let runtime_dir = resolve_runtime_dir();
    let env_ctx = HookEnvContext::from_env();
    let stdout = execute_hook(
        &agent,
        &cli_event,
        &stdin_bytes,
        runtime_dir.as_deref(),
        &env_ctx,
    );

    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{stdout}");
    let _ = out.flush();
    true
}

pub fn execute_hook(
    agent: &str,
    cli_event: &str,
    stdin_bytes: &[u8],
    runtime_dir: Option<&Path>,
    env_ctx: &HookEnvContext,
) -> &'static str {
    let evaluation = evaluate_hook(agent, cli_event, stdin_bytes, env_ctx);
    if let (Some(event), Some(dir)) = (evaluation.event.as_ref(), runtime_dir) {
        let _ = post_runtime_event(dir, event);
    }
    evaluation.stdout
}

pub fn evaluate_hook(
    agent: &str,
    cli_event: &str,
    stdin_bytes: &[u8],
    env_ctx: &HookEnvContext,
) -> HookEvaluation {
    let stdout = default_stdout_for(agent, cli_event);
    if stdin_bytes.len() > MAX_STDIN_BYTES {
        return HookEvaluation {
            event: None,
            stdout,
        };
    }

    let trimmed = trim_ascii_whitespace(stdin_bytes);
    let parsed = if trimmed.is_empty() {
        Value::Object(Map::new())
    } else {
        match serde_json::from_slice::<Value>(trimmed) {
            Ok(Value::Object(map)) => Value::Object(map),
            _ => {
                return HookEvaluation {
                    event: None,
                    stdout,
                };
            }
        }
    };

    if should_skip_compat_invocation(agent, &parsed, env_ctx) {
        return HookEvaluation {
            event: None,
            stdout,
        };
    }

    let event = match agent {
        "antigravity" => evaluate_antigravity(cli_event, &parsed),
        "codex" => evaluate_codex(cli_event, &parsed),
        "claude-code" => evaluate_claude_code(cli_event, &parsed),
        "grok" => evaluate_grok(cli_event, &parsed, env_ctx),
        "cursor" => evaluate_cursor_like("cursor", cli_event, &parsed),
        "grok-t3" => evaluate_cursor_like("grok", cli_event, &parsed),
        "copilot" => evaluate_copilot(cli_event, &parsed),
        _ => evaluate_generic(agent, cli_event, &parsed),
    };

    HookEvaluation { event, stdout }
}

fn should_skip_compat_invocation(agent: &str, root: &Value, env_ctx: &HookEnvContext) -> bool {
    let is_grok_payload = root.get("grokVersion").is_some() || root.get("grok_version").is_some();
    match agent {
        "claude-code" => {
            root.get("cursor_version").is_some() || env_ctx.is_grok_host() || is_grok_payload
        }
        "cursor" => {
            env_ctx.is_grok_host() || is_grok_payload || env_ctx.is_t3code_cursor_sdk_host()
        }
        "grok-t3" => {
            env_ctx.is_grok_host() || is_grok_payload || !env_ctx.is_t3code_cursor_sdk_host()
        }
        _ => false,
    }
}

fn evaluate_antigravity(cli_event: &str, root: &Value) -> Option<RuntimeEvent> {
    let session_id = str_field(root, &["rootConversationId", "conversationId"]).map(str::to_string);
    match cli_event {
        "PreInvocation" => {
            let invocation_num = root
                .get("invocationNum")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            if invocation_num == 0 {
                let tool_input = prompt_subject_input(root, &["lastUserInput", "prompt"]);
                Some(build_event(
                    "antigravity",
                    "user.prompt",
                    None,
                    tool_input,
                    session_id,
                ))
            } else {
                Some(build_event(
                    "antigravity",
                    "thinking",
                    None,
                    None,
                    session_id,
                ))
            }
        }
        "PreToolUse" | "tool.before" => {
            let tool_call = root.get("toolCall");
            let tool = tool_call
                .and_then(|tc| str_field(tc, &["name"]))
                .or_else(|| str_field(root, &["tool_name", "toolName", "tool"]))
                .map(str::to_string);
            let args = tool_call
                .and_then(|tc| tc.get("args"))
                .or_else(|| root.get("tool_input"))
                .or_else(|| root.get("toolInput"));
            let tool_input = extract_tool_input(tool.as_deref(), args, None);
            Some(build_event(
                "antigravity",
                "tool.before",
                tool,
                tool_input,
                session_id,
            ))
        }
        "PostToolUse" | "tool.after" => {
            let tool_call = root.get("toolCall");
            let tool = tool_call
                .and_then(|tc| str_field(tc, &["name"]))
                .or_else(|| str_field(root, &["tool_name", "toolName", "tool"]))
                .map(str::to_string);
            let args = tool_call
                .and_then(|tc| tc.get("args"))
                .or_else(|| root.get("tool_input"))
                .or_else(|| root.get("toolInput"));
            let error = str_field(root, &["error"]);
            let kind = if error.is_some() {
                "tool.failure"
            } else {
                "tool.after"
            };
            let tool_input = extract_tool_input(tool.as_deref(), args, error);
            Some(build_event(
                "antigravity",
                kind,
                tool,
                tool_input,
                session_id,
            ))
        }
        "Stop" | "session.stop" => {
            let reason = str_field(root, &["terminationReason"]).unwrap_or("");
            let error = str_field(root, &["error"]);
            if reason == "ERROR" || error.is_some() {
                let tool_input = error.map(|err| json!({ "subject": err }));
                return Some(build_event(
                    "antigravity",
                    "session.error",
                    None,
                    tool_input,
                    session_id,
                ));
            }
            if reason == "USER_CANCELED" {
                return Some(build_event(
                    "antigravity",
                    "turn.interrupt",
                    None,
                    None,
                    session_id,
                ));
            }
            let fully_idle = root
                .get("fullyIdle")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            if !fully_idle {
                return None;
            }
            Some(build_event(
                "antigravity",
                "session.stop",
                None,
                None,
                session_id,
            ))
        }
        _ => None,
    }
}

fn evaluate_codex(cli_event: &str, root: &Value) -> Option<RuntimeEvent> {
    let session_id = str_field(root, &["session_id", "thread_id", "sessionId"]).map(str::to_string);
    match cli_event {
        "UserPromptSubmit" | "user.prompt" => {
            let tool_input = prompt_subject_input(root, &["prompt", "subject"]);
            Some(build_event(
                "codex",
                "user.prompt",
                None,
                tool_input,
                session_id,
            ))
        }
        "PreModelRequest" | "thinking" => {
            if matches!(
                str_field(root, &["kind"]),
                Some("foreground_compaction" | "background_compaction")
            ) {
                return None;
            }
            Some(build_event("codex", "thinking", None, None, session_id))
        }
        "PostModelRequest" => {
            if str_field(root, &["status"]) != Some("failed") {
                return None;
            }
            let tool_input = error_text(root.get("error")).map(|err| json!({ "subject": err }));
            Some(build_event(
                "codex",
                "session.error",
                None,
                tool_input,
                session_id,
            ))
        }
        "PreToolUse" | "tool.before" => {
            let tool = str_field(root, &["tool_name", "toolName", "tool"]).map(str::to_string);
            let args = root.get("tool_input").or_else(|| root.get("toolInput"));
            let tool_input = extract_tool_input(tool.as_deref(), args, None);
            Some(build_event(
                "codex",
                "tool.before",
                tool,
                tool_input,
                session_id,
            ))
        }
        "PermissionRequest" | "permission.waiting" => Some(build_event(
            "codex",
            "permission.waiting",
            None,
            None,
            session_id,
        )),
        "PostToolUse" | "tool.after" => {
            let tool = str_field(root, &["tool_name", "toolName", "tool"]).map(str::to_string);
            let args = root.get("tool_input").or_else(|| root.get("toolInput"));
            let tool_input = extract_tool_input(tool.as_deref(), args, None);
            Some(build_event(
                "codex",
                "tool.after",
                tool,
                tool_input,
                session_id,
            ))
        }
        "Stop" | "session.stop" => {
            Some(build_event("codex", "session.stop", None, None, session_id))
        }
        "Interrupt" | "turn.interrupt" => Some(build_event(
            "codex",
            "turn.interrupt",
            None,
            None,
            session_id,
        )),
        _ => None,
    }
}

fn evaluate_claude_code(cli_event: &str, root: &Value) -> Option<RuntimeEvent> {
    let session_id = str_field(root, &["session_id", "sessionId"]).map(str::to_string);
    match cli_event {
        "UserPromptSubmit" | "user.prompt" => {
            let tool_input = prompt_subject_input(root, &["prompt", "subject"]);
            Some(build_event(
                "claude-code",
                "user.prompt",
                None,
                tool_input,
                session_id,
            ))
        }
        "PreToolUse" | "tool.before" => {
            let tool = str_field(root, &["tool_name", "toolName", "tool"]).map(str::to_string);
            let args = root.get("tool_input").or_else(|| root.get("toolInput"));
            let tool_input = extract_tool_input(tool.as_deref(), args, None);
            Some(build_event(
                "claude-code",
                "tool.before",
                tool,
                tool_input,
                session_id,
            ))
        }
        "PermissionRequest" | "Notification" | "Elicitation" | "permission.waiting" => Some(
            build_event("claude-code", "permission.waiting", None, None, session_id),
        ),
        "PostToolUse" | "tool.after" => {
            let tool = str_field(root, &["tool_name", "toolName", "tool"]).map(str::to_string);
            let args = root.get("tool_input").or_else(|| root.get("toolInput"));
            let tool_input = extract_tool_input(tool.as_deref(), args, None);
            Some(build_event(
                "claude-code",
                "tool.after",
                tool,
                tool_input,
                session_id,
            ))
        }
        "PostToolUseFailure" | "tool.failure" => {
            let tool = str_field(root, &["tool_name", "toolName", "tool"]).map(str::to_string);
            let args = root.get("tool_input").or_else(|| root.get("toolInput"));
            let error = error_text(root.get("error"));
            let tool_input = extract_tool_input(tool.as_deref(), args, error.as_deref());
            Some(build_event(
                "claude-code",
                "tool.failure",
                tool,
                tool_input,
                session_id,
            ))
        }
        "PostToolBatch" | "thinking" => Some(build_event(
            "claude-code",
            "thinking",
            None,
            None,
            session_id,
        )),
        "Stop" | "session.stop" => Some(build_event(
            "claude-code",
            "session.stop",
            None,
            None,
            session_id,
        )),
        "StopFailure" | "session.error" => {
            let tool_input = error_text(root.get("error"))
                .or_else(|| str_field(root, &["error_type", "reason"]).map(str::to_string))
                .map(|err| json!({ "subject": err }));
            Some(build_event(
                "claude-code",
                "session.error",
                None,
                tool_input,
                session_id,
            ))
        }
        "Interrupt" | "turn.interrupt" => Some(build_event(
            "claude-code",
            "turn.interrupt",
            None,
            None,
            session_id,
        )),
        _ => None,
    }
}

fn evaluate_grok(cli_event: &str, root: &Value, env_ctx: &HookEnvContext) -> Option<RuntimeEvent> {
    let session_id = str_field(root, &["sessionId", "session_id"])
        .map(str::to_string)
        .or_else(|| env_ctx.grok_session_id.clone());
    match cli_event {
        "UserPromptSubmit" | "user_prompt_submit" | "user.prompt" => {
            let tool_input = prompt_subject_input(root, &["prompt", "subject"]);
            Some(build_event(
                "grok",
                "user.prompt",
                None,
                tool_input,
                session_id,
            ))
        }
        "PreToolUse" | "pre_tool_use" | "tool.before" => {
            let tool = str_field(root, &["toolName", "tool_name", "tool"]).map(str::to_string);
            let args = root.get("toolInput").or_else(|| root.get("tool_input"));
            let tool_input = extract_tool_input(tool.as_deref(), args, None);
            Some(build_event(
                "grok",
                "tool.before",
                tool,
                tool_input,
                session_id,
            ))
        }
        "PostToolUse" | "post_tool_use" | "tool.after" => {
            let tool = str_field(root, &["toolName", "tool_name", "tool"]).map(str::to_string);
            let args = root.get("toolInput").or_else(|| root.get("tool_input"));
            let tool_input = extract_tool_input(tool.as_deref(), args, None);
            Some(build_event(
                "grok",
                "tool.after",
                tool,
                tool_input,
                session_id,
            ))
        }
        "PostToolUseFailure" | "post_tool_use_failure" | "tool.failure" => {
            let tool = str_field(root, &["toolName", "tool_name", "tool"]).map(str::to_string);
            let args = root.get("toolInput").or_else(|| root.get("tool_input"));
            let error = error_text(root.get("error"));
            let tool_input = extract_tool_input(tool.as_deref(), args, error.as_deref());
            Some(build_event(
                "grok",
                "tool.failure",
                tool,
                tool_input,
                session_id,
            ))
        }
        "Notification" | "notification" | "permission.waiting" => Some(build_event(
            "grok",
            "permission.waiting",
            None,
            None,
            session_id,
        )),
        "Stop" | "stop" | "SessionEnd" | "session_end" | "session.stop" => {
            Some(build_event("grok", "session.stop", None, None, session_id))
        }
        "StopFailure" | "stop_failure" | "session.error" => {
            let tool_input = error_text(root.get("error"))
                .or_else(|| str_field(root, &["reason"]).map(str::to_string))
                .map(|err| json!({ "subject": err }));
            Some(build_event(
                "grok",
                "session.error",
                None,
                tool_input,
                session_id,
            ))
        }
        "StopCancelled" | "stop_cancelled" | "turn.interrupt" => Some(build_event(
            "grok",
            "turn.interrupt",
            None,
            None,
            session_id,
        )),
        _ => None,
    }
}

fn evaluate_cursor_like(target_agent: &str, cli_event: &str, root: &Value) -> Option<RuntimeEvent> {
    let session_id = str_field(
        root,
        &[
            "conversation_id",
            "session_id",
            "conversationId",
            "sessionId",
        ],
    )
    .map(str::to_string);
    match cli_event {
        "beforeSubmitPrompt" | "user.prompt" => {
            let tool_input = prompt_subject_input(root, &["prompt", "subject"]);
            Some(build_event(
                target_agent,
                "user.prompt",
                None,
                tool_input,
                session_id,
            ))
        }
        "preToolUse" | "tool.before" => {
            let tool = str_field(root, &["tool_name", "toolName", "tool"]).map(str::to_string);
            let args = root.get("tool_input").or_else(|| root.get("toolInput"));
            let tool_input = extract_tool_input(tool.as_deref(), args, None);
            Some(build_event(
                target_agent,
                "tool.before",
                tool,
                tool_input,
                session_id,
            ))
        }
        "postToolUse" | "tool.after" => {
            let tool = str_field(root, &["tool_name", "toolName", "tool"]).map(str::to_string);
            let args = root.get("tool_input").or_else(|| root.get("toolInput"));
            let tool_input = extract_tool_input(tool.as_deref(), args, None);
            Some(build_event(
                target_agent,
                "tool.after",
                tool,
                tool_input,
                session_id,
            ))
        }
        "postToolUseFailure" | "tool.failure" => {
            let tool = str_field(root, &["tool_name", "toolName", "tool"]).map(str::to_string);
            let args = root.get("tool_input").or_else(|| root.get("toolInput"));
            let error = error_text(root.get("error"))
                .or_else(|| str_field(root, &["failure_type"]).map(str::to_string));
            let tool_input = extract_tool_input(tool.as_deref(), args, error.as_deref());
            Some(build_event(
                target_agent,
                "tool.failure",
                tool,
                tool_input,
                session_id,
            ))
        }
        "stop" | "sessionEnd" | "session.stop" => Some(build_event(
            target_agent,
            "session.stop",
            None,
            None,
            session_id,
        )),
        _ => None,
    }
}

fn evaluate_copilot(cli_event: &str, root: &Value) -> Option<RuntimeEvent> {
    let session_id = str_field(root, &["sessionId", "session_id"]).map(str::to_string);
    match cli_event {
        "userPromptSubmitted" | "user.prompt" => {
            let tool_input = prompt_subject_input(root, &["prompt", "initialPrompt", "subject"]);
            Some(build_event(
                "copilot",
                "user.prompt",
                None,
                tool_input,
                session_id,
            ))
        }
        "preToolUse" | "tool.before" => {
            let tool = str_field(root, &["toolName", "tool_name", "tool"]).map(str::to_string);
            let parsed_args = parse_copilot_tool_args(root);
            let tool_input = extract_tool_input(tool.as_deref(), parsed_args.as_ref(), None);
            Some(build_event(
                "copilot",
                "tool.before",
                tool,
                tool_input,
                session_id,
            ))
        }
        "postToolUse" | "tool.after" => {
            let tool = str_field(root, &["toolName", "tool_name", "tool"]).map(str::to_string);
            let parsed_args = parse_copilot_tool_args(root);
            let tool_input = extract_tool_input(tool.as_deref(), parsed_args.as_ref(), None);
            Some(build_event(
                "copilot",
                "tool.after",
                tool,
                tool_input,
                session_id,
            ))
        }
        "agentStop" | "sessionEnd" | "session.stop" => Some(build_event(
            "copilot",
            "session.stop",
            None,
            None,
            session_id,
        )),
        "errorOccurred" | "session.error" => {
            let error = error_text(root.get("error"));
            let kind = if str_field(root, &["errorContext"]) == Some("tool_execution") {
                "tool.failure"
            } else {
                "session.error"
            };
            let tool_input = error.map(|err| json!({ "subject": err }));
            Some(build_event("copilot", kind, None, tool_input, session_id))
        }
        _ => None,
    }
}

fn evaluate_generic(agent: &str, cli_event: &str, root: &Value) -> Option<RuntimeEvent> {
    let session_id =
        str_field(root, &["session_id", "sessionId", "conversationId"]).map(str::to_string);
    let tool = str_field(root, &["tool_name", "toolName", "tool"]).map(str::to_string);
    let args = root.get("tool_input").or_else(|| root.get("toolInput"));
    let tool_input = extract_tool_input(tool.as_deref(), args, None);
    Some(build_event(agent, cli_event, tool, tool_input, session_id))
}

fn parse_copilot_tool_args(root: &Value) -> Option<Value> {
    let raw = root
        .get("toolArgs")
        .or_else(|| root.get("tool_input"))
        .or_else(|| root.get("toolInput"))?;
    match raw {
        Value::Object(_) => Some(raw.clone()),
        Value::String(encoded) => serde_json::from_str::<Value>(encoded)
            .ok()
            .filter(Value::is_object),
        _ => None,
    }
}

fn extract_tool_input(
    tool_name: Option<&str>,
    args: Option<&Value>,
    error: Option<&str>,
) -> Option<Value> {
    let mut normalized = Map::new();

    if let Some(args_obj) = args.filter(|value| value.is_object()) {
        if let Some(file_path) = str_field(
            args_obj,
            &[
                "Path",
                "file_path",
                "filePath",
                "file",
                "target_file",
                "TargetFile",
                "target_notebook",
                "relative_workspace_path",
                "AbsolutePath",
                "notebook_path",
            ],
        ) {
            normalized.insert("filePath".to_string(), Value::String(file_path.to_string()));
        } else if let Some(dir_path) = str_field(
            args_obj,
            &[
                "path",
                "target_directory",
                "DirectoryPath",
                "SearchDirectory",
                "SearchPath",
                "dir_path",
            ],
        ) {
            normalized.insert("path".to_string(), Value::String(dir_path.to_string()));
        }

        if let Some(command) = str_field(args_obj, &["command", "CommandLine", "cmd"]) {
            normalized.insert("command".to_string(), Value::String(command.to_string()));
        }

        if let Some(pattern) = str_field(
            args_obj,
            &[
                "pattern",
                "Pattern",
                "glob_pattern",
                "glob",
                "query",
                "Query",
            ],
        ) {
            normalized.insert("pattern".to_string(), Value::String(pattern.to_string()));
        }

        if let Some(url) = str_field(args_obj, &["url", "Url", "Uri", "uri"]) {
            normalized.insert("url".to_string(), Value::String(url.to_string()));
        }

        if let Some(description) = extract_subagent_description(args_obj) {
            normalized.insert("description".to_string(), Value::String(description));
        }

        if tool_name.is_some_and(|name| {
            name.eq_ignore_ascii_case("call_mcp_tool") || name.eq_ignore_ascii_case("callmcptool")
        }) {
            let server = str_field(args_obj, &["ServerName", "server", "serverName"]);
            let tool = str_field(args_obj, &["ToolName", "tool", "toolName"]);
            let mcp_label = match (server, tool) {
                (Some(server), Some(tool)) => Some(format!("{server}/{tool}")),
                (None, Some(tool)) => Some(tool.to_string()),
                (Some(server), None) => Some(server.to_string()),
                (None, None) => None,
            };
            if let Some(label) = mcp_label {
                normalized.insert("mcpTool".to_string(), Value::String(label));
            }
        }

        if let Some(subject) = str_field(
            args_obj,
            &[
                "toolSummary",
                "subject",
                "prompt",
                "Prompt",
                "Instruction",
                "ImageName",
                "Message",
                "message",
                "Input",
                "Action",
                "Target",
                "Reason",
            ],
        ) {
            normalized.insert("subject".to_string(), Value::String(subject.to_string()));
        }
    }

    if let Some(error_text) = error.map(str::trim).filter(|text| !text.is_empty()) {
        normalized.insert("error".to_string(), Value::String(error_text.to_string()));
    }

    (!normalized.is_empty()).then_some(Value::Object(normalized))
}

fn extract_subagent_description(args_obj: &Value) -> Option<String> {
    if let Some(direct) = str_field(args_obj, &["description", "Description", "Role"]) {
        return Some(direct.to_string());
    }
    args_obj
        .get("Subagents")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|first| str_field(first, &["Role", "Prompt", "TypeName"]))
        .map(str::to_string)
}

fn build_event(
    agent: &str,
    kind: &str,
    tool: Option<String>,
    tool_input: Option<Value>,
    session_id: Option<String>,
) -> RuntimeEvent {
    RuntimeEvent {
        agent: agent.to_string(),
        kind: kind.to_string(),
        tool: tool.filter(|name| !name.trim().is_empty()),
        tool_input,
        session_id: session_id.filter(|id| !id.trim().is_empty()),
        timestamp: None,
    }
}

fn prompt_subject_input(root: &Value, keys: &[&str]) -> Option<Value> {
    let raw = str_field(root, keys)?;
    let cleaned = sanitize_prompt_subject(raw)?;
    let clipped: String = cleaned.chars().take(MAX_PROMPT_SUBJECT_CHARS).collect();
    Some(json!({ "subject": clipped }))
}

fn str_field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    let obj = value.as_object()?;
    for key in keys {
        if let Some(text) = obj.get(*key).and_then(Value::as_str) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn error_text(error: Option<&Value>) -> Option<String> {
    let error = error?;
    match error {
        Value::String(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Value::Object(_) => str_field(error, &["message", "reason", "error"]).map(str::to_string),
        _ => None,
    }
}

fn trim_ascii_whitespace(bytes: &[u8]) -> &[u8] {
    let Some(start) = bytes.iter().position(|b| !b.is_ascii_whitespace()) else {
        return &[];
    };
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(bytes.len(), |idx| idx + 1);
    &bytes[start..end]
}

fn resolve_runtime_dir() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("COPET_RUNTIME_DIR").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    dirs::home_dir().map(|home| home.join(".copet").join("runtime"))
}

pub fn post_runtime_event(runtime_dir: &Path, event: &RuntimeEvent) -> io::Result<()> {
    let endpoint = fs::read_to_string(runtime_dir.join("event-endpoint"))?;
    let token = fs::read_to_string(runtime_dir.join("event-token"))?;
    let endpoint = endpoint.trim();
    let token = token.trim();
    if endpoint.is_empty() || token.is_empty() {
        return Ok(());
    }

    let addrs = parse_loopback_event_endpoint(endpoint)?;
    let body = serde_json::to_vec(event).map_err(|err| io::Error::other(err.to_string()))?;

    let mut last_error = None;
    for addr in addrs {
        match send_http_post(addr, token, &body) {
            Ok(()) => return Ok(()),
            Err(error) => last_error = Some(error),
        }
    }

    Err(last_error.unwrap_or_else(|| io::Error::other("no loopback address resolved")))
}

pub fn parse_loopback_event_endpoint(endpoint: &str) -> io::Result<Vec<SocketAddr>> {
    let rest = endpoint.strip_prefix("http://").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "endpoint must use http:// loopback scheme",
        )
    })?;
    let (host_port, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    if path != EVENTS_PATH {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "endpoint path must be /v1/events",
        ));
    }

    let (host, port_str) = if let Some(bracketed) = host_port.strip_prefix('[') {
        let Some((ipv6_host, after_bracket)) = bracketed.split_once("]:") else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid bracketed IPv6 endpoint",
            ));
        };
        (ipv6_host, after_bracket)
    } else {
        host_port.rsplit_once(':').ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "endpoint must specify an explicit port",
            )
        })?
    };

    let port: u16 = port_str
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid endpoint port"))?;
    if port == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "endpoint port must be non-zero",
        ));
    }

    match host {
        "127.0.0.1" => Ok(vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)]),
        "::1" => Ok(vec![SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port)]),
        "localhost" => Ok(vec![
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
            SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port),
        ]),
        _ => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing to send bearer token to non-loopback host",
        )),
    }
}

fn send_http_post(addr: SocketAddr, token: &str, body: &[u8]) -> io::Result<()> {
    let mut stream = TcpStream::connect_timeout(&addr, LOOPBACK_TIMEOUT)?;
    let _ = stream.set_write_timeout(Some(LOOPBACK_TIMEOUT));
    let _ = stream.set_read_timeout(Some(LOOPBACK_TIMEOUT));

    let header = format!(
        "POST {EVENTS_PATH} HTTP/1.1\r\n\
         Host: 127.0.0.1:{}\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n",
        addr.port(),
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;

    let mut response_buf = [0_u8; 256];
    let _ = stream.read(&mut response_buf);
    Ok(())
}
