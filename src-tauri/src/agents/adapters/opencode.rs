use std::{
    env, fs,
    path::{Path, PathBuf},
};

use serde_json::{json, Value};

use super::super::{
    agents_now_ms_for_marker, read_json_object_optional, write_atomic, write_json_atomic,
    AdapterError, AdapterStatus, AgentManager, CliAdapter, COPET_MARKER,
};

pub(super) static ADAPTER: OpenCodeAdapter = OpenCodeAdapter;

const MARKER_FILE: &str = ".copet-managed.json";
const PLUGIN_FILE: &str = "index.js";
const LEGACY_PLUGIN_ENTRY: &str = "./plugins/copet.js";

pub(super) struct OpenCodeAdapter;

impl CliAdapter for OpenCodeAdapter {
    fn id(&self) -> &'static str {
        "opencode"
    }

    fn display_name(&self) -> &'static str {
        "OpenCode"
    }

    fn config_path(&self, home: &Path) -> PathBuf {
        plugin_dir(home).join(PLUGIN_FILE)
    }

    fn inspect_status(
        &self,
        _manager: &AgentManager,
        config_path: &Path,
    ) -> Result<AdapterStatus, AdapterError> {
        let Some(dir) = config_path.parent() else {
            return Ok(AdapterStatus::NotInstalled);
        };
        let config_dir = dir
            .parent()
            .and_then(Path::parent)
            .unwrap_or_else(|| Path::new(""));
        let legacy_plugin = config_dir.join("plugins").join("copet.js");
        let has_legacy_file = legacy_plugin
            .is_file()
            .then(|| fs::read_to_string(&legacy_plugin).ok())
            .flatten()
            .is_some_and(|content| content.contains(COPET_MARKER));
        let has_legacy_json_entry =
            has_legacy_opencode_json_entry(&config_dir.join("opencode.json"));

        if is_symlink(dir) {
            return Ok(AdapterStatus::NotInstalled);
        }

        if is_managed_marker(&read_json_if_present(&dir.join(MARKER_FILE))) {
            if is_current_plugin_source(config_path) && !has_legacy_file && !has_legacy_json_entry {
                return Ok(AdapterStatus::Healthy);
            }
            return Ok(AdapterStatus::Unhealthy {
                reason: "OpenCode plugin source or legacy config entry needs repair".to_string(),
                user_disabled: false,
            });
        }

        if has_legacy_file || has_legacy_json_entry {
            return Ok(AdapterStatus::Unhealthy {
                reason: "Legacy OpenCode V1 plugin needs migration to V2 directory layout"
                    .to_string(),
                user_disabled: false,
            });
        }

        Ok(AdapterStatus::NotInstalled)
    }

    fn install(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let dir = plugin_dir(manager.home());
        if is_symlink(&dir) {
            return Err(AdapterError::UnmanagedOpenCodePlugin(dir));
        }
        if dir.exists() && !is_managed_marker(&read_json_if_present(&dir.join(MARKER_FILE))) {
            return Err(AdapterError::UnmanagedOpenCodePlugin(dir));
        }

        fs::create_dir_all(&dir)?;
        write_atomic(&dir.join(PLUGIN_FILE), plugin_source().as_bytes())?;
        write_json_atomic(&dir.join(MARKER_FILE), &marker_json())?;

        cleanup_legacy_v1_artifacts(manager, self.id())?;
        Ok(())
    }

    fn uninstall(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let dir = plugin_dir(manager.home());
        if is_symlink(&dir) {
            return Err(AdapterError::UnmanagedOpenCodePluginRemoval(dir));
        }
        if dir.exists() {
            if !is_managed_marker(&read_json_if_present(&dir.join(MARKER_FILE))) {
                return Err(AdapterError::UnmanagedOpenCodePluginRemoval(dir));
            }
            fs::remove_dir_all(&dir)?;
        }

        cleanup_legacy_v1_artifacts(manager, self.id())?;
        Ok(())
    }

    fn executable_names(&self) -> &'static [&'static str] {
        &["opencode"]
    }

    fn desktop_bundle_candidates(&self, _home: &Path, app_roots: &[PathBuf]) -> Vec<PathBuf> {
        let mut candidates = Vec::new();
        for root in app_roots {
            candidates.push(root.join("OpenCode.app"));
            candidates.push(root.join("Programs").join("OpenCode").join("OpenCode.exe"));
        }
        candidates
    }
}

