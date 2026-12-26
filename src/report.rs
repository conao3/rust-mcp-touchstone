use clap::ValueEnum;
use serde::Serialize;
use serde_json::json;
use std::fmt::Write;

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
    diagnostics: Vec<Diagnostic>,
}

impl Report {
    pub fn error(&mut self, id: &'static str, path: &str, msg: impl Into<String>) {
        self.errors += 1;
        self.add(id, "error", path, msg.into());
    }
    pub fn warn(&mut self, id: &'static str, path: &str, msg: impl Into<String>) {
        self.warnings += 1;
        self.add(id, "warning", path, msg.into());
    }
    fn add(&mut self, rule_id: &'static str, severity: &'static str, path: &str, message: String) {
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
                let ids: std::collections::BTreeSet<_> =
                    self.diagnostics.iter().map(|d| d.rule_id).collect();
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
