use copet_lib::runtime_state::{
    BoundedEventQueue, EventStateEngine, PetStateId, RuntimeEvent, TokenBucket,
};

#[test]
fn maps_runtime_events_to_pet_states() {
    let mut engine = EventStateEngine::new();

    assert_eq!(
        engine.apply_event(event("user.prompt", None), 10).state,
        PetStateId::Jumping
    );
    assert_eq!(
        engine
            .apply_event(event("tool.before", Some("Read")), 400)
            .state,
        PetStateId::Review
    );
    assert_eq!(
        engine
            .apply_event(event("tool.before", Some("Bash")), 800)
            .state,
        PetStateId::Running
    );
    assert_eq!(
        engine
            .apply_event(event("permission.waiting", None), 1_200)
            .state,
        PetStateId::Waiting
    );
    assert_eq!(
        EventStateEngine::new()
            .apply_event(event("session.waiting", None), 1_400)
            .state,
        PetStateId::Waiting
    );
    assert_eq!(
        engine.apply_event(event("session.stop", None), 1_600).state,
        PetStateId::Waving
    );
    assert_eq!(
        EventStateEngine::new()
            .apply_event(event("session.end", None), 1_800)
            .state,
        PetStateId::Waving
    );
    assert_eq!(
        engine
            .apply_event(event("session.error", None), 2_000)
            .state,
        PetStateId::Failed
    );
    assert_eq!(
        engine.apply_event(event("thinking", None), 2_400).state,
        PetStateId::Thinking
    );
}

#[test]
fn thinking_uses_extended_automatic_idle_timeout() {
    let mut engine = EventStateEngine::new();

    let thinking = engine.apply_event(event("thinking", None), 1_000);

    assert_eq!(thinking.state, PetStateId::Thinking);
    assert_eq!(thinking.idle_after_ms, Some(181_000));
    assert_eq!(engine.next_deadline_ms(), Some(181_000));
    assert_eq!(engine.advance_time(180_999).state, PetStateId::Thinking);
    assert_eq!(engine.advance_time(181_000).state, PetStateId::Idle);
    assert_eq!(engine.next_deadline_ms(), None);
}

#[test]
fn running_and_review_states_remain_active_during_long_tool_execution_until_tool_after() {
    let mut engine = EventStateEngine::new();

    let running = engine.apply_event(event("tool.before", Some("Bash")), 1_000);
    assert_eq!(running.state, PetStateId::Running);
    // Still running after 45 seconds of compilation
    assert_eq!(engine.advance_time(46_000).state, PetStateId::Running);
    // Immediately returns to Idle when paired tool.after arrives
    let finished = engine.apply_event(event("tool.after", Some("Bash")), 46_500);
    assert_eq!(finished.state, PetStateId::Idle);
    assert_eq!(engine.next_deadline_ms(), None);
}

#[test]
fn waiting_uses_extended_automatic_idle_timeout_and_preempts_on_next_event() {
    let mut engine = EventStateEngine::new();

    let waiting = engine.apply_event(event("permission.waiting", None), 2_000);

    assert_eq!(waiting.state, PetStateId::Waiting);
    assert_eq!(waiting.idle_after_ms, Some(182_000));
    assert_eq!(engine.advance_time(60_000).state, PetStateId::Waiting);

    let running = engine.apply_event(event("tool.before", Some("Bash")), 60_500);
    assert_eq!(running.state, PetStateId::Running);
}

#[test]
fn jumping_protects_prompt_feedback_window_before_promoting_to_thinking() {
    let mut engine = EventStateEngine::new();

    let jumped = engine.apply_event(event("user.prompt", None), 1_000);
    assert_eq!(jumped.state, PetStateId::Jumping);

    let still_jumping = engine.apply_event(event("thinking", None), 1_005);
    assert_eq!(still_jumping.state, PetStateId::Jumping);
    assert_eq!(engine.next_deadline_ms(), Some(1_600));
    assert_eq!(engine.advance_time(1_599).state, PetStateId::Jumping);

    let promoted = engine.advance_time(1_600);
    assert_eq!(promoted.state, PetStateId::Thinking);
    assert_eq!(promoted.idle_after_ms, Some(181_005));
}

