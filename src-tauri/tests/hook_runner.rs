use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

use copet_lib::{
    hook_runner::{
        default_stdout_for, evaluate_hook, parse_loopback_event_endpoint, HookEnvContext,
    },
    runtime_server::RuntimeManager,
    runtime_state::PetStateId,
};
use serde_json::json;

#[test]
fn antigravity_pre_invocation_distinguishes_first_turn_from_follow_up_thinking() {
    let env_ctx = HookEnvContext::default();

    let first = evaluate_hook(
        "antigravity",
        "PreInvocation",
        br#"{
          "invocationNum": 0,
          "initialNumSteps": 1,
          "hookEventName": "PreInvocation",
          "conversationId": "conv-child",
          "rootConversationId": "conv-root",
          "lastUserInput": "Fix the \"quoted\" unit test"
        }"#,
        &env_ctx,
    );
    assert_eq!(first.stdout, "{}");
    let first_event = first.event.expect("turn 0 emits user.prompt");
    assert_eq!(first_event.agent, "antigravity");
    assert_eq!(first_event.kind, "user.prompt");
    assert_eq!(first_event.session_id.as_deref(), Some("conv-root"));
    assert_eq!(
        first_event.tool_input,
        Some(json!({ "subject": "Fix the \"quoted\" unit test" }))
    );

    let follow_up = evaluate_hook(
        "antigravity",
        "PreInvocation",
        br#"{
          "invocationNum": 3,
          "initialNumSteps": 12,
          "hookEventName": "PreInvocation",
          "conversationId": "conv-root",
          "lastUserInput": "Fix the \"quoted\" unit test"
        }"#,
        &env_ctx,
    );
    assert_eq!(follow_up.stdout, "{}");
    let follow_up_event = follow_up.event.expect("turn > 0 emits thinking");
    assert_eq!(follow_up_event.kind, "thinking");
    assert_eq!(follow_up_event.tool_input, None);
}

