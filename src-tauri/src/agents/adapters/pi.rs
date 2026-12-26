use std::{
    fs,
    path::{Path, PathBuf},
};

use serde_json::{json, Value};

use super::super::{
    agents_now_ms_for_marker, write_atomic, write_json_atomic, AdapterError, AdapterStatus,
    AgentManager, CliAdapter,
};

pub(super) static ADAPTER: PiAdapter = PiAdapter;

const MARKER_FILE: &str = ".copet-managed.json";
const EXTENSION_FILE: &str = "index.ts";

pub(super) struct PiAdapter;

impl CliAdapter for PiAdapter {
    fn id(&self) -> &'static str {
        "pi"
    }

    fn display_name(&self) -> &'static str {
        "Pi"
    }

    fn config_path(&self, home: &Path) -> PathBuf {
        extension_dir(home).join(EXTENSION_FILE)
    }

    fn inspect_status(
        &self,
        _manager: &AgentManager,
        config_path: &Path,
    ) -> Result<AdapterStatus, AdapterError> {
        let Some(dir) = config_path.parent() else {
            return Ok(AdapterStatus::NotInstalled);
        };
        if is_symlink(dir) || !dir.exists() {
            return Ok(AdapterStatus::NotInstalled);
        }
        if !is_managed_marker(&read_json_if_present(&dir.join(MARKER_FILE))) {
            return Ok(AdapterStatus::NotInstalled);
        }
        if !is_current_extension_source(config_path) {
            return Ok(AdapterStatus::Unhealthy {
                reason: "Pi extension source is outdated or modified".to_string(),
                user_disabled: false,
            });
        }
        Ok(AdapterStatus::Healthy)
    }

    fn install(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let dir = extension_dir(manager.home());
        if is_symlink(&dir) {
            return Err(AdapterError::UnmanagedPiExtension(dir));
        }
        if dir.exists() && !is_managed_marker(&read_json_if_present(&dir.join(MARKER_FILE))) {
            return Err(AdapterError::UnmanagedPiExtension(dir));
        }

        fs::create_dir_all(&dir)?;
        write_atomic(&dir.join(EXTENSION_FILE), pi_extension_source().as_bytes())?;
        write_json_atomic(&dir.join(MARKER_FILE), &marker_json())?;
        Ok(())
    }

    fn uninstall(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let dir = extension_dir(manager.home());
        if is_symlink(&dir) {
            return Err(AdapterError::UnmanagedPiExtensionRemoval(dir));
        }
        if !dir.exists() {
            return Ok(());
        }
        if !is_managed_marker(&read_json_if_present(&dir.join(MARKER_FILE))) {
            return Err(AdapterError::UnmanagedPiExtensionRemoval(dir));
        }
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    fn executable_names(&self) -> &'static [&'static str] {
        &["pi"]
    }
}

fn extension_dir(home: &Path) -> PathBuf {
    home.join(".pi")
        .join("agent")
        .join("extensions")
        .join("copet")
}

fn read_json_if_present(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
}

fn is_managed_marker(value: &Option<Value>) -> bool {
    value.as_ref().is_some_and(|value| {
        value.get("app").and_then(Value::as_str) == Some("copet")
            && value.get("integration").and_then(Value::as_str) == Some("pi")
            && value.get("managed").and_then(Value::as_bool) == Some(true)
    })
}

fn is_current_extension_source(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|source| source == pi_extension_source())
}

fn marker_json() -> Value {
    json!({
        "app": "copet",
        "integration": "pi",
        "managed": true,
        "version": 2,
        "installedAtMs": agents_now_ms_for_marker()
    })
}

fn pi_extension_source() -> &'static str {
    r#"// copet-managed-pi-extension
import type { ExtensionAPI, ExtensionContext, ExtensionEvent } from "@earendil-works/pi-coding-agent";
import * as fs from "node:fs";
import * as http from "node:http";
import * as os from "node:os";
import * as path from "node:path";

