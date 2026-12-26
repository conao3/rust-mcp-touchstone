use crate::{
    report::Report,
    schema::{self, Provider},
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

#[derive(Clone, Copy, Hash, PartialEq, Eq, Debug)]
pub enum Side {
    Client,
    Server,
}
impl Side {
    fn peer(self) -> Self {
        match self {
            Self::Client => Self::Server,
            Self::Server => Self::Client,
        }
    }
}

#[derive(Default, PartialEq)]
enum State {
    #[default]
    Start,
    Negotiating,
    Accepted,
    Ready,
}

struct Pending {
    frame: usize,
    method: String,
    token: Option<Value>,
    progress: Option<f64>,
    cancelled: bool,
    cursor: Option<Value>,
}

#[derive(Default)]
pub struct Audit {
    pub providers: Vec<Provider>,
    pub report: Report,
    pub version: String,
    pub caps: Value,
    client_caps: Value,
    state: State,
    pending: HashMap<(Side, Value), Pending>,
    used: HashSet<(Side, Value)>,
    cursors: HashMap<String, HashSet<Value>>,
    frame: usize,
}

fn id(v: &Value) -> bool {
    v.is_string() || v.is_i64() || v.is_u64()
}
/// Accepts codes defined by JSON-RPC and any code outside its reserved range.
fn error_code(code: i64) -> bool {
    !(-32768..=-32000).contains(&code) || matches!(code, -32700 | -32603..=-32600 | -32099..=-32000)
}
fn info(v: &Value) -> bool {
    v["name"].is_string() && v["version"].is_string()
}

impl Audit {
    pub fn new(providers: Vec<Provider>) -> Self {
        Self {
            providers,
            ..Self::default()
        }
    }
    pub fn finish(&mut self) {
        if self.frame == 0 {
            return;
        }
        if self.state != State::Ready {
            self.report
                .error("MCP010", "session", "incomplete initialize handshake");
        }
        let mut missing: Vec<_> = self.pending.iter().filter(|(_, q)| !q.cancelled).collect();
        missing.sort_by_key(|(_, q)| q.frame);
        for ((side, id), req) in missing {
            self.report.error(
                "MCP005",
                "session",
                format!("missing response to {side:?} {} id {id}", req.method),
            );
        }
    }
    pub fn observe(&mut self, side: Side, v: &Value) {
        self.frame += 1;
        let path = &format!("{side:?}[{}]", self.frame);
        if v["jsonrpc"] != "2.0" || !v.is_object() {
            self.report
                .error("MCP001", path, "expected JSON-RPC 2.0 object");
        }
        if let Some(method) = v.get("method") {
            let Some(method) = method.as_str() else {
                self.report.error("MCP002", path, "method must be a string");
                return;
            };
            if v.get("result").is_some()
                || v.get("error").is_some()
                || v.get("params").is_some_and(|p| !p.is_object())
            {
                self.report
                    .error("MCP002", path, "invalid request envelope or params");
            }
            if v.get("id").is_none() {
                if !method.starts_with("notifications/") {
                    self.report.error("MCP003", path, "request requires id");
                }
                self.notification(side, method, &v["params"], path);
            } else {
                if method.starts_with("notifications/") {
                    self.report
                        .error("MCP003", path, "notification must omit id");
                    return;
                }
                self.request(side, method, v, path);
            }
        } else {
            self.response(side, v, path);
        }
    }

    fn request(&mut self, side: Side, m: &str, v: &Value, path: &str) {
        let key = (side, v["id"].clone());
        if !id(&key.1) || !self.used.insert(key.clone()) {
            self.report
                .error("MCP004", path, "invalid or reused request id");
            return;
        }
        let p = &v["params"];
        if m == "initialize" {
            if side != Side::Client || self.state != State::Start {
                self.report.error("MCP010", path, "unexpected initialize");
            }
            self.state = State::Negotiating;
            self.client_caps = p["capabilities"].clone();
            if p["protocolVersion"].as_str().is_none_or(str::is_empty)
                || !info(&p["clientInfo"])
                || !p["capabilities"].is_object()
            {
                self.report.error(
                    "MCP011",
                    path,
                    "initialize requires protocolVersion, capabilities and clientInfo",
                );
            }
        } else if m != "ping" && self.state != State::Ready {
            self.report
                .error("MCP012", path, "request before notifications/initialized");
        }
        if let Some((cap, _)) = m.split_once('/')
            && matches!(cap, "tools" | "resources" | "prompts")
            && (side != Side::Client || !self.caps[cap].is_object())
        {
            self.report.error(
                "MCP020",
                path,
                format!("{cap} capability not advertised or wrong request direction"),
            );
        }
        let client_cap = match m {
            "sampling/createMessage" => Some("sampling"),
            "roots/list" => Some("roots"),
            "elicitation/create" => Some("elicitation"),
            _ => None,
        };
        if let Some(cap) = client_cap
            && side == Side::Server
            && !self.client_caps[cap].is_object()
        {
            self.report.error(
                "MCP020",
                path,
                format!("{cap} capability not advertised by the client"),
            );
        }
        if m.ends_with("/list") && p.get("cursor").is_some_and(|v| !v.is_string()) {
            self.report.error("MCP021", path, "cursor must be a string");
        }
        let token = p.pointer("/_meta/progressToken").cloned();
        if let Some(t) = &token
            && (!id(t)
                || self
                    .pending
                    .iter()
                    .any(|((s, _), q)| *s == side && q.token.as_ref() == Some(t)))
        {
            self.report
                .error("MCP040", path, "invalid or duplicate active progress token");
        }
        self.pending.insert(
            key,
            Pending {
                frame: self.frame,
                method: m.into(),
                token,
                progress: None,
                cancelled: false,
                cursor: p.get("cursor").cloned(),
            },
        );
    }

    fn notification(&mut self, side: Side, m: &str, p: &Value, path: &str) {
        match m {
            "notifications/tools/list_changed"
            | "notifications/resources/list_changed"
            | "notifications/prompts/list_changed" => {
                let cap = m.split('/').nth(1).unwrap();
                if side != Side::Server || self.caps[cap]["listChanged"] != true {
                    self.report
                        .error("MCP020", path, format!("{cap}.listChanged not enabled"));
                }
            }
            "notifications/initialized" => {
                if side != Side::Client || self.state != State::Accepted {
                    self.report.error(
                        "MCP010",
                        path,
                        "initialized must follow initialize response",
                    );
                } else {
                    self.state = State::Ready;
                }
            }
            "notifications/cancelled" => {
                match self.pending.get_mut(&(side, p["requestId"].clone())) {
                    Some(q) if q.method != "initialize" && !q.cancelled => q.cancelled = true,
                    _ => self
                        .report
                        .error("MCP041", path, "invalid cancellation target"),
                }
            }
            "notifications/progress" => {
                let token = &p["progressToken"];
                let q = self.pending.iter_mut().find(|((s, _), q)| {
                    *s == side.peer() && !q.cancelled && q.token.as_ref() == Some(token)
                });
                if let (Some((_, q)), Some(n)) = (q, p["progress"].as_f64()) {
                    if q.progress.is_some_and(|last| n <= last)
                        || p.get("total")
                            .is_some_and(|t| t.as_f64().is_none_or(|t| t < n))
                    {
                        self.report.error(
                            "MCP042",
                            path,
                            "progress must increase and stay within total",
                        );
                    }
                    q.progress = Some(n);
                } else {
                    self.report.error(
                        "MCP040",
                        path,
                        "unknown progress token or missing numeric progress",
                    );
                }
            }
            _ => {}
        }
    }

    fn response(&mut self, side: Side, v: &Value, path: &str) {
        let error = v.get("error");
        if error.is_some() == v.get("result").is_some()
            || v.get("params").is_some()
            || error.is_none() && !v["result"].is_object()
        {
            self.report.error(
                "MCP006",
                path,
                "response needs exactly one result or error object",
            );
        }
        if let Some(e) = error
            && (!e["message"].is_string() || !e["code"].as_i64().is_some_and(error_code))
        {
            self.report
                .error("MCP007", path, "invalid JSON-RPC error code or message");
        }
        let Some(q) = self.pending.remove(&(side.peer(), v["id"].clone())) else {
            self.report.error("MCP005", path, "unmatched response id");
            return;
        };
        if q.cancelled {
            self.report
                .warn("MCP041", path, "response after cancellation");
        }
        if let Some(e) = error {
            if e["code"] == -32601
                && matches!(
                    q.method.as_str(),
                    "tools/list" | "tools/call" | "resources/list" | "prompts/list"
                )
            {
                self.report
                    .error("MCP020", path, "advertised method unavailable");
            }
            return;
        }
        let result = &v["result"];
        match q.method.as_str() {
            "initialize" => {
                self.version = result["protocolVersion"]
                    .as_str()
                    .unwrap_or_default()
                    .into();
                self.caps = result["capabilities"].clone();
                if !VERSIONS.contains(&self.version.as_str())
                    || !self.caps.is_object()
                    || !info(&result["serverInfo"])
                {
                    self.report.error(
                        "MCP011",
                        path,
                        "unsupported protocolVersion or invalid capabilities/serverInfo",
                    );
                }
                for cap in ["tools", "resources", "prompts"] {
                    if self.caps.get(cap).is_some_and(|c| {
                        !c.is_object() || c.get("listChanged").is_some_and(|b| !b.is_boolean())
                    }) {
                        self.report.error(
                            "MCP020",
                            path,
                            format!("invalid {cap} capability or listChanged flag"),
                        );
                    }
                }
                self.state = State::Accepted;
            }
            "tools/list" | "resources/list" | "prompts/list" => {
                let kind = q.method.split_once('/').unwrap().0;
                let cursors = self.cursors.entry(kind.into()).or_default();
                if q.cursor.is_none() {
                    cursors.clear();
                }
                if let Some(c) = result.get("nextCursor")
                    && (!c.is_string()
                        || Some(c) == q.cursor.as_ref()
                        || !cursors.insert(c.clone()))
                {
                    self.report
                        .error("MCP021", path, "invalid or repeated nextCursor");
                }
                if let Some(items) = result[kind].as_array() {
                    for (i, item) in items.iter().enumerate() {
                        let at = format!("{path}.{kind}[{i}]");
                        if kind == "tools" {
                            schema::tool(item, &at, &self.providers, &mut self.report);
                        } else if !item["name"].is_string()
                            || kind == "resources" && !item["uri"].is_string()
                        {
                            self.report.error("MCP030", &at, "invalid list entry");
                        }
                    }
                } else {
                    self.report
                        .error("MCP030", path, format!("expected {kind} array"));
                }
            }
            "tools/call"
                if result.get("isError").is_some_and(|v| !v.is_boolean())
                    || result["content"]
                        .as_array()
                        .is_none_or(|a| !a.iter().all(content)) =>
            {
                self.report.error(
                    "MCP032",
                    path,
                    "expected boolean isError when present and valid content blocks",
                );
            }
            _ => {}
        }
    }
}

fn content(v: &Value) -> bool {
    match v["type"].as_str() {
        Some("text") => v["text"].is_string(),
        Some("image" | "audio") => v["data"].is_string() && v["mimeType"].is_string(),
        Some("resource") => {
            v["resource"]["uri"].is_string()
                && (v["resource"]["text"].is_string() ^ v["resource"]["blob"].is_string())
        }
        Some("resource_link") => v["uri"].is_string() && v["name"].is_string(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{Audit, Side::*, VERSIONS};
    use crate::report::Format;
    use serde_json::json;

    fn session() -> Audit {
        let mut a = Audit::default();
        let info = json!({"name":"test","version":"1"});
        a.observe(Client,&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{},"clientInfo":info,"protocolVersion":VERSIONS[0]}}));
        a.observe(Server,&json!({"jsonrpc":"2.0","id":1,"result":{"capabilities":{"tools":{}},"serverInfo":info,"protocolVersion":VERSIONS[0]}}));
        a.observe(
            Client,
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        );
        assert_eq!(a.report.errors, 0);
        a
    }

    #[test]
    fn directional_ids_and_cancellation() {
        let mut a = session();
        let request =
            json!({"jsonrpc":"2.0","id":2,"method":"ping","params":{"_meta":{"progressToken":0}}});
        a.observe(Client, &request);
        a.observe(Server, &request);
        let progress = json!({"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":0,"progress":1}});
        a.observe(Server, &progress);
        a.observe(
            Client,
            &json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}),
        );
        a.observe(Client, &json!({"jsonrpc":"2.0","id":2,"result":{}}));
        a.finish();
        assert_eq!(a.report.errors, 0);
        a.observe(Server, &progress);
        a.observe(Client, &request);
        assert_eq!(a.report.errors, 2);
    }

    #[test]
    fn malformed_responses_and_capability_mismatch() {
        let mut a = session();
        a.observe(
            Client,
            &json!({"jsonrpc":"2.0","id":2,"method":"resources/list"}),
        );
        a.observe(
            Server,
            &json!({"jsonrpc":"2.0","id":3,"result":{},"error":{"code":42}}),
        );
        a.finish();
        let text = a.report.render(Format::Text, "stdio");
        for id in ["MCP005", "MCP006", "MCP007", "MCP020"] {
            assert!(text.contains(id), "{text}");
        }
    }
    #[test]
    fn recurring_cursors_and_stalled_progress() {
        let mut a = session();
        for i in 2..=3 {
            let mut params = json!({"_meta":{"progressToken":"job"}});
            if i == 3 {
                params["cursor"] = json!("again");
            }
            a.observe(
                Client,
                &json!({"jsonrpc":"2.0","id":i,"method":"tools/list","params":params}),
            );
            for _ in 0..2 {
                a.observe(Server,&json!({"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":"job","progress":1}}));
            }
            a.observe(
                Server,
                &json!({"jsonrpc":"2.0","id":i,"result":{"tools":[],"nextCursor":"again"}}),
            );
        }
        assert_eq!(a.report.errors, 3);
    }

    #[test]
    fn error_codes_outside_the_reserved_range() {
        for (code, errors) in [
            (json!(1001), 0),
            (json!(-31999), 0),
            (json!(-32769), 0),
            (json!(-32000), 0),
            (json!(-32700), 0),
            (json!(-32768), 1),
            (json!(-32100), 1),
            (json!(1.5), 1),
            (json!("1001"), 1),
        ] {
            let mut a = session();
            a.observe(Client, &json!({"jsonrpc":"2.0","id":2,"method":"ping"}));
            a.observe(
                Server,
                &json!({"jsonrpc":"2.0","id":2,"error":{"code":code,"message":"failed"}}),
            );
            assert_eq!(a.report.errors, errors, "{code}");
        }
    }

    #[test]
    fn server_requests_need_client_capabilities() {
        for (method, cap) in [
            ("sampling/createMessage", "sampling"),
            ("roots/list", "roots"),
            ("elicitation/create", "elicitation"),
        ] {
            let mut a = session();
            a.observe(Server, &json!({"jsonrpc":"2.0","id":1,"method":method}));
            let text = a.report.render(Format::Text, "stdio");
            assert!(a.report.errors == 1 && text.contains("MCP020"), "{text}");
            a.client_caps = json!({cap:{}});
            a.observe(Server, &json!({"jsonrpc":"2.0","id":2,"method":method}));
            assert_eq!(a.report.errors, 1);
        }
    }

    #[test]
    fn missing_responses_follow_request_order() {
        let mut a = session();
        for id in (2..20).rev() {
            a.observe(Client, &json!({"jsonrpc":"2.0","id":id,"method":"ping"}));
        }
        a.finish();
        let text = a.report.render(Format::Text, "stdio");
        let ids: Vec<u64> = text
            .lines()
            .filter_map(|l| l.split_once(" id ")?.1.parse().ok())
            .collect();
        assert_eq!(ids, (2..20).rev().collect::<Vec<_>>());
    }
}