#[test]
fn antigravity_tool_and_stop_contracts_preserve_escaped_quotes_errors_and_idle_flag() {
    let env_ctx = HookEnvContext::default();

    let pre = evaluate_hook(
        "antigravity",
        "PreToolUse",
        br#"{
          "toolCall": {
            "id": "toolu_01",
            "name": "run_command",
            "args": {
              "CommandLine": "git commit -m \"feat(hooks): v2\"",
              "WaitMsBeforeAsync": 5000
            }
          },
          "cwd": "/repo",
          "conversationId": "c1"
        }"#,
        &env_ctx,
    );
    assert_eq!(pre.stdout, r#"{"decision":"allow"}"#);
    let pre_event = pre.event.unwrap();
    assert_eq!(pre_event.kind, "tool.before");
    assert_eq!(pre_event.tool.as_deref(), Some("run_command"));
    assert_eq!(
        pre_event.tool_input,
        Some(json!({ "command": "git commit -m \"feat(hooks): v2\"" }))
    );

    let post_err = evaluate_hook(
        "antigravity",
        "PostToolUse",
        br#"{
          "toolCall": {
            "id": "toolu_02",
            "name": "edit_file",
            "args": { "Path": "/repo/src/App.tsx" }
          },
          "error": "target not found",
          "conversationId": "c1"
        }"#,
        &env_ctx,
    );
    assert_eq!(post_err.stdout, "{}");
    let post_err_event = post_err.event.unwrap();
    assert_eq!(post_err_event.kind, "tool.failure");
    assert_eq!(post_err_event.tool.as_deref(), Some("edit_file"));
    assert_eq!(
        post_err_event.tool_input,
        Some(json!({ "filePath": "/repo/src/App.tsx", "error": "target not found" }))
    );

    let busy_stop = evaluate_hook(
        "antigravity",
        "Stop",
        br#"{"terminationReason":"NO_TOOL_CALL","fullyIdle":false,"conversationId":"c1"}"#,
        &env_ctx,
    );
    assert_eq!(busy_stop.stdout, r#"{"decision":"allow"}"#);
    assert!(
        busy_stop.event.is_none(),
        "Stop with fullyIdle=false should not prematurely emit session.stop"
    );

    let canceled_stop = evaluate_hook(
        "antigravity",
        "Stop",
        br#"{"terminationReason":"USER_CANCELED","fullyIdle":true,"conversationId":"c1"}"#,
        &env_ctx,
    );
    assert_eq!(canceled_stop.stdout, r#"{"decision":"allow"}"#);
    assert_eq!(canceled_stop.event.unwrap().kind, "turn.interrupt");

    let error_stop = evaluate_hook(
        "antigravity",
        "Stop",
        br#"{"terminationReason":"ERROR","error":"quota exceeded","fullyIdle":true,"conversationId":"c1"}"#,
        &env_ctx,
    );
    assert_eq!(error_stop.stdout, r#"{"decision":"allow"}"#);
    let error_stop_event = error_stop.event.unwrap();
    assert_eq!(error_stop_event.kind, "session.error");
    assert_eq!(
        error_stop_event.tool_input,
        Some(json!({ "subject": "quota exceeded" }))
    );
}

#[test]
fn codex_model_requests_and_interrupt_events_filter_compaction_and_completed_sampling() {
    let env_ctx = HookEnvContext::default();

    let sampling = evaluate_hook(
        "codex",
        "PreModelRequest",
        br#"{"kind":"sampling","session_id":"s1"}"#,
        &env_ctx,
    );
    assert_eq!(sampling.event.unwrap().kind, "thinking");

    let compaction = evaluate_hook(
        "codex",
        "PreModelRequest",
        br#"{"kind":"background_compaction","session_id":"s1"}"#,
        &env_ctx,
    );
    assert!(compaction.event.is_none());

    let post_ok = evaluate_hook(
        "codex",
        "PostModelRequest",
        br#"{"status":"completed","session_id":"s1"}"#,
        &env_ctx,
    );
    assert!(post_ok.event.is_none());

    let post_failed = evaluate_hook(
        "codex",
        "PostModelRequest",
        br#"{"status":"failed","error":"stream disconnected","session_id":"s1"}"#,
        &env_ctx,
    );
    let failed_event = post_failed.event.unwrap();
    assert_eq!(failed_event.kind, "session.error");
    assert_eq!(
        failed_event.tool_input,
        Some(json!({ "subject": "stream disconnected" }))
    );

    let interrupted = evaluate_hook("codex", "Interrupt", br#"{"session_id":"s1"}"#, &env_ctx);
    assert_eq!(interrupted.event.unwrap().kind, "turn.interrupt");
}

#[test]
fn grok_build_events_and_cross_compat_deduplication_prevent_duplicate_claude_or_cursor_events() {
    let grok_env = HookEnvContext {
        grok_hook_event: Some("pre_tool_use".to_string()),
        grok_session_id: Some("grok-sess-42".to_string()),
        ..HookEnvContext::default()
    };

    // Native Grok Build PreToolUse outputs allow decision and extracts camelCase tool fields.
    let grok_pre = evaluate_hook(
        "grok",
        "PreToolUse",
        br#"{"hookEventName":"pre_tool_use","toolName":"run_terminal_command","toolInput":{"command":"cargo test"}}"#,
        &grok_env,
    );
    assert_eq!(grok_pre.stdout, r#"{"decision":"allow"}"#);
    let grok_event = grok_pre.event.unwrap();
    assert_eq!(grok_event.agent, "grok");
    assert_eq!(grok_event.kind, "tool.before");
    assert_eq!(grok_event.tool.as_deref(), Some("run_terminal_command"));
    assert_eq!(grok_event.session_id.as_deref(), Some("grok-sess-42"));
    assert_eq!(
        grok_event.tool_input,
        Some(json!({ "command": "cargo test" }))
    );

    // Grok ReadFileInput uses `target_file` and Glob uses `glob_pattern` + `target_directory`.
    let grok_read = evaluate_hook(
        "grok",
        "PreToolUse",
        br#"{"hookEventName":"pre_tool_use","toolName":"read_file","toolInput":{"target_file":"/Users/you/project/package.json"}}"#,
        &grok_env,
    );
    assert_eq!(
        grok_read.event.unwrap().tool_input,
        Some(json!({ "filePath": "/Users/you/project/package.json" }))
    );

    let grok_list = evaluate_hook(
        "grok",
        "PreToolUse",
        br#"{"hookEventName":"pre_tool_use","toolName":"list_dir","toolInput":{"glob_pattern":".codegraph/**","target_directory":"/Users/you/project"}}"#,
        &grok_env,
    );
    assert_eq!(
        grok_list.event.unwrap().tool_input,
        Some(json!({ "path": "/Users/you/project", "pattern": ".codegraph/**" }))
    );

    // Grok StopCancelled -> turn.interrupt
    let grok_cancel = evaluate_hook("grok", "StopCancelled", br#"{}"#, &grok_env);
    assert_eq!(grok_cancel.event.unwrap().kind, "turn.interrupt");

    // When Grok Build's externalCompat invokes ~/.claude/settings.json or ~/.cursor/hooks.json,
    // claude-code and cursor hooks must exit cleanly without emitting duplicate events.
    let claude_under_grok = evaluate_hook(
        "claude-code",
        "PreToolUse",
        br#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#,
        &grok_env,
    );
    assert_eq!(claude_under_grok.stdout, "{}");
    assert!(claude_under_grok.event.is_none());

    let cursor_prompt_under_grok = evaluate_hook(
        "cursor",
        "beforeSubmitPrompt",
        br#"{"prompt":"refactor auth"}"#,
        &grok_env,
    );
    assert_eq!(cursor_prompt_under_grok.stdout, r#"{"continue":true}"#);
    assert!(cursor_prompt_under_grok.event.is_none());
}

#[test]
fn t3_code_cursor_sdk_bridge_attributes_events_to_grok_without_duplicate_cursor_events() {
    // 1. Inside T3 Code's `@cursor/sdk` worker ("Grok Build"):
    //    both `T3CODE_*` and `CURSOR_VERSION` are set in the hook process env.
    let t3_grok_sdk_env = HookEnvContext {
        grok_hook_event: None,
        grok_session_id: None,
        is_t3code_host: true,
        is_cursor_hook_env: true,
    };

    let t3_prompt = evaluate_hook(
        "grok-t3",
        "beforeSubmitPrompt",
        br#"{"conversation_id":"t3-conv-1","prompt":"<t3_code_instructions>\n## T3 Code interaction mode: Default\n</t3_code_instructions>\n\n<user_request>\nexplain architecture\n</user_request><runtime_info>T3</runtime_info>"}"#,
        &t3_grok_sdk_env,
    );
    assert_eq!(t3_prompt.stdout, r#"{"continue":true}"#);
    let t3_prompt_event = t3_prompt.event.unwrap();
    assert_eq!(t3_prompt_event.agent, "grok");
    assert_eq!(t3_prompt_event.kind, "user.prompt");
    assert_eq!(t3_prompt_event.session_id.as_deref(), Some("t3-conv-1"));
    assert_eq!(
        t3_prompt_event.tool_input,
        Some(json!({ "subject": "explain architecture" }))
    );

    let t3_tool = evaluate_hook(
        "grok-t3",
        "preToolUse",
        br#"{"conversation_id":"t3-conv-1","tool_name":"Read","tool_input":{"file_path":"/repo/Cargo.toml"}}"#,
        &t3_grok_sdk_env,
    );
    assert_eq!(t3_tool.stdout, "{}");
    let t3_tool_event = t3_tool.event.unwrap();
    assert_eq!(t3_tool_event.agent, "grok");
    assert_eq!(t3_tool_event.kind, "tool.before");
    assert_eq!(t3_tool_event.tool.as_deref(), Some("Read"));

    // Standalone `cursor` hook coexisting in ~/.cursor/hooks.json must skip under T3 Code SDK
    // so only a single Grok Build event is emitted.
    let cursor_under_t3 = evaluate_hook(
        "cursor",
        "preToolUse",
        br#"{"conversation_id":"t3-conv-1","tool_name":"Read","tool_input":{"file_path":"/repo/Cargo.toml"}}"#,
        &t3_grok_sdk_env,
    );
    assert!(cursor_under_t3.event.is_none());

    // 2. Inside standalone Cursor IDE (`CURSOR_VERSION` set, NO `T3CODE_*` env):
    //    `cursor` emits `agent: "cursor"`, while `grok-t3` skips silently!
    let standalone_cursor_env = HookEnvContext {
        grok_hook_event: None,
        grok_session_id: None,
        is_t3code_host: false,
        is_cursor_hook_env: true,
    };

    let standalone_cursor = evaluate_hook(
        "cursor",
        "preToolUse",
        br#"{"conversation_id":"cur-1","tool_name":"Shell","tool_input":{"command":"pnpm build"}}"#,
        &standalone_cursor_env,
    );
    assert_eq!(standalone_cursor.event.unwrap().agent, "cursor");

    let grok_t3_under_cursor = evaluate_hook(
        "grok-t3",
        "beforeSubmitPrompt",
        br#"{"conversation_id":"cur-1","prompt":"hi"}"#,
        &standalone_cursor_env,
    );
    assert_eq!(grok_t3_under_cursor.stdout, r#"{"continue":true}"#);
    assert!(grok_t3_under_cursor.event.is_none());
}

#[test]
fn copilot_tool_args_support_both_object_and_json_encoded_string() {
    let env_ctx = HookEnvContext::default();

    let stringified = evaluate_hook(
        "copilot",
        "preToolUse",
        br#"{"sessionId":"s1","toolName":"bash","toolArgs":"{\"command\":\"pnpm test:rust\"}"}"#,
        &env_ctx,
    );
    let event = stringified.event.unwrap();
    assert_eq!(event.tool.as_deref(), Some("bash"));
    assert_eq!(
        event.tool_input,
        Some(json!({ "command": "pnpm test:rust" }))
    );

    let tool_error = evaluate_hook(
        "copilot",
        "errorOccurred",
        br#"{"sessionId":"s1","errorContext":"tool_execution","error":{"message":"exit 1"}}"#,
        &env_ctx,
    );
    assert_eq!(tool_error.event.unwrap().kind, "tool.failure");
}

#[test]
fn loopback_endpoint_parser_rejects_remote_hosts_and_wrong_paths() {
    assert!(parse_loopback_event_endpoint("http://127.0.0.1:8765/v1/events").is_ok());
    assert!(parse_loopback_event_endpoint("http://localhost:8765/v1/events").is_ok());
    assert!(parse_loopback_event_endpoint("http://[::1]:8765/v1/events").is_ok());

    assert!(parse_loopback_event_endpoint("https://127.0.0.1:8765/v1/events").is_err());
    assert!(parse_loopback_event_endpoint("http://evil.example.com:8765/v1/events").is_err());
    assert!(parse_loopback_event_endpoint("http://192.168.1.10:8765/v1/events").is_err());
    assert!(parse_loopback_event_endpoint("http://127.0.0.1:8765/other").is_err());
    assert_eq!(
        default_stdout_for("cursor", "beforeSubmitPrompt"),
        r#"{"continue":true}"#
    );
}

#[test]
fn copet_binary_hook_subcommand_posts_end_to_end_despite_broken_proxy_env() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    let manager = RuntimeManager::start(&runtime_dir, |_| {}).unwrap();

    let copet_bin = env!("CARGO_BIN_EXE_CoPet");
    let mut child = Command::new(copet_bin)
        .args(["hook", "grok", "PreToolUse"])
        .env("COPET_RUNTIME_DIR", &runtime_dir)
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env("ALL_PROXY", "http://127.0.0.1:9")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();

    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(
            br#"{"sessionId":"g1","toolName":"run_terminal_cmd","toolInput":{"command":"cargo test --workspace"}}"#,
        )
        .unwrap();

    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "{\"decision\":\"allow\"}\n"
    );

    let snapshot = manager.snapshot();
    assert_eq!(snapshot.accepted_events, 1);
    assert_eq!(snapshot.current_state.state, PetStateId::Review);
    assert_eq!(snapshot.messages[0].agent, "grok");
    assert_eq!(snapshot.messages[0].display_name, "Grok Build");
    assert_eq!(snapshot.messages[0].text, "Running cargo test --workspace");

    // Verify endpoint pointing to a non-loopback host is refused without crashing or blocking.
    fs::write(
        runtime_dir.join("event-endpoint"),
        "http://example.com:80/v1/events",
    )
    .unwrap();
    let refused = Command::new(copet_bin)
        .args(["hook", "antigravity", "PreToolUse"])
        .env("COPET_RUNTIME_DIR", &runtime_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();
    assert!(refused.status.success());
    assert_eq!(
        String::from_utf8_lossy(&refused.stdout),
        "{\"decision\":\"allow\"}\n"
    );
}