const RUNTIME_DIR = path.join(os.homedir(), ".copet", "runtime");
const ENDPOINT_PATH = path.join(RUNTIME_DIR, "event-endpoint");
const TOKEN_PATH = path.join(RUNTIME_DIR, "event-token");
const EVENTS_PATH = "/v1/events";
const LOOPBACK_HOSTS = new Set(["127.0.0.1", "localhost", "::1"]);
const TIMEOUT_MS = 150;
const CREDENTIAL_CACHE_TTL_MS = 5000;
const keepAliveAgent = new http.Agent({ keepAlive: true, maxSockets: 2, keepAliveMsecs: 10000 });
let cachedTarget: { url: URL; token: string; expiresAt: number } | null = null;

type RuntimePayload = {
  agent: "pi";
  kind: string;
  tool?: string;
  toolInput?: Record<string, string>;
  sessionId?: string;
};

async function readTextAsync(filePath: string): Promise<string> {
  try {
    return (await fs.promises.readFile(filePath, "utf8")).trim();
  } catch {
    return "";
  }
}

function sessionId(ctx: ExtensionContext): string | undefined {
  const manager = (ctx as any).sessionManager;
  const id = manager && typeof manager.getSessionId === "function" ? manager.getSessionId() : "";
  return typeof id === "string" && id ? `pi:${id}` : undefined;
}

function stringField(value: unknown, keys: string[]): string | undefined {
  if (!value || typeof value !== "object") return undefined;
  for (const key of keys) {
    const raw = (value as Record<string, unknown>)[key];
    if (typeof raw === "string" && raw.trim()) return raw.trim();
  }
  return undefined;
}

function sanitizePromptText(raw: string): string | undefined {
  let text = raw.replace(
    /<(t3_code_[a-z0-9_-]+|runtime_info|pull_request_linking|workspace_f[o]lders|composer_selection|composer_before|composer_after|additional_metadata|system_message|context_summary|system-reminder|system_reminder|system_instruction|environment_context|timestamp)\b[^>]*>[\s\S]*?(<\/\1\s*>|$)/gi,
    " ",
  );
  const reqMatches = [...text.matchAll(/<(?:user_request|user-request|user_query|user-query)\b[^>]*>([\s\S]*?)<\/(?:user_request|user-request|user_query|user-query)\s*>/gi)];
  if (reqMatches.length > 0) {
    text = reqMatches[reqMatches.length - 1][1];
  }
  text = text.replace(/\s+/g, " ").trim();
  return text ? text.slice(0, 240) : undefined;
}

function extractToolInput(kind: string, nativeEvent: ExtensionEvent): Record<string, string> | undefined {
  const out: Record<string, string> = {};
  if (kind === "user.prompt") {
    const prompt = stringField(nativeEvent, ["prompt", "message", "text"]);
    const cleaned = prompt ? sanitizePromptText(prompt) : undefined;
    if (cleaned) out.subject = cleaned;
  }

  const rawInput =
    nativeEvent && typeof nativeEvent === "object" && typeof (nativeEvent as any).input === "object"
      ? ((nativeEvent as any).input as Record<string, unknown>)
      : undefined;

  if (rawInput) {
    const filePath = stringField(rawInput, ["filePath", "file_path", "file", "notebook_path"]);
    if (filePath) out.filePath = filePath;
    const dirPath = stringField(rawInput, ["path", "cwd", "directory"]);
    if (dirPath) out.path = dirPath;
    const command = stringField(rawInput, ["command", "cmd"]);
    if (command) out.command = command;
    const pattern = stringField(rawInput, ["pattern", "query"]);
    if (pattern) out.pattern = pattern;
    const url = stringField(rawInput, ["url", "uri"]);
    if (url) out.url = url;
    const description = stringField(rawInput, ["description", "task", "prompt"]);
    if (description) out.description = description;
  }

  if (kind === "tool.failure") {
    const err = stringField(nativeEvent, ["error", "errorMessage"]);
    if (err) out.error = err;
  }

  return Object.keys(out).length > 0 ? out : undefined;
}

function payload(kind: string, nativeEvent: ExtensionEvent, ctx: ExtensionContext): RuntimePayload {
  const result: RuntimePayload = { agent: "pi", kind };
  const tool = stringField(nativeEvent, ["toolName", "tool_name", "name"]);
  if (tool) result.tool = tool;
  const toolInput = extractToolInput(kind, nativeEvent);
  if (toolInput) result.toolInput = toolInput;
  const id = sessionId(ctx);
  if (id) result.sessionId = id;
  return result;
}

