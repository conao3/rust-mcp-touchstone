use crate::{
    report::Report,
    schema::{self, Provider},
};
use jsonschema::Validator;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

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
    uri: Option<String>,
    /// Schema for the structured tool result or accepted elicitation content.
    expects: Option<Arc<Validator>>,
}

#[derive(Default)]
pub struct Audit {
    pub providers: Vec<Provider>,
    pub report: Report,
    pub version: String,
    pub caps: Value,
    pub client_caps: Value,
    outputs: HashMap<String, Arc<Validator>>,
    /// Subscribed URIs, true once the server has confirmed the subscription.
    subscriptions: HashMap<String, bool>,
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
    /// Whether the session negotiated structured tool output and elicitation.
    pub fn structured(&self) -> bool {
        self.version == "2025-06-18"
    }
    pub fn finish(&mut self) {
        if self.frame == 0 {
            return;
        }
        self.report.check(&["MCP005", "MCP010"]);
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
        self.report.check(&["MCP001"]);
        if v["jsonrpc"] != "2.0" || !v.is_object() {
            self.report
                .error("MCP001", path, "expected JSON-RPC 2.0 object");
        }
        if let Some(method) = v.get("method") {
            self.report.check(&["MCP002", "MCP003"]);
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
        self.report.check(&["MCP004"]);
        let key = (side, v["id"].clone());
        if !id(&key.1) || !self.used.insert(key.clone()) {
            self.report
                .error("MCP004", path, "invalid or reused request id");
            return;
        }
        let p = &v["params"];
        if m == "initialize" {
            self.report.check(&["MCP010", "MCP011", "MCP020"]);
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
            if self
                .client_caps
                .get("elicitation")
                .is_some_and(|c| !c.is_object())
            {
                self.report
                    .error("MCP020", path, "invalid elicitation capability");
            }
        } else if m != "ping" {
            self.report.check(&["MCP012"]);
            if self.state != State::Ready {
                self.report
                    .error("MCP012", path, "request before notifications/initialized");
            }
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
        if client_cap.is_some() || m.contains('/') {
            self.report.check(&["MCP020"]);
        }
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
        let mut uri = None;
        let mut expects = None;
        match m {
            "tools/call" => {
                expects = p["name"]
                    .as_str()
                    .and_then(|n| self.outputs.get(n))
                    .cloned();
            }
            "elicitation/create" => expects = self.elicitation(side, p, path),
            "resources/subscribe" | "resources/unsubscribe" => uri = self.subscription(m, p, path),
            _ => {}
        }
        let token = p.pointer("/_meta/progressToken").cloned();
        if token.is_some() {
            self.report.check(&["MCP040"]);
        }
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
                uri,
                expects,
            },
        );
    }

    fn elicitation(&mut self, side: Side, p: &Value, path: &str) -> Option<Arc<Validator>> {
        if side != Side::Server || !self.structured() {
            self.report.error(
                "MCP020",
                path,
                "elicitation is a server request that requires 2025-06-18",
            );
            return None;
        }
        self.report.check(&["MCP060"]);
        let schema = &p["requestedSchema"];
        let validator = form(schema)
            .then(|| jsonschema::validator_for(schema).ok())
            .flatten();
        if !p["message"].is_string() || validator.is_none() {
            self.report.error(
                "MCP060",
                path,
                "elicitation requires a message and a flat requestedSchema of primitive properties",
            );
        }
        validator.map(Arc::new)
    }

    fn subscription(&mut self, m: &str, p: &Value, path: &str) -> Option<String> {
        self.report.check(&["MCP070"]);
        if self.caps["resources"].is_object() && self.caps["resources"]["subscribe"] != true {
            self.report
                .error("MCP020", path, "resources.subscribe not enabled");
        }
        let Some(uri) = p["uri"].as_str() else {
            self.report
                .error("MCP070", path, format!("{m} requires a uri string"));
            return None;
        };
        if m == "resources/subscribe" {
            self.subscriptions.entry(uri.into()).or_default();
        }
        Some(uri.into())
    }

