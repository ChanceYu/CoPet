use std::{
    collections::HashMap,
    fs, io,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::{
    diagnostics::RotatingLog,
    runtime_state::{
        agent_display_name, classify_tool, normalize_runtime_event, sanitize_prompt_subject,
        DerivedPetState, EventStateEngine, RuntimeEvent, TokenBucket, ToolCategory,
    },
};

const MAX_EVENT_BODY_BYTES: usize = 16 * 1024;
const HTTP_READ_TIMEOUT: Duration = Duration::from_millis(200);
const HTTP_WORKER_COUNT: usize = 4;
const HTTP_QUEUE_CAPACITY: usize = 64;
/// Active agent sessions without any lifecycle events for 30 minutes (for
/// example, a force-killed terminal tab) are garbage-collected automatically.
pub const STALE_SESSION_TTL_MS: u64 = 30 * 60 * 1_000;

pub struct RuntimeToken;

impl RuntimeToken {
    pub fn rotate(runtime_dir: &Path) -> io::Result<String> {
        fs::create_dir_all(runtime_dir)?;
        let mut bytes = [0_u8; 32];
        getrandom::getrandom(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
        let token = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        fs::write(runtime_dir.join("event-token"), &token)?;
        Ok(token)
    }

    pub fn invalidate(runtime_dir: &Path) -> io::Result<()> {
        match fs::remove_file(runtime_dir.join("event-token")) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub fn write_endpoint(runtime_dir: &Path, endpoint: &str) -> io::Result<()> {
        fs::create_dir_all(runtime_dir)?;
        fs::write(runtime_dir.join("event-endpoint"), endpoint)?;
        Ok(())
    }
}

pub struct HttpResponse {
    pub status_code: u16,
    pub body: String,
}

pub fn handle_http_request(core: &mut RuntimeCore, request: &[u8], now_ms: u64) -> HttpResponse {
    let (response, log_entry) = handle_http_request_inner(core, request, now_ms);
    if let (Some(logger), Some(line)) = (core.logger.as_ref(), log_entry) {
        let _ = logger.append_line(&line);
    }
    response
}

fn handle_http_request_inner(
    core: &mut RuntimeCore,
    request: &[u8],
    now_ms: u64,
) -> (HttpResponse, Option<String>) {
    match parse_http_request(request) {
        Ok(request) => {
            if request.method != "POST" || request.path != "/v1/events" {
                return (response(404, r#"{"error":"not_found"}"#), None);
            }

            if request.content_length > MAX_EVENT_BODY_BYTES {
                return (response(413, r#"{"error":"body_too_large"}"#), None);
            }

            if request.body.len() < request.content_length {
                return (response(400, r#"{"error":"incomplete_body"}"#), None);
            }

            let event = match serde_json::from_slice::<RuntimeEvent>(&request.body) {
                Ok(event) => event,
                Err(_) => return (response(400, r#"{"error":"invalid_json"}"#), None),
            };

            dev_log_runtime(
                "http.event.received",
                serde_json::json!({
                    "agent": &event.agent,
                    "kind": &event.kind,
                    "tool": &event.tool,
                    "sessionId": &event.session_id,
                    "authorized": request.authorization.is_some(),
                }),
            );

            match core.handle_event_deferred_log(request.authorization.as_deref(), event, now_ms) {
                Ok((state, log_line)) => (response_json(202, &state), log_line),
                Err((RuntimeServerError::Unauthorized, log_line)) => {
                    (response(401, r#"{"error":"unauthorized"}"#), log_line)
                }
                Err((RuntimeServerError::RateLimited, log_line)) => {
                    (response(429, r#"{"error":"rate_limited"}"#), log_line)
                }
            }
        }
        Err(status) => (response(status, r#"{"error":"bad_request"}"#), None),
    }
}

pub struct RuntimeManager {
    core: Arc<Mutex<RuntimeCore>>,
    condvar: Arc<Condvar>,
    port: u16,
    runtime_dir: std::path::PathBuf,
    shutdown: Arc<AtomicBool>,
}

impl RuntimeManager {
    pub fn start(
        runtime_dir: &Path,
        on_state: impl Fn(RuntimeUpdate) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let token = RuntimeToken::rotate(runtime_dir)?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let endpoint = format!("http://127.0.0.1:{port}/v1/events");
        RuntimeToken::write_endpoint(runtime_dir, &endpoint)?;
        let logger = RotatingLog::new(runtime_dir.join("agent-events.log"), 64 * 1024, 3);
        let core = Arc::new(Mutex::new(
            RuntimeCore::new(token).with_logger(logger.clone()),
        ));
        let condvar = Arc::new(Condvar::new());
        dev_log_runtime(
            "server.started",
            serde_json::json!({
                "endpoint": endpoint,
                "runtimeDir": runtime_dir.to_string_lossy(),
                "eventLog": runtime_dir.join("agent-events.log").to_string_lossy(),
            }),
        );
        let on_state: Arc<dyn Fn(RuntimeUpdate) + Send + Sync> = Arc::new(on_state);
        let shutdown = Arc::new(AtomicBool::new(false));

        let (tx, rx) = mpsc::sync_channel::<TcpStream>(HTTP_QUEUE_CAPACITY);
        let shared_rx = Arc::new(Mutex::new(rx));

        for worker_idx in 0..HTTP_WORKER_COUNT {
            let worker_rx = Arc::clone(&shared_rx);
            let worker_core = Arc::clone(&core);
            let worker_condvar = Arc::clone(&condvar);
            let worker_logger = logger.clone();
            let worker_on_state = Arc::clone(&on_state);
            thread::Builder::new()
                .name(format!("copet-runtime-http-{worker_idx}"))
                .spawn(move || loop {
                    let next_stream = {
                        let guard = worker_rx
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard.recv()
                    };
                    let Ok(stream) = next_stream else {
                        break;
                    };
                    handle_connection(
                        stream,
                        &worker_core,
                        &worker_condvar,
                        &worker_logger,
                        worker_on_state.as_ref(),
                    );
                })?;
        }

        let server_shutdown = Arc::clone(&shutdown);
        thread::Builder::new()
            .name("copet-runtime-event-server".to_string())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    if server_shutdown.load(Ordering::Relaxed) {
                        // Dropping `tx` and `listener` closes workers and frees the TCP port.
                        break;
                    }
                    let _ = tx.try_send(stream);
                }
            })?;

        let tick_core = Arc::clone(&core);
        let tick_condvar = Arc::clone(&condvar);
        let tick_on_state = Arc::clone(&on_state);
        let tick_shutdown = Arc::clone(&shutdown);
        thread::Builder::new()
            .name("copet-runtime-state-tick".to_string())
            .spawn(move || {
                let mut guard = tick_core.lock().expect("runtime core poisoned");
                loop {
                    if tick_shutdown.load(Ordering::Relaxed) {
                        break;
                    }

                    let now = now_ms();
                    let prev_state = guard.current_state();
                    let prev_msg_len = guard.messages.len();
                    let next_state = guard.advance_time(now);
                    let messages_changed = guard.messages.len() != prev_msg_len;

                    if next_state != prev_state || messages_changed {
                        let update = RuntimeUpdate {
                            current_state: next_state,
                            messages: guard.messages.clone(),
                        };
                        drop(guard);
                        tick_on_state(update);
                        guard = tick_core.lock().expect("runtime core poisoned");
                        continue;
                    }

                    match guard.next_wakeup_ms() {
                        Some(deadline_ms) => {
                            let wait_ms = deadline_ms.saturating_sub(now_ms());
                            if wait_ms == 0 {
                                continue;
                            }
                            let (next_guard, _) = tick_condvar
                                .wait_timeout(guard, Duration::from_millis(wait_ms))
                                .expect("runtime core poisoned");
                            guard = next_guard;
                        }
                        None => {
                            // Completely idle and zero active sessions: sleep with 0 CPU wakeups.
                            guard = tick_condvar.wait(guard).expect("runtime core poisoned");
                        }
                    }
                }
            })?;

        Ok(Self {
            core,
            condvar,
            port,
            runtime_dir: runtime_dir.to_path_buf(),
            shutdown,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn shutdown(&self) {
        if self.shutdown.swap(true, Ordering::Relaxed) {
            return;
        }
        self.condvar.notify_all();
        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(50));
        let _ = RuntimeToken::invalidate(&self.runtime_dir);
        let _ = fs::remove_file(self.runtime_dir.join("event-endpoint"));
    }

    pub fn snapshot(&self) -> RuntimeSnapshot {
        let status = self.core.lock().expect("runtime core poisoned").status();
        RuntimeSnapshot {
            port: self.port,
            endpoint: format!("http://127.0.0.1:{}/v1/events", self.port),
            current_state: status.current_state,
            messages: status.messages,
            accepted_events: status.accepted_events,
            rejected_events: status.rejected_events,
        }
    }

    pub fn clear_agent_messages(&self, agent: &str) -> RuntimeUpdate {
        let update = self
            .core
            .lock()
            .expect("runtime core poisoned")
            .clear_agent_messages(agent);
        self.condvar.notify_all();
        update
    }
}

impl Drop for RuntimeManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Debug, Clone)]
struct SessionActivity {
    last_seen_ms: u64,
    prompt_phase: bool,
    latest_active_text: Option<String>,
}

pub struct RuntimeCore {
    expected_authorization: String,
    engine: EventStateEngine,
    bucket: TokenBucket,
    messages: Vec<AgentMessage>,
    active_sessions: HashMap<String, HashMap<String, SessionActivity>>,
    logger: Option<RotatingLog>,
    accepted_events: u64,
    rejected_events: u64,
}

impl RuntimeCore {
    pub fn new(token: String) -> Self {
        Self {
            expected_authorization: format!("Bearer {token}"),
            engine: EventStateEngine::new(),
            bucket: TokenBucket::new(30, 60),
            messages: Vec::new(),
            active_sessions: HashMap::new(),
            logger: None,
            accepted_events: 0,
            rejected_events: 0,
        }
    }

    pub fn with_logger(mut self, logger: RotatingLog) -> Self {
        self.logger = Some(logger);
        self
    }

    pub fn current_state(&self) -> DerivedPetState {
        self.engine.current()
    }

    pub fn next_wakeup_ms(&self) -> Option<u64> {
        let state_deadline = self.engine.next_deadline_ms();
        let session_deadline = self.earliest_session_expiry_ms();
        match (state_deadline, session_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    fn earliest_session_expiry_ms(&self) -> Option<u64> {
        self.active_sessions
            .values()
            .flat_map(|sessions| sessions.values())
            .map(|activity| activity.last_seen_ms.saturating_add(STALE_SESSION_TTL_MS))
            .min()
    }

    pub fn handle_event(
        &mut self,
        authorization: Option<&str>,
        event: RuntimeEvent,
        now_ms: u64,
    ) -> Result<DerivedPetState, RuntimeServerError> {
        match self.handle_event_deferred_log(authorization, event, now_ms) {
            Ok((state, log_line)) => {
                if let (Some(logger), Some(line)) = (self.logger.as_ref(), log_line) {
                    let _ = logger.append_line(&line);
                }
                Ok(state)
            }
            Err((err, log_line)) => {
                if let (Some(logger), Some(line)) = (self.logger.as_ref(), log_line) {
                    let _ = logger.append_line(&line);
                }
                Err(err)
            }
        }
    }

    fn handle_event_deferred_log(
        &mut self,
        authorization: Option<&str>,
        event: RuntimeEvent,
        now_ms: u64,
    ) -> Result<(DerivedPetState, Option<String>), (RuntimeServerError, Option<String>)> {
        if authorization != Some(self.expected_authorization.as_str()) {
            self.rejected_events += 1;
            let log_line =
                self.format_log_line("rejected_unauthorized", &event, now_ms, None, None);
            dev_log_runtime(
                "event.rejected",
                serde_json::json!({
                    "reason": "unauthorized",
                    "agent": &event.agent,
                    "kind": &event.kind,
                    "tool": &event.tool,
                    "rejectedEvents": self.rejected_events,
                }),
            );
            return Err((RuntimeServerError::Unauthorized, log_line));
        }

        if !self.bucket.allow(now_ms) {
            self.rejected_events += 1;
            let log_line =
                self.format_log_line("rejected_rate_limited", &event, now_ms, None, None);
            dev_log_runtime(
                "event.rejected",
                serde_json::json!({
                    "reason": "rate_limited",
                    "agent": &event.agent,
                    "kind": &event.kind,
                    "tool": &event.tool,
                    "rejectedEvents": self.rejected_events,
                }),
            );
            return Err((RuntimeServerError::RateLimited, log_line));
        }

        self.evict_stale_sessions(now_ms);

        let event = normalize_runtime_event(event);
        let suppress_event = self.should_suppress_event(&event);
        let has_other_active_sessions = self.has_other_active_sessions(&event);

        let message = if suppress_event {
            None
        } else if (is_session_stop_kind(&event.kind) || event.kind == "turn.interrupt")
            && has_other_active_sessions
        {
            // Another concurrent session for the same agent is still actively
            // working: restore/keep that active session's status text instead of
            // prematurely replacing the agent's bubble with "Done." / "Canceled.".
            self.fallback_message_from_other_sessions(&event, now_ms)
        } else {
            self.message_for_event(&event, now_ms)
        };

        if !suppress_event {
            if let Some(message) = message.clone() {
                self.upsert_message(message);
            }
        }

        let latest = if suppress_event {
            self.accepted_events += 1;
            self.engine.current()
        } else {
            self.record_agent_activity(&event, message.as_ref().map(|m| m.text.as_str()), now_ms);
            self.accepted_events += 1;
            if (is_session_stop_kind(&event.kind) || event.kind == "turn.interrupt")
                && has_other_active_sessions
            {
                self.engine.current()
            } else {
                self.engine.apply_event(event.clone(), now_ms)
            }
        };

        let log_line =
            self.format_log_line("accepted", &event, now_ms, message.as_ref(), Some(&latest));
        dev_log_runtime(
            "event.accepted",
            serde_json::json!({
                "agent": &event.agent,
                "kind": &event.kind,
                "tool": &event.tool,
                "message": &message,
                "currentState": latest,
                "messages": &self.messages,
                "acceptedEvents": self.accepted_events,
                "rejectedEvents": self.rejected_events,
            }),
        );

        Ok((latest, log_line))
    }

    pub fn status(&self) -> RuntimeStatus {
        RuntimeStatus {
            current_state: self.engine.current(),
            messages: self.messages.clone(),
            accepted_events: self.accepted_events,
            rejected_events: self.rejected_events,
        }
    }

    pub fn clear_agent_messages(&mut self, agent: &str) -> RuntimeUpdate {
        self.messages.retain(|message| message.agent != agent);
        self.active_sessions.remove(agent);
        RuntimeUpdate {
            current_state: self.engine.current(),
            messages: self.messages.clone(),
        }
    }

    pub fn advance_time(&mut self, now_ms: u64) -> DerivedPetState {
        self.evict_stale_sessions(now_ms);
        self.engine.advance_time(now_ms)
    }

    fn evict_stale_sessions(&mut self, now_ms: u64) {
        if self.active_sessions.is_empty() {
            return;
        }

        let mut fully_expired_agents = Vec::new();
        self.active_sessions.retain(|agent, sessions| {
            sessions.retain(|_, activity| {
                now_ms.saturating_sub(activity.last_seen_ms) < STALE_SESSION_TTL_MS
            });
            if sessions.is_empty() {
                fully_expired_agents.push(agent.clone());
                false
            } else {
                true
            }
        });

        if !fully_expired_agents.is_empty() {
            self.messages.retain(|msg| {
                !fully_expired_agents
                    .iter()
                    .any(|expired| expired == &msg.agent)
            });
        }
    }

    fn format_log_line(
        &self,
        outcome: &str,
        event: &RuntimeEvent,
        now_ms: u64,
        message: Option<&AgentMessage>,
        state: Option<&DerivedPetState>,
    ) -> Option<String> {
        self.logger.as_ref()?;
        Some(
            serde_json::json!({
                "timestampMs": now_ms,
                "outcome": outcome,
                "agent": &event.agent,
                "kind": &event.kind,
                "tool": &event.tool,
                "sessionId": &event.session_id,
                "message": message,
                "currentState": state,
            })
            .to_string(),
        )
    }

    fn upsert_message(&mut self, message: AgentMessage) {
        if let Some(existing) = self
            .messages
            .iter_mut()
            .find(|existing| existing.agent == message.agent)
        {
            *existing = message;
            return;
        }

        self.messages.push(message);
    }

    fn session_key(event: &RuntimeEvent) -> &str {
        event.session_id.as_deref().unwrap_or("")
    }

    fn is_in_prompt_phase(&self, event: &RuntimeEvent) -> bool {
        let sid = Self::session_key(event);
        self.active_sessions
            .get(&event.agent)
            .and_then(|sessions| sessions.get(sid).or_else(|| sessions.get("")))
            .is_some_and(|activity| activity.prompt_phase)
    }

    fn message_for_event(&self, event: &RuntimeEvent, now_ms: u64) -> Option<AgentMessage> {
        if self.should_suppress_event(event) {
            return None;
        }
        if event.kind == "thinking"
            && subject_message("Thinking", event.tool_input.as_ref()).is_none()
            && self.is_in_prompt_phase(event)
        {
            return None;
        }

        agent_message_for_event(event, now_ms)
    }

    fn should_suppress_event(&self, event: &RuntimeEvent) -> bool {
        if !(is_session_stop_kind(&event.kind) || event.kind == "turn.interrupt") {
            return false;
        }
        let Some(sessions) = self.active_sessions.get(&event.agent) else {
            return true;
        };
        if sessions.is_empty() {
            return true;
        }
        let sid = Self::session_key(event);
        if sid.is_empty() {
            return false;
        }
        !sessions.contains_key(sid) && !sessions.contains_key("")
    }

    fn has_other_active_sessions(&self, event: &RuntimeEvent) -> bool {
        let Some(sessions) = self.active_sessions.get(&event.agent) else {
            return false;
        };
        let sid = Self::session_key(event);
        if sid.is_empty() {
            return false;
        }
        sessions.keys().any(|key| key != sid && !key.is_empty())
    }

    fn fallback_message_from_other_sessions(
        &self,
        event: &RuntimeEvent,
        now_ms: u64,
    ) -> Option<AgentMessage> {
        let sessions = self.active_sessions.get(&event.agent)?;
        let sid = Self::session_key(event);
        let text = sessions
            .iter()
            .filter(|(key, _)| key.as_str() != sid)
            .max_by_key(|(_, activity)| activity.last_seen_ms)
            .and_then(|(_, activity)| activity.latest_active_text.clone())?;
        Some(AgentMessage {
            agent: event.agent.clone(),
            display_name: agent_display_name(&event.agent).to_string(),
            text,
            updated_at_ms: now_ms,
        })
    }

    fn record_agent_activity(
        &mut self,
        event: &RuntimeEvent,
        formatted_text: Option<&str>,
        now_ms: u64,
    ) {
        let sid = Self::session_key(event);

        if is_agent_activity_start_kind(&event.kind) {
            let sessions = self.active_sessions.entry(event.agent.clone()).or_default();
            let entry = sessions
                .entry(sid.to_string())
                .or_insert_with(|| SessionActivity {
                    last_seen_ms: now_ms,
                    prompt_phase: false,
                    latest_active_text: None,
                });
            entry.last_seen_ms = now_ms;
            if event.kind == "user.prompt" {
                entry.prompt_phase =
                    subject_message("Thinking", event.tool_input.as_ref()).is_some();
            } else if event.kind != "thinking" {
                entry.prompt_phase = false;
            }
            if let Some(text) = formatted_text {
                entry.latest_active_text = Some(text.to_string());
            }
            return;
        }

        if event.kind == "tool.after" {
            if let Some(sessions) = self.active_sessions.get_mut(&event.agent) {
                if let Some(entry) = sessions.get_mut(sid) {
                    entry.last_seen_ms = now_ms;
                    entry.prompt_phase = false;
                    if let Some(text) = formatted_text {
                        entry.latest_active_text = Some(text.to_string());
                    }
                }
            }
            return;
        }

        if is_session_stop_kind(&event.kind)
            || event.kind == "turn.interrupt"
            || event.kind == "session.error"
        {
            if let Some(sessions) = self.active_sessions.get_mut(&event.agent) {
                if sid.is_empty() {
                    sessions.clear();
                } else {
                    sessions.remove(sid);
                    sessions.remove("");
                }
                if sessions.is_empty() {
                    self.active_sessions.remove(&event.agent);
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeServerError {
    Unauthorized,
    RateLimited,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStatus {
    pub current_state: DerivedPetState,
    pub messages: Vec<AgentMessage>,
    pub accepted_events: u64,
    pub rejected_events: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMessage {
    pub agent: String,
    pub display_name: String,
    pub text: String,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeUpdate {
    pub current_state: DerivedPetState,
    pub messages: Vec<AgentMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeSnapshot {
    pub port: u16,
    pub endpoint: String,
    pub current_state: DerivedPetState,
    pub messages: Vec<AgentMessage>,
    pub accepted_events: u64,
    pub rejected_events: u64,
}

fn agent_message_for_event(event: &RuntimeEvent, now_ms: u64) -> Option<AgentMessage> {
    let text = format_agent_message(event)?;
    Some(AgentMessage {
        agent: event.agent.clone(),
        display_name: agent_display_name(&event.agent).to_string(),
        text,
        updated_at_ms: now_ms,
    })
}

fn is_session_stop_kind(kind: &str) -> bool {
    matches!(kind, "session.stop" | "session.end")
}

fn is_agent_activity_start_kind(kind: &str) -> bool {
    matches!(
        kind,
        "user.prompt"
            | "thinking"
            | "tool.before"
            | "tool.failure"
            | "permission.waiting"
            | "session.waiting"
    )
}

fn format_agent_message(event: &RuntimeEvent) -> Option<String> {
    match event.kind.as_str() {
        "user.prompt" | "thinking" => Some(
            subject_message("Thinking", event.tool_input.as_ref())
                .unwrap_or_else(|| "Thinking...".to_string()),
        ),
        "permission.waiting" | "session.waiting" => Some("Waiting for you...".to_string()),
        kind if is_session_stop_kind(kind) => Some("Done.".to_string()),
        "turn.interrupt" => Some("Canceled.".to_string()),
        "tool.failure" => Some(format_tool_failure_message(
            event.tool.as_deref(),
            event.tool_input.as_ref(),
        )),
        "session.error" => Some(
            subject_message("Error", event.tool_input.as_ref())
                .or_else(|| error_message("Error", event.tool_input.as_ref()))
                .unwrap_or_else(|| "Error.".to_string()),
        ),
        "tool.after" if event.tool.is_none() && event.tool_input.is_none() => None,
        "tool.before"
            if event
                .tool
                .as_deref()
                .is_some_and(|name| classify_tool(name) == ToolCategory::AskUser) =>
        {
            Some("Waiting for you...".to_string())
        }
        "tool.before" | "tool.after" => {
            let tool_name = event.tool.as_deref().unwrap_or("tool");
            Some(format_tool_message(
                tool_name,
                event.tool_input.as_ref(),
                event.kind == "tool.after",
            ))
        }
        _ => None,
    }
}

fn error_message(prefix: &str, tool_input: Option<&serde_json::Value>) -> Option<String> {
    string_field(tool_input, "error")
        .map(compact_whitespace)
        .filter(|text| !text.is_empty())
        .map(|text| format!("{prefix}: {}", clip(&text, 56)))
}

fn format_tool_failure_message(
    tool_name: Option<&str>,
    tool_input: Option<&serde_json::Value>,
) -> String {
    if let Some(command) = string_field(tool_input, "command") {
        let command = compact_whitespace(command);
        if !command.is_empty() {
            return format!("Failed: {}", clip(&command, 56));
        }
    }
    if let Some(name) = path_subject(tool_input) {
        return format!("Failed: {name}");
    }
    if let Some(detail) =
        subject_message("Failed", tool_input).or_else(|| error_message("Failed", tool_input))
    {
        return detail;
    }
    if let Some(tool_name) = tool_name.filter(|name| !name.trim().is_empty()) {
        return format!("Failed: {}", clip(tool_name.trim(), 28));
    }
    "Failed.".to_string()
}

fn subject_message(prefix: &str, tool_input: Option<&serde_json::Value>) -> Option<String> {
    string_field(tool_input, "subject")
        .or_else(|| string_field(tool_input, "prompt"))
        .and_then(|raw| {
            if prefix == "Thinking" {
                sanitize_prompt_subject(raw)
            } else {
                let compacted = compact_whitespace(raw);
                (!compacted.is_empty()).then_some(compacted)
            }
        })
        .map(|subject| format!("{prefix}: {}", clip(&subject, 56)))
}

fn format_tool_message(
    tool_name: &str,
    tool_input: Option<&serde_json::Value>,
    past: bool,
) -> String {
    match classify_tool(tool_name) {
        ToolCategory::Read => {
            if let Some(name) = path_subject(tool_input) {
                return if past {
                    format!("Read {name}")
                } else {
                    format!("Reading {name}")
                };
            }
            if past {
                "Read file".to_string()
            } else {
                "Reading file".to_string()
            }
        }
        ToolCategory::Edit | ToolCategory::Write => {
            if let Some(name) = path_subject(tool_input) {
                return if past {
                    format!("Edited {name}")
                } else {
                    format!("Editing {name}")
                };
            }
            if past {
                "Edited file".to_string()
            } else {
                "Editing file".to_string()
            }
        }
        ToolCategory::Shell => {
            if let Some(command) = string_field(tool_input, "command") {
                let command = compact_whitespace(command);
                let command = clip(&command, 56);
                return if past {
                    format!("Ran {command}")
                } else {
                    format!("Running {command}")
                };
            }
            if past {
                "Ran command".to_string()
            } else {
                "Running command".to_string()
            }
        }
        ToolCategory::Grep => {
            if let Some(pattern) = string_field(tool_input, "pattern") {
                let pattern = clip(pattern, 28);
                return if past {
                    format!("Searched \"{pattern}\"")
                } else {
                    format!("Searching \"{pattern}\"")
                };
            }
            if past {
                "Searched files".to_string()
            } else {
                "Searching files".to_string()
            }
        }
        ToolCategory::Glob => {
            if let Some(pattern) = string_field(tool_input, "pattern") {
                let pattern = clip(pattern, 28);
                return if past {
                    format!("Listed {pattern}")
                } else {
                    format!("Listing {pattern}")
                };
            }
            if let Some(name) = path_subject(tool_input) {
                return if past {
                    format!("Listed {name}")
                } else {
                    format!("Listing {name}")
                };
            }
            if past {
                "Listed files".to_string()
            } else {
                "Listing files".to_string()
            }
        }
        ToolCategory::WebFetch => {
            if let Some(url) = string_field(tool_input, "url") {
                if let Some(host) = url_host(url) {
                    let host = clip(&host, 28);
                    return if past {
                        format!("Fetched {host}")
                    } else {
                        format!("Fetching {host}")
                    };
                }
            }
            if let Some(query) = string_field(tool_input, "pattern") {
                let query = clip(query, 28);
                return if past {
                    format!("Searched \"{query}\"")
                } else {
                    format!("Searching \"{query}\"")
                };
            }
            if past {
                "Fetched web".to_string()
            } else {
                "Searching web".to_string()
            }
        }
        ToolCategory::Subagent => {
            if !past {
                if let Some(description) = string_field(tool_input, "description")
                    .or_else(|| string_field(tool_input, "subject"))
                {
                    return format!("Spawning {}", clip(description, 28));
                }
            }
            if past {
                "Subagent done".to_string()
            } else {
                "Spawning subagent".to_string()
            }
        }
        ToolCategory::AskUser => {
            if past {
                "Answered".to_string()
            } else {
                "Waiting for you...".to_string()
            }
        }
        ToolCategory::Mcp | ToolCategory::Other => {
            let label = string_field(tool_input, "mcpTool")
                .filter(|name| !name.is_empty())
                .unwrap_or(tool_name);
            let name = clip(label, 28);
            if past {
                format!("Called {name}")
            } else {
                format!("Calling {name}")
            }
        }
    }
}

fn path_subject(tool_input: Option<&serde_json::Value>) -> Option<String> {
    string_field(tool_input, "file_path")
        .or_else(|| string_field(tool_input, "filePath"))
        .or_else(|| string_field(tool_input, "file"))
        .or_else(|| string_field(tool_input, "path"))
        .map(|path| clip(&basename(path), 40))
}

fn string_field<'a>(value: Option<&'a serde_json::Value>, key: &str) -> Option<&'a str> {
    value?.get(key)?.as_str()
}

fn compact_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn basename(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

fn clip(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let clipped: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        let mut shortened: String = clipped.chars().take(max.saturating_sub(1)).collect();
        shortened.push('…');
        shortened
    } else {
        clipped
    }
}

fn url_host(url: &str) -> Option<String> {
    let without_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    without_scheme
        .split(['/', '?', '#'])
        .next()
        .filter(|host| !host.is_empty())
        .map(ToString::to_string)
}

struct ParsedHttpRequest {
    method: String,
    path: String,
    authorization: Option<String>,
    content_length: usize,
    body: Vec<u8>,
}

fn parse_http_request(request: &[u8]) -> Result<ParsedHttpRequest, u16> {
    let header_end = request
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or(400_u16)?;
    let headers = std::str::from_utf8(&request[..header_end]).map_err(|_| 400_u16)?;
    let mut lines = headers.lines();
    let request_line = lines.next().ok_or(400_u16)?;
    let mut request_parts = request_line.split_whitespace();
    let method = request_parts.next().ok_or(400_u16)?.to_string();
    let path = request_parts.next().ok_or(400_u16)?.to_string();
    let mut header_map = HashMap::new();

    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        header_map.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
    }

    let content_length = header_map
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let body_start = header_end + 4;
    let body_end = (body_start + content_length).min(request.len());
    let body = request[body_start..body_end].to_vec();

    Ok(ParsedHttpRequest {
        method,
        path,
        authorization: header_map.get("authorization").cloned(),
        content_length,
        body,
    })
}

fn handle_connection(
    mut stream: TcpStream,
    core: &Arc<Mutex<RuntimeCore>>,
    condvar: &Arc<Condvar>,
    logger: &RotatingLog,
    on_state: &(dyn Fn(RuntimeUpdate) + Send + Sync),
) {
    let _ = stream.set_read_timeout(Some(HTTP_READ_TIMEOUT));
    let mut buffer = Vec::with_capacity(4096);
    let mut chunk = [0_u8; 4096];

    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => {
                buffer.extend_from_slice(&chunk[..count]);
                if request_is_complete(&buffer) || buffer.len() > MAX_EVENT_BODY_BYTES + 4096 {
                    break;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                break;
            }
            Err(_) => break,
        }
    }

    let (response, log_line, maybe_update) = {
        let mut guard = core.lock().expect("runtime core poisoned");
        let (response, log_line) = handle_http_request_inner(&mut guard, &buffer, now_ms());
        let maybe_update = (response.status_code == 202).then(|| RuntimeUpdate {
            current_state: guard.current_state(),
            messages: guard.messages.clone(),
        });
        (response, log_line, maybe_update)
    };

    condvar.notify_all();

    if let Some(line) = log_line {
        let _ = logger.append_line(&line);
    }

    if let Some(update) = maybe_update {
        dev_log_runtime(
            "tauri.emit.pet-state-changed",
            serde_json::json!({
                "currentState": &update.current_state,
                "messages": &update.messages,
            }),
        );
        on_state(update);
    }

    let _ = stream.write_all(&response.into_bytes());
}

fn request_is_complete(buffer: &[u8]) -> bool {
    let Some(header_end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") else {
        return false;
    };
    let Ok(headers) = std::str::from_utf8(&buffer[..header_end]) else {
        return true;
    };
    let content_length = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);

    buffer.len() >= header_end + 4 + content_length
}

impl HttpResponse {
    fn into_bytes(self) -> Vec<u8> {
        let reason = match self.status_code {
            202 => "Accepted",
            400 => "Bad Request",
            401 => "Unauthorized",
            404 => "Not Found",
            413 => "Payload Too Large",
            429 => "Too Many Requests",
            _ => "OK",
        };
        format!(
            "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            self.status_code,
            reason,
            self.body.len(),
            self.body
        )
        .into_bytes()
    }
}

fn response(status_code: u16, body: &str) -> HttpResponse {
    HttpResponse {
        status_code,
        body: body.to_string(),
    }
}

fn response_json(status_code: u16, body: &impl serde::Serialize) -> HttpResponse {
    HttpResponse {
        status_code,
        body: serde_json::to_string(body).unwrap_or_else(|_| r#"{"error":"json"}"#.to_string()),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(debug_assertions)]
fn dev_log_runtime(stage: &str, payload: serde_json::Value) {
    eprintln!("[copet:runtime:{stage}] {payload}");
}

#[cfg(not(debug_assertions))]
fn dev_log_runtime(_stage: &str, _payload: serde_json::Value) {}