#[test]
fn turn_interrupt_immediately_resets_active_state_to_idle() {
    let mut engine = EventStateEngine::new();

    engine.apply_event(event("thinking", None), 1_000);
    let interrupted = engine.apply_event(event("turn.interrupt", None), 1_050);

    assert_eq!(interrupted.state, PetStateId::Idle);
    assert_eq!(interrupted.idle_after_ms, None);
}

#[test]
fn thinking_coalesces_an_immediate_tool_after_event() {
    let mut engine = EventStateEngine::new();

    engine.apply_event(event("thinking", None), 1_000);
    let after = engine.apply_event(event("tool.after", None), 1_050);

    assert_eq!(after.state, PetStateId::Thinking);
    assert_eq!(after.idle_after_ms, Some(1_200));
}

#[test]
fn coalesces_tool_after_until_minimum_dwell_then_falls_back_to_idle() {
    let mut engine = EventStateEngine::new();

    engine.apply_event(event("tool.before", Some("Bash")), 1_000);
    let after = engine.apply_event(event("tool.after", Some("Bash")), 1_050);

    assert_eq!(after.state, PetStateId::Running);
    assert_eq!(after.idle_after_ms, Some(1_200));
    assert_eq!(engine.advance_time(1_199).state, PetStateId::Running);
    assert_eq!(engine.advance_time(1_200).state, PetStateId::Idle);
}

#[test]
fn tool_after_idles_immediately_after_minimum_dwell_has_elapsed() {
    let mut engine = EventStateEngine::new();

    engine.apply_event(event("tool.before", Some("Bash")), 1_000);
    let after = engine.apply_event(event("tool.after", Some("Bash")), 1_300);

    assert_eq!(after.state, PetStateId::Idle);
    assert_eq!(after.idle_after_ms, None);
}

#[test]
fn token_bucket_allows_burst_then_refills_at_sustained_rate() {
    let mut bucket = TokenBucket::new(30, 60);

    for _ in 0..60 {
        assert!(bucket.allow(0));
    }

    assert!(!bucket.allow(0));
    assert!(bucket.allow(1_000));
    for _ in 0..29 {
        assert!(bucket.allow(1_000));
    }
    assert!(!bucket.allow(1_000));
}

#[test]
fn bounded_queue_keeps_latest_events_with_fixed_capacity() {
    let mut queue = BoundedEventQueue::new(3);

    queue.push(event_with_agent("first"));
    queue.push(event_with_agent("second"));
    queue.push(event_with_agent("third"));
    queue.push(event_with_agent("fourth"));

    assert_eq!(queue.len(), 3);
    assert_eq!(queue.pop_front().unwrap().agent, "second");
    assert_eq!(queue.pop_front().unwrap().agent, "third");
    assert_eq!(queue.pop_front().unwrap().agent, "fourth");
}

#[test]
fn unknown_events_do_not_change_current_state() {
    let mut engine = EventStateEngine::new();

    engine.apply_event(event("tool.before", Some("Bash")), 1_000);
    let state = engine.apply_event(event("unexpected.kind", None), 1_100);

    assert_eq!(state.state, PetStateId::Running);
    assert_eq!(engine.advance_time(1_300).state, PetStateId::Running);
}

fn event(kind: &str, tool: Option<&str>) -> RuntimeEvent {
    RuntimeEvent {
        agent: "codex".to_string(),
        kind: kind.to_string(),
        tool: tool.map(ToString::to_string),
        tool_input: None,
        session_id: None,
        timestamp: None,
    }
}