    fn notification(&mut self, side: Side, m: &str, p: &Value, path: &str) {
        match m {
            "notifications/tools/list_changed"
            | "notifications/resources/list_changed"
            | "notifications/prompts/list_changed" => {
                self.report.check(&["MCP020"]);
                let cap = m.split('/').nth(1).unwrap();
                if cap == "tools" {
                    // Calls may already be answered by a replaced definition.
                    self.outputs.clear();
                    self.pending.values_mut().for_each(|q| q.expects = None);
                }
                if side != Side::Server || self.caps[cap]["listChanged"] != true {
                    self.report
                        .error("MCP020", path, format!("{cap}.listChanged not enabled"));
                }
            }
            "notifications/resources/updated" => {
                self.report.check(&["MCP020", "MCP071"]);
                if side != Side::Server || self.caps["resources"]["subscribe"] != true {
                    self.report
                        .error("MCP020", path, "resources.subscribe not enabled");
                } else if !p["uri"]
                    .as_str()
                    .is_some_and(|uri| self.subscriptions.keys().any(|s| covers(s, uri)))
                {
                    self.report
                        .error("MCP071", path, "update for a resource without subscription");
                }
            }
            "notifications/initialized" => {
                self.report.check(&["MCP010"]);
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
                self.report.check(&["MCP041"]);
                match self.pending.get_mut(&(side, p["requestId"].clone())) {
                    Some(q) if q.method != "initialize" && !q.cancelled => q.cancelled = true,
                    _ => self
                        .report
                        .error("MCP041", path, "invalid cancellation target"),
                }
            }
            "notifications/progress" => {
                self.report.check(&["MCP040", "MCP042"]);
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
        self.report.check(&["MCP005", "MCP006"]);
        let error = v.get("error");
        if error.is_some() {
            self.report.check(&["MCP007"]);
        }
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
            if q.method == "resources/subscribe"
                && let Some(uri) = &q.uri
                && self.subscriptions.get(uri) == Some(&false)
            {
                self.subscriptions.remove(uri);
            }
            return;
        }
        let result = &v["result"];
        match q.method.as_str() {
            "initialize" => {
                self.report.check(&["MCP011", "MCP020"]);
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
                if self.caps["resources"]
                    .get("subscribe")
                    .is_some_and(|b| !b.is_boolean())
                {
                    self.report
                        .error("MCP020", path, "invalid resources.subscribe flag");
                }
                self.state = State::Accepted;
            }
            "tools/list" | "resources/list" | "prompts/list" => {
                self.report.check(&["MCP021", "MCP030"]);
                let kind = q.method.split_once('/').unwrap().0;
                if kind == "tools" && q.cursor.is_none() {
                    self.outputs.clear();
                }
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
                            if self.structured()
                                && let Some(schema) = schema::output(item, &at, &mut self.report)
                                && let Some(name) = item["name"].as_str()
                            {
                                self.outputs.insert(name.into(), Arc::new(schema));
                            }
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
            "tools/call" => {
                self.report.check(&["MCP032"]);
                if result.get("isError").is_some_and(|v| !v.is_boolean())
                    || result["content"]
                        .as_array()
                        .is_none_or(|a| !a.iter().all(content))
                {
                    self.report.error(
                        "MCP032",
                        path,
                        "expected boolean isError when present and valid content blocks",
                    );
                }
                if self.structured() {
                    self.structured_result(q.expects.as_deref(), result, path);
                }
            }
            "elicitation/create" => self.elicited(q.expects.as_deref(), result, path),
            "resources/subscribe" => {
                if let Some(uri) = q.uri {
                    self.subscriptions.insert(uri, true);
                }
            }
            "resources/unsubscribe" => {
                if let Some(uri) = q.uri {
                    self.subscriptions.remove(&uri);
                }
            }
            _ => {}
        }
    }

    fn structured_result(&mut self, schema: Option<&Validator>, result: &Value, path: &str) {
        let schema = schema.filter(|_| result["isError"] != true);
        let Some(value) = result.get("structuredContent") else {
            if schema.is_some() {
                self.report.error(
                    "MCP034",
                    path,
                    "outputSchema requires structuredContent in the result",
                );
            }
            return;
        };
        self.report.check(&["MCP034", "MCP035"]);
        if !value.is_object() {
            self.report
                .error("MCP034", path, "structuredContent must be an object");
        } else if let Some(e) = schema.and_then(|s| s.iter_errors(value).next()) {
            self.report.error(
                "MCP034",
                path,
                format!("structuredContent{}: {e}", e.instance_path()),
            );
        }
        let repeated = result["content"].as_array().is_some_and(|blocks| {
            blocks
                .iter()
                .filter_map(|b| b["text"].as_str())
                .any(|t| serde_json::from_str::<Value>(t).is_ok_and(|t| t == *value))
        });
        if !repeated {
            self.report.warn(
                "MCP035",
                path,
                "repeat structuredContent as JSON in a text block",
            );
        }
    }

    fn elicited(&mut self, schema: Option<&Validator>, result: &Value, path: &str) {
        self.report.check(&["MCP061"]);
        let content = result.get("content");
        match result["action"].as_str() {
            Some("accept") => {
                let empty = json!({});
                let content = content.unwrap_or(&empty);
                if !content.is_object() {
                    self.report
                        .error("MCP061", path, "accepted content must be an object");
                } else if let Some(e) = schema.and_then(|s| s.iter_errors(content).next()) {
                    self.report
                        .error("MCP061", path, format!("content{}: {e}", e.instance_path()));
                }
            }
            Some("decline" | "cancel") => {
                if content.is_some() {
                    self.report
                        .warn("MCP061", path, "omit content unless action is accept");
                }
            }
            _ => self
                .report
                .error("MCP061", path, "action must be accept, decline or cancel"),
        }
    }
}

/// Whether an update for `uri` belongs to the subscribed resource or one below it.
fn covers(subscribed: &str, uri: &str) -> bool {
    uri.strip_prefix(subscribed).is_some_and(|rest| {
        rest.is_empty() || subscribed.ends_with('/') || rest.starts_with(['/', '?', '#'])
    })
}

/// Accepts the restricted elicitation schema: an object with primitive properties only.
fn form(v: &Value) -> bool {
    let Some(properties) = v["properties"].as_object() else {
        return false;
    };
    v["type"] == "object"
        && v.get("required").is_none_or(|r| {
            r.as_array().is_some_and(|r| {
                r.iter()
                    .all(|k| k.as_str().is_some_and(|k| properties.contains_key(k)))
            })
        })
        && properties.values().all(|p| match p["type"].as_str() {
            Some("string") => {
                p.get("format").is_none_or(|f| {
                    matches!(f.as_str(), Some("email" | "uri" | "date" | "date-time"))
                }) && p
                    .get("enum")
                    .is_none_or(|e| e.as_array().is_some_and(|e| e.iter().all(Value::is_string)))
            }
            Some("number" | "integer" | "boolean") => true,
            _ => false,
        })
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
    use serde_json::{Value, json};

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
            let params =
                json!({"message":"Name?","requestedSchema":{"type":"object","properties":{}}});
            a.observe(
                Server,
                &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
            );
            let text = a.report.render(Format::Text, "stdio");
            assert!(a.report.errors == 1 && text.contains("MCP020"), "{text}");
            a.client_caps = json!({cap:{}});
            a.observe(
                Server,
                &json!({"jsonrpc":"2.0","id":2,"method":method,"params":params}),
            );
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

    fn exchange(
        a: &mut Audit,
        from: super::Side,
        id: u32,
        method: &str,
        params: Value,
        result: Value,
    ) {
        a.observe(
            from,
            &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        );
        a.observe(
            from.peer(),
            &json!({"jsonrpc":"2.0","id":id,"result":result}),
        );
    }

    #[test]
    fn structured_content_follows_the_listed_output_schema() {
        let text = |t: &str| json!([{"type":"text","text":t}]);
        for (result, rule) in [
            (
                json!({"content":text("{\"n\":1}"),"structuredContent":{"n":1}}),
                "",
            ),
            (json!({"content":text("failed"),"isError":true}), ""),
            (
                json!({"content":text("1"),"structuredContent":{"n":1}}),
                "warning MCP035",
            ),
            (
                json!({"content":text("{\"n\":\"1\"}"),"structuredContent":{"n":"1"}}),
                "error MCP034",
            ),
            (
                json!({"content":text("[1]"),"structuredContent":[1]}),
                "error MCP034",
            ),
            (json!({"content":text("1")}), "error MCP034"),
        ] {
            let mut a = session();
            let tools = json!([{"name":"count","inputSchema":{"type":"object"},"outputSchema":{
                "type":"object","properties":{"n":{"type":"integer"}},"required":["n"]}}]);
            exchange(
                &mut a,
                Client,
                2,
                "tools/list",
                json!({}),
                json!({"tools":tools}),
            );
            exchange(
                &mut a,
                Client,
                3,
                "tools/call",
                json!({"name":"count"}),
                result,
            );
            let out = a.report.render(Format::Text, "stdio");
            let expected = if rule.is_empty() { 1 } else { 2 };
            assert!(
                out.contains(rule) && out.lines().count() == expected,
                "{out}"
            );
        }
    }

    #[test]
    fn stale_output_schemas_are_dropped() {
        let mut a = session();
        a.caps = json!({"tools":{"listChanged":true}});
        let tools =
            json!([{"name":"t","inputSchema":{"type":"object"},"outputSchema":{"type":"object"}}]);
        exchange(
            &mut a,
            Client,
            2,
            "tools/list",
            json!({}),
            json!({"tools":tools}),
        );
        a.observe(
            Server,
            &json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}),
        );
        exchange(
            &mut a,
            Client,
            3,
            "tools/call",
            json!({"name":"t"}),
            json!({"content":[]}),
        );
        assert_eq!(a.report.errors, 0);
    }

