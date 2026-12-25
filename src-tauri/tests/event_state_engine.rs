use copet_lib::runtime_state::{EventStateEngine, PetStateId, RuntimeEvent};
use serde_json::json;

fn tool_before_with_command(command: &str) -> RuntimeEvent {
    RuntimeEvent {
        agent: "claude-code".into(),
        kind: "tool.before".into(),
        tool: Some("Bash".into()),
        tool_input: Some(json!({ "command": command })),
        session_id: None,
        timestamp: None,
    }
}

#[test]
fn bash_cargo_test_maps_to_review() {
    let mut engine = EventStateEngine::new();
    let derived = engine.apply_event(tool_before_with_command("cargo test --workspace"), 0);
    assert_eq!(derived.state, PetStateId::Review);
}

#[test]
fn bash_pnpm_test_maps_to_review() {
    let mut engine = EventStateEngine::new();
    let derived = engine.apply_event(tool_before_with_command("pnpm test"), 0);
    assert_eq!(derived.state, PetStateId::Review);
}

#[test]
fn bash_pytest_maps_to_review() {
    let mut engine = EventStateEngine::new();
    let derived = engine.apply_event(tool_before_with_command("pytest -q"), 0);
    assert_eq!(derived.state, PetStateId::Review);
}

#[test]
fn bash_vitest_run_maps_to_review() {
    let mut engine = EventStateEngine::new();
    let derived = engine.apply_event(tool_before_with_command("vitest run"), 0);
    assert_eq!(derived.state, PetStateId::Review);
}

#[test]
fn bash_non_test_command_maps_to_running() {
    let mut engine = EventStateEngine::new();
    let derived = engine.apply_event(tool_before_with_command("ls -la"), 0);
    assert_eq!(derived.state, PetStateId::Running);
}

#[test]
fn tool_before_without_command_maps_to_running() {
    let mut engine = EventStateEngine::new();
    let event = RuntimeEvent {
        agent: "claude-code".into(),
        kind: "tool.before".into(),
        tool: Some("Edit".into()),
        tool_input: None,
        session_id: None,
        timestamp: None,
    };
    let derived = engine.apply_event(event, 0);
    assert_eq!(derived.state, PetStateId::Running);
}

#[test]
fn read_tool_still_maps_to_review() {
    let mut engine = EventStateEngine::new();
    let event = RuntimeEvent {
        agent: "claude-code".into(),
        kind: "tool.before".into(),
        tool: Some("Read".into()),
        tool_input: None,
        session_id: None,
        timestamp: None,
    };
    let derived = engine.apply_event(event, 0);
    assert_eq!(derived.state, PetStateId::Review);
}

#[test]
fn antigravity_and_grok_tools_map_to_canonical_pet_states() {
    let mut engine = EventStateEngine::new();

    for review_tool in ["read_file", "search_web", "grep_search", "glob_file_search"] {
        let derived = engine.apply_event(
            RuntimeEvent {
                agent: "antigravity".into(),
                kind: "tool.before".into(),
                tool: Some(review_tool.into()),
                tool_input: None,
                session_id: None,
                timestamp: None,
            },
            100,
        );
        assert_eq!(
            derived.state,
            PetStateId::Review,
            "{review_tool} should map to Review"
        );
    }

    for running_tool in ["edit_file", "write_file", "apply_patch", "search_replace"] {
        let derived = engine.apply_event(
            RuntimeEvent {
                agent: "codex".into(),
                kind: "tool.before".into(),
                tool: Some(running_tool.into()),
                tool_input: None,
                session_id: None,
                timestamp: None,
            },
            200,
        );
        assert_eq!(
            derived.state,
            PetStateId::Running,
            "{running_tool} should map to Running"
        );
    }

    for ask_tool in [
        "ask_question",
        "AskUserQuestion",
        "request_user_input",
        "ask_followup_question",
    ] {
        let derived = engine.apply_event(
            RuntimeEvent {
                agent: "antigravity".into(),
                kind: "tool.before".into(),
                tool: Some(ask_tool.into()),
                tool_input: None,
                session_id: None,
                timestamp: None,
            },
            300,
        );
        assert_eq!(
            derived.state,
            PetStateId::Waiting,
            "{ask_tool} should map to Waiting"
        );
    }
}