fn event_with_agent(agent: &str) -> RuntimeEvent {
    RuntimeEvent {
        agent: agent.to_string(),
        kind: "tool.before".to_string(),
        tool: None,
        tool_input: None,
        session_id: None,
        timestamp: None,
    }
}

#[test]
fn sanitize_prompt_subject_strips_t3_code_grok_and_cli_xml_wrappers() {
    use copet_lib::runtime_state::sanitize_prompt_subject;

    // 1. Standard T3 Code ACP / orchestration wrapped prompt with trailing runtime_info.
    let t3_wrapped = "<t3_code_instructions>\n## T3 Code interaction mode: Default\nPrefer making reasonable assumptions.\n</t3_code_instructions>\n\n<user_request>\n简单介绍当前项目，不改任何文件\n</user_request><runtime_info>In case you're asked: you are running in T3 Code.</runtime_info>";
    assert_eq!(
        sanitize_prompt_subject(t3_wrapped).as_deref(),
        Some("简单介绍当前项目，不改任何文件")
    );

    // 2. Nested <USER_REQUEST> + <user_request>, multiple queued messages, and literal `<t3_code` in user text.
    let multi_queued = "<USER_REQUEST>\n<t3_code_instructions>...</t3_code_instructions>\n<user_request>\n提交并推送\n</user_request>\n</USER_REQUEST>\n<USER_REQUEST>\n<t3_code_future_banner>ignore</t3_code_future_banner>\n<user_request>\n先不提交和推送，先解决：消息内文本不要出现<t3_code 这种\n</user_request><runtime_info>meta</runtime_info>\n</USER_REQUEST>\n<ADDITIONAL_METADATA>time</ADDITIONAL_METADATA>";
    assert_eq!(
        sanitize_prompt_subject(multi_queued).as_deref(),
        Some("先不提交和推送，先解决：消息内文本不要出现<t3_code 这种")
    );

    // 3. Grok Build / Cursor <timestamp> + <user_query> wrapper.
    let grok_wrapped = "<timestamp>Friday, Dec 25, 2026, 10:25 PM (UTC+8)</timestamp>\n<user_query>\n修复窗口置顶逻辑\n</user_query>";
    assert_eq!(
        sanitize_prompt_subject(grok_wrapped).as_deref(),
        Some("修复窗口置顶逻辑")
    );

    // 4. Claude / Codex system-reminder & environment_context without user_request container.
    let cli_wrapped = "<environment_context>\n  <cwd>/repo</cwd>\n</environment_context>\n<permissions instructions>sandbox</permissions instructions>\n<system-reminder>follow AGENTS.md</system-reminder>\nRun cargo test";
    assert_eq!(
        sanitize_prompt_subject(cli_wrapped).as_deref(),
        Some("Run cargo test")
    );

    // 5. Truncated unclosed `<t3_code_instructions>` yields None so runtime falls back to "Thinking...".
    let truncated = "<t3_code_instructions>\n## T3 Code interaction mode: Default\ntruncated...";
    assert_eq!(sanitize_prompt_subject(truncated), None);

    // 6. Plain user JSX / generics stay intact.
    assert_eq!(
        sanitize_prompt_subject("Fix <Button variant='ghost'> alignment").as_deref(),
        Some("Fix <Button variant='ghost'> alignment")
    );

    // 7. T3 Code cross-provider Context handoff envelope extracts trailing User message.
    let handoff = "<t3_code_instructions>mode</t3_code_instructions>\n<user_request>\nContext handoff (delta_since_target_last_seen):\nProvider context handoff. Thread: 51cd1d74.\n\n[Historical user]\n简介当前项目\n\nUser message:\n修复 https://github.com/ChanceYu/CoPet/issues/3\n</user_request><runtime_info>T3</runtime_info>";
    assert_eq!(
        sanitize_prompt_subject(handoff).as_deref(),
        Some("修复 https://github.com/ChanceYu/CoPet/issues/3")
    );
}