function endpointUrl(endpoint: string): URL | undefined {
  let url: URL;
  try {
    url = new URL(endpoint);
  } catch {
    return undefined;
  }
  const hostname = url.hostname.replace(/^\[|\]$/g, "");
  if (url.protocol !== "http:") return undefined;
  if (!LOOPBACK_HOSTS.has(hostname)) return undefined;
  if (url.pathname !== EVENTS_PATH) return undefined;
  return url;
}

async function resolveRuntimeTarget(
  forceRefresh = false,
): Promise<{ url: URL; token: string; expiresAt: number } | null> {
  const now = Date.now();
  if (!forceRefresh && cachedTarget && now < cachedTarget.expiresAt) {
    return cachedTarget;
  }
  const [endpoint, token] = await Promise.all([
    readTextAsync(ENDPOINT_PATH),
    readTextAsync(TOKEN_PATH),
  ]);
  const url = endpoint && token ? endpointUrl(endpoint) : undefined;
  if (!url) {
    cachedTarget = null;
    return null;
  }
  cachedTarget = { url, token, expiresAt: now + CREDENTIAL_CACHE_TTL_MS };
  return cachedTarget;
}

function postWithTarget(url: URL, token: string, payload: RuntimePayload): Promise<number> {
  return new Promise((resolve) => {
    const body = JSON.stringify(payload);
    const req = http.request(
      {
        agent: keepAliveAgent,
        hostname: url.hostname,
        port: url.port,
        path: `${url.pathname}${url.search}`,
        method: "POST",
        timeout: TIMEOUT_MS,
        headers: {
          Authorization: `Bearer ${token}`,
          "Content-Type": "application/json",
          "Content-Length": Buffer.byteLength(body),
        },
      },
      (res) => {
        res.resume();
        res.on("end", () => resolve(res.statusCode || 0));
      },
    );
    req.on("error", () => resolve(0));
    req.on("timeout", () => {
      req.destroy();
      resolve(0);
    });
    req.end(body);
  });
}

async function post(payload: RuntimePayload): Promise<boolean> {
  let target = await resolveRuntimeTarget(false);
  if (!target) return false;
  let status = await postWithTarget(target.url, target.token, payload);
  if (status === 0 || status === 401) {
    target = await resolveRuntimeTarget(true);
    if (!target) return false;
    status = await postWithTarget(target.url, target.token, payload);
  }
  return status >= 200 && status < 300;
}

function shouldReport(ctx: ExtensionContext): boolean {
  if (typeof (ctx as any).hasUI === "boolean") return (ctx as any).hasUI;
  return !!(process.stdin && process.stdin.isTTY && process.stdout && process.stdout.isTTY);
}

function send(kind: string, nativeEvent: ExtensionEvent, ctx: ExtensionContext): void {
  if (!shouldReport(ctx)) return;
  post(payload(kind, nativeEvent, ctx)).catch(() => {});
}

async function sendAndDrain(kind: string, nativeEvent: ExtensionEvent, ctx: ExtensionContext): Promise<void> {
  if (!shouldReport(ctx)) return;
  await post(payload(kind, nativeEvent, ctx));
}

export default function copetPiExtension(pi: ExtensionAPI): void {
  pi.on("before_agent_start", (event, ctx) => {
    send("user.prompt", event, ctx);
  });
  pi.on("turn_start", (event, ctx) => {
    const turnIndex = typeof (event as any)?.turnIndex === "number" ? (event as any).turnIndex : 0;
    if (turnIndex > 0) {
      send("thinking", event, ctx);
    }
  });
  pi.on("tool_call", (event, ctx) => {
    send("tool.before", event, ctx);
  });
  pi.on("tool_result", (event, ctx) => {
    const isError = !!(event && (event as any).isError);
    send(isError ? "tool.failure" : "tool.after", event, ctx);
  });
  pi.on("agent_end", (event, ctx) => {
    send("session.stop", event, ctx);
  });
  pi.on("session_shutdown", async (event, ctx) => {
    await sendAndDrain("session.stop", event, ctx);
  });
}
"#
}
