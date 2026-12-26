use clap::ValueEnum;
use serde::Serialize;
use serde_json::json;
use std::{collections::BTreeSet, fmt::Write};

/// Every rule ID a report can contain, in scoreboard order.
pub const RULES: [(&str, &str); 49] = [
    ("MCP001", "JSON-RPC 2.0 framing"),
    ("MCP002", "Request envelope"),
    ("MCP003", "Request and notification ids"),
    ("MCP004", "Unique request ids"),
    ("MCP005", "Every request has one matching response"),
    ("MCP006", "Response envelope"),
    ("MCP007", "Error object"),
    ("MCP010", "Initialize handshake order"),
    ("MCP011", "Initialize fields and version"),
    ("MCP012", "No requests before initialized"),
    ("MCP020", "Capability negotiation"),
    ("MCP021", "Pagination cursors"),
    ("MCP022", "Invalid params return -32602"),
    ("MCP030", "List results"),
    ("MCP031", "Tool names"),
    ("MCP032", "Tool result content"),
    ("MCP033", "Tool outputSchema"),
    ("MCP034", "structuredContent matches outputSchema"),
    ("MCP035", "structuredContent repeated as JSON text"),
    ("MCP036", "Requested tool calls complete"),
    ("MCP040", "Progress tokens"),
    ("MCP041", "Cancellation"),
    ("MCP042", "Increasing progress"),
    ("MCP050", "Client scenario"),
    ("MCP060", "Elicitation request form"),
    ("MCP061", "Elicitation result"),
    ("MCP070", "Subscription uri"),
    ("MCP071", "Updates only for subscribed resources"),
    ("MCP072", "Advertised subscriptions work"),
    ("MCP080", "HTTP session id characters"),
    ("MCP081", "HTTP missing session id returns 400"),
    ("MCP082", "HTTP unknown session id returns 404"),
    ("MCP083", "HTTP terminated session returns 404"),
    ("MCP084", "HTTP unsupported protocol version returns 400"),
    ("MCP085", "HTTP foreign Origin is rejected"),
    ("MCP090", "Transport and shutdown"),
    ("MCP100", "Input schema type"),
    ("MCP101", "Input schema validity"),
    ("MCP102", "Schema reference depth"),
    ("MCP103", "Resolvable local references"),
    ("MCP110", "OpenAI closed objects"),
    ("MCP111", "OpenAI required properties"),
    ("MCP112", "OpenAI supported keywords"),
    ("MCP120", "Anthropic tool names"),
    ("MCP121", "Anthropic tool descriptions"),
    ("MCP130", "Gemini recursive references"),
    ("MCP131", "Gemini additionalProperties"),
    ("MCP132", "Gemini const"),
    ("MCP133", "Gemini anyOf siblings"),
];

#[derive(Clone, Copy, ValueEnum)]
pub enum Format {
    Text,
    Json,
    Sarif,
}

#[derive(Serialize)]
struct Diagnostic {
    rule_id: &'static str,
    severity: &'static str,
    path: String,
    message: String,
}

#[derive(Default, Serialize)]
pub struct Report {
    pub errors: usize,
    warnings: usize,
    /// Rules the run evaluated, whether or not they passed.
    checked: BTreeSet<&'static str>,
    diagnostics: Vec<Diagnostic>,
}

impl Report {
    pub fn check(&mut self, ids: &[&'static str]) {
        debug_assert!(
            ids.iter().all(|id| RULES.iter().any(|(r, _)| r == id)),
            "{ids:?}"
        );
        self.checked.extend(ids);
    }
    pub fn error(&mut self, id: &'static str, path: &str, msg: impl Into<String>) {
        self.errors += 1;
        self.add(id, "error", path, msg.into());
    }
    pub fn warn(&mut self, id: &'static str, path: &str, msg: impl Into<String>) {
        self.warnings += 1;
        self.add(id, "warning", path, msg.into());
    }
    fn add(&mut self, rule_id: &'static str, severity: &'static str, path: &str, message: String) {
        self.check(&[rule_id]);
        self.diagnostics.push(Diagnostic {
            rule_id,
            severity,
            path: path.into(),
            message,
        });
    }
    pub fn render(&self, format: Format, artifact: &str) -> String {
        match format {
            Format::Json => json!(self).to_string(),
            Format::Text => {
                let mut out = String::new();
                for d in &self.diagnostics {
                    writeln!(out, "{} {} {} {}", d.severity, d.rule_id, d.path, d.message).unwrap();
                }
                format!("{out}{} errors, {} warnings", self.errors, self.warnings)
            }
            Format::Sarif => {
                let ids: BTreeSet<_> = self.diagnostics.iter().map(|d| d.rule_id).collect();
                let rules: Vec<_> = ids.iter().map(|id| json!({"id": id})).collect();
                let results: Vec<_> = self
                    .diagnostics
                    .iter()
                    .map(|d| {
                        json!({
                            "ruleId": d.rule_id,
                            "level": d.severity,
                            "message": {"text": format!("{} {}", d.path, d.message)},
                            "locations": [{
                                "physicalLocation": {"artifactLocation": {"uri": artifact}}
                            }]
                        })
                    })
                    .collect();
                json!({
                    "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
                    "version": "2.1.0",
                    "runs": [{
                        "tool": {"driver": {
                            "name": crate::CRATE_NAME,
                            "version": env!("CARGO_PKG_VERSION"),
                            "rules": rules
                        }},
                        "results": results
                    }]
                })
                .to_string()
            }
        }
    }
}