    #[test]
    fn elicitation_requests_and_results() {
        let form = |p: Value| json!({"message":"Age?","requestedSchema":{"type":"object","properties":{"age":p},"required":["age"]}});
        let age = form(json!({"type":"integer"}));
        let declined = json!({"action":"decline"});
        for (params, result, rule) in [
            (
                age.clone(),
                json!({"action":"accept","content":{"age":3}}),
                "",
            ),
            (age.clone(), declined.clone(), ""),
            (age.clone(), json!({"action":"cancel"}), ""),
            (
                age.clone(),
                json!({"action":"cancel","content":{}}),
                "warning MCP061",
            ),
            (
                age.clone(),
                json!({"action":"accept","content":{"age":"3"}}),
                "error MCP061",
            ),
            (age.clone(), json!({"action":"accept"}), "error MCP061"),
            (age.clone(), json!({"action":"reject"}), "error MCP061"),
            (
                form(json!({"type":"object"})),
                declined.clone(),
                "error MCP060",
            ),
            (
                form(json!({"type":"string","format":"ipv4"})),
                declined.clone(),
                "error MCP060",
            ),
            (
                json!({"requestedSchema":age["requestedSchema"]}),
                declined.clone(),
                "error MCP060",
            ),
        ] {
            let mut a = session();
            a.client_caps = json!({"elicitation":{}});
            exchange(&mut a, Server, 1, "elicitation/create", params, result);
            let out = a.report.render(Format::Text, "stdio");
            let expected = if rule.is_empty() { 1 } else { 2 };
            assert!(
                out.contains(rule) && out.lines().count() == expected,
                "{out}"
            );
        }
        let mut a = session();
        a.client_caps = json!({"elicitation":{}});
        a.version = "2025-03-26".into();
        exchange(&mut a, Server, 1, "elicitation/create", age, declined);
        assert!(a.report.render(Format::Text, "stdio").contains("MCP020"));
    }