fn opencode_config_dir(home: &Path) -> PathBuf {
    if let Some(path) = env::var_os("OPENCODE_CONFIG_DIR").filter(|value| !value.is_empty()) {
        return PathBuf::from(path);
    }
    if let Some(path) = env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(path).join("opencode");
    }
    home.join(".config").join("opencode")
}

fn plugin_dir(home: &Path) -> PathBuf {
    opencode_config_dir(home).join("plugins").join("copet")
}

fn cleanup_legacy_v1_artifacts(
    manager: &AgentManager,
    adapter_id: &str,
) -> Result<(), AdapterError> {
    let config_dir = opencode_config_dir(manager.home());
    let legacy_plugin = config_dir.join("plugins").join("copet.js");
    if legacy_plugin.is_file() {
        if let Ok(content) = fs::read_to_string(&legacy_plugin) {
            if content.contains(COPET_MARKER) {
                manager.backup_file(adapter_id, &legacy_plugin)?;
                fs::remove_file(&legacy_plugin)?;
            }
        }
    }

    let opencode_json = config_dir.join("opencode.json");
    if opencode_json.is_file() {
        if let Ok(Some(mut value)) = read_json_object_optional(&opencode_json) {
            let mut changed = false;
            let mut remove_plugin_key = false;
            if let Some(plugins) = value.get_mut("plugin").and_then(Value::as_array_mut) {
                let before = plugins.len();
                plugins.retain(|entry| entry.as_str() != Some(LEGACY_PLUGIN_ENTRY));
                changed = plugins.len() != before;
                remove_plugin_key = changed && plugins.is_empty();
            }
            if remove_plugin_key {
                if let Some(obj) = value.as_object_mut() {
                    obj.remove("plugin");
                }
            }
            if changed {
                manager.backup_file(adapter_id, &opencode_json)?;
                write_json_atomic(&opencode_json, &value)?;
            }
        }
    }

    Ok(())
}

fn has_legacy_opencode_json_entry(path: &Path) -> bool {
    read_json_object_optional(path)
        .ok()
        .flatten()
        .and_then(|value| {
            value
                .get("plugin")
                .and_then(Value::as_array)
                .map(|plugins| {
                    plugins
                        .iter()
                        .any(|entry| entry.as_str() == Some(LEGACY_PLUGIN_ENTRY))
                })
        })
        .unwrap_or(false)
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
            && value.get("integration").and_then(Value::as_str) == Some("opencode")
            && value.get("managed").and_then(Value::as_bool) == Some(true)
    })
}

fn is_current_plugin_source(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|source| source == plugin_source())
}

fn marker_json() -> Value {
    json!({
        "app": "copet",
        "integration": "opencode",
        "managed": true,
        "version": 2,
        "installedAtMs": agents_now_ms_for_marker()
    })
}

fn plugin_source() -> &'static str {
    r#"// copet-managed-hook
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";

const EVENTS_PATH = "/v1/events";
const LOOPBACK_HOSTS = new Set(["127.0.0.1", "localhost", "::1"]);
const TIMEOUT_MS = 200;
const CREDENTIAL_CACHE_TTL_MS = 5000;
const keepAliveAgent = new http.Agent({ keepAlive: true, maxSockets: 2, keepAliveMsecs: 10000 });
let cachedTarget = null;