    #[test]
    fn updates_need_an_active_subscription() {
        let updated = |uri: &str| json!({"jsonrpc":"2.0","method":"notifications/resources/updated","params":{"uri":uri}});
        let uri = json!({"uri":"file:///a"});
        let mut a = session();
        a.caps = json!({"resources":{"subscribe":true}});
        exchange(
            &mut a,
            Client,
            2,
            "resources/subscribe",
            uri.clone(),
            json!({}),
        );
        a.observe(Server, &updated("file:///a"));
        a.observe(Server, &updated("file:///a/b"));
        assert_eq!(a.report.errors, 0);
        a.observe(Server, &updated("file:///ab"));
        assert_eq!(a.report.errors, 1);
        exchange(
            &mut a,
            Client,
            3,
            "resources/unsubscribe",
            uri.clone(),
            json!({}),
        );
        a.observe(Server, &updated("file:///a"));
        assert_eq!(a.report.errors, 2);
        a.observe(
            Client,
            &json!({"jsonrpc":"2.0","id":4,"method":"resources/subscribe","params":uri}),
        );
        a.observe(
            Server,
            &json!({"jsonrpc":"2.0","id":4,"error":{"code":-32002,"message":"missing"}}),
        );
        a.observe(Server, &updated("file:///a"));
        assert_eq!(a.report.errors, 3);
        exchange(
            &mut a,
            Client,
            5,
            "resources/subscribe",
            json!({}),
            json!({}),
        );
        a.caps = json!({"resources":{}});
        exchange(
            &mut a,
            Client,
            6,
            "resources/subscribe",
            json!({"uri":"x:y"}),
            json!({}),
        );
        let out = a.report.render(Format::Text, "stdio");
        for (rule, n) in [("MCP071", 3), ("MCP070", 1), ("MCP020", 1)] {
            assert_eq!(out.matches(rule).count(), n, "{out}");
        }
    }
}