function endpointUrl(endpoint) {
  let url;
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

async function resolveRuntimeTarget(forceRefresh = false) {
  const now = Date.now();
  if (!forceRefresh && cachedTarget && now < cachedTarget.expiresAt) {
    return cachedTarget;
  }
  const runtime = process.env.COPET_RUNTIME_DIR || path.join(os.homedir(), ".copet", "runtime");
  try {
    const [endpointRaw, tokenRaw] = await Promise.all([
      fs.promises.readFile(path.join(runtime, "event-endpoint"), "utf8"),
      fs.promises.readFile(path.join(runtime, "event-token"), "utf8"),
    ]);
    const endpoint = endpointRaw.trim();
    const token = tokenRaw.trim();
    const url = endpoint && token ? endpointUrl(endpoint) : undefined;
    if (!url) {
      cachedTarget = null;
      return null;
    }
    cachedTarget = { url, token, expiresAt: now + CREDENTIAL_CACHE_TTL_MS };
    return cachedTarget;
  } catch {
    cachedTarget = null;
    return null;
  }
}

function postJson(url, token, payload) {
  return new Promise((resolve) => {
    const body = JSON.stringify(payload);
    const request = http.request(
      {
        agent: keepAliveAgent,
        hostname: url.hostname,
        port: url.port || 80,
        path: `${url.pathname}${url.search}`,
        method: "POST",
        timeout: TIMEOUT_MS,
        headers: {
          Authorization: `Bearer ${token}`,
          "Content-Type": "application/json",
          "Content-Length": Buffer.byteLength(body),
        },
      },
      (response) => {
        response.resume();
        response.on("end", () => resolve(response.statusCode || 0));
      },
    );
    request.on("error", () => resolve(0));
    request.on("timeout", () => {
      request.destroy();
      resolve(0);
    });
    request.end(body);
  });
}

function normalizeToolInput(input) {
  if (!input || typeof input !== "object") return undefined;
  const out = {};
  for (const key of ["filePath", "file_path", "path", "command", "pattern", "url", "description", "subject", "prompt"]) {
    const val = input[key];
    if (typeof val === "string" && val.trim()) {
      const normalizedKey = key === "file_path" ? "filePath" : key === "prompt" ? "subject" : key;
      out[normalizedKey] = val.trim();
    }
  }
  return Object.keys(out).length > 0 ? out : undefined;
}

function sanitizePromptText(raw) {
  if (typeof raw !== "string") return undefined;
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

function extractPromptText(event) {
  if (!event || typeof event !== "object") return undefined;
  if (typeof event.prompt === "string" && event.prompt.trim()) return sanitizePromptText(event.prompt);
  if (typeof event.text === "string" && event.text.trim()) return sanitizePromptText(event.text);
  if (Array.isArray(event.parts)) {
    for (const part of event.parts) {
      if (part && part.type === "text" && typeof part.text === "string" && part.text.trim()) {
        const cleaned = sanitizePromptText(part.text);
        if (cleaned) return cleaned;
      }
    }
  }
  return undefined;
}

async function post(kind, tool, toolInput, sessionId) {
  let target = await resolveRuntimeTarget(false);
  if (!target) return;
  const payload = { agent: "opencode", kind };
  if (tool) payload.tool = tool;
  if (toolInput) payload.toolInput = toolInput;
  if (sessionId) payload.sessionId = sessionId;
  const status = await postJson(target.url, target.token, payload);
  if (status === 0 || status === 401) {
    target = await resolveRuntimeTarget(true);
    if (target) {
      await postJson(target.url, target.token, payload);
    }
  }
}

/** @type {import("@opencode/plugin").Plugin.Definition} */
export default {
  id: "copet",
  async setup(ctx) {
    const controller = new AbortController();

    if (ctx?.session?.hook) {
      await ctx.session.hook("prompt", async (event) => {
        const subject = extractPromptText(event);
        await post("user.prompt", undefined, subject ? { subject } : undefined, event?.sessionID);
      });
      await ctx.session.hook("context", async (event) => {
        await post("thinking", undefined, undefined, event?.sessionID);
      });
    }

    if (ctx?.tool?.hook) {
      await ctx.tool.hook("execute.before", async (event) => {
        const toolName = event?.tool || event?.name;
        await post("tool.before", toolName, normalizeToolInput(event?.input || event?.args), event?.sessionID);
      });
      await ctx.tool.hook("execute.after", async (event) => {
        const toolName = event?.tool || event?.name;
        const isError = event?.status === "error" || event?.isError === true || Boolean(event?.error);
        const toolInput = normalizeToolInput(event?.input || event?.args) || {};
        if (isError && typeof event?.error === "string" && event.error.trim()) {
          toolInput.error = event.error.trim();
        }
        await post(
          isError ? "tool.failure" : "tool.after",
          toolName,
          Object.keys(toolInput).length > 0 ? toolInput : undefined,
          event?.sessionID,
        );
      });
    }

    if (ctx?.permission?.hook) {
      await ctx.permission.hook("evaluate", async (event) => {
        await post("permission.waiting", undefined, undefined, event?.sessionID);
      });
    }

    if (ctx?.event?.subscribe) {
      void (async () => {
        try {
          for await (const raw of ctx.event.subscribe({ signal: controller.signal })) {
            const evt = raw?.event || raw;
            const type = evt?.type;
            const sid = evt?.properties?.sessionID || evt?.sessionID;
            if (type === "session.idle") {
              await post("session.stop", undefined, undefined, sid);
            } else if (type === "session.error") {
              const err = evt?.properties?.error?.message || evt?.error;
              await post(
                "session.error",
                undefined,
                typeof err === "string" && err.trim() ? { subject: err.trim() } : undefined,
                sid,
              );
            }
          }
        } catch {
          // Subscription aborted on unload
        }
      })();
    }

    return () => {
      controller.abort();
      keepAliveAgent.destroy();
    };
  },
};
"#
}
