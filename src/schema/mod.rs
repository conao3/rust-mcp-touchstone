use crate::report::Report;
use clap::ValueEnum;
use jsonschema::Validator;
use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, ValueEnum)]
pub enum Provider {
    Openai,
    Anthropic,
    Gemini,
}

pub fn document(v: &Value, p: &[Provider], r: &mut Report) {
    r.check(&["MCP030"]);
    if let Some(list) = v
        .pointer("/result/tools")
        .or_else(|| v.get("tools"))
        .or_else(|| v.is_array().then_some(v))
    {
        if let Some(tools) = list.as_array() {
            for (i, t) in tools.iter().enumerate() {
                let path = format!("$.tools[{i}]");
                tool(t, &path, p, r);
                output(t, &path, r);
            }
        } else {
            r.error("MCP030", "$.tools", "expected a tool array");
        }
    } else if v.get("inputSchema").is_some() || v.get("name").is_some() {
        tool(v, "$", p, r);
        output(v, "$", r);
    } else {
        schema(v, "$", p, r);
    }
}

pub fn tool(t: &Value, path: &str, p: &[Provider], r: &mut Report) {
    r.check(&["MCP031"]);
    let name = t["name"].as_str().unwrap_or_default();
    if name.is_empty() {
        r.error("MCP031", path, "tool requires a nonempty name");
    }
    if p.contains(&Provider::Anthropic) {
        r.check(&["MCP120", "MCP121"]);
        if !(1..=128).contains(&name.len())
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            r.error(
                "MCP120",
                path,
                "Anthropic requires a name matching ^[a-zA-Z0-9_-]{1,128}$",
            );
        }
        if t["description"]
            .as_str()
            .is_none_or(|s| s.trim().is_empty())
        {
            r.warn("MCP121", path, "Anthropic: describe when to use this tool");
        }
    }
    schema(&t["inputSchema"], &format!("{path}.inputSchema"), p, r);
}

/// Checks a tool's `outputSchema` and compiles it to validate structured results.
pub fn output(t: &Value, path: &str, r: &mut Report) -> Option<Validator> {
    let schema = t.get("outputSchema")?;
    let path = &format!("{path}.outputSchema");
    r.check(&["MCP033"]);
    if schema["type"] != "object" || !matches!(jsonschema::meta::try_is_valid(schema), Ok(true)) {
        r.error(
            "MCP033",
            path,
            "output schema must be valid JSON Schema with type object",
        );
        return None;
    }
    match jsonschema::validator_for(schema) {
        Ok(validator) => Some(validator),
        Err(e) => {
            r.warn(
                "MCP033",
                path,
                format!("structured results cannot be validated: {e}"),
            );
            None
        }
    }
}

fn schema(root: &Value, path: &str, p: &[Provider], r: &mut Report) {
    r.check(&["MCP100", "MCP101", "MCP102"]);
    if p.contains(&Provider::Openai) {
        r.check(&["MCP110", "MCP111", "MCP112"]);
    }
    if p.contains(&Provider::Gemini) {
        r.check(&["MCP130", "MCP131", "MCP132", "MCP133"]);
    }
    if root["type"] != "object" {
        r.error("MCP100", path, "input schema must declare type object");
    }
    if !matches!(jsonschema::meta::try_is_valid(root), Ok(true)) {
        r.error("MCP101", path, "invalid JSON Schema or unsupported dialect");
    }
    let mut walker = Walker {
        root,
        openai: p.contains(&Provider::Openai),
        gemini: p.contains(&Provider::Gemini),
        active: HashSet::new(),
        seen: HashSet::new(),
        report: r,
    };
    walker.visit(root, path);
}

fn percent_decode(s: &str) -> Option<String> {
    let mut input = s.bytes();
    let mut bytes = Vec::with_capacity(s.len());
    while let Some(b) = input.next() {
        bytes.push(if b == b'%' {
            let mut digit = || char::from(input.next()?).to_digit(16);
            (digit()? * 16 + digit()?) as u8
        } else {
            b
        });
    }
    String::from_utf8(bytes).ok()
}

struct Walker<'a> {
    root: &'a Value,
    openai: bool,
    gemini: bool,
    active: HashSet<*const Value>,
    seen: HashSet<*const Value>,
    report: &'a mut Report,
}

impl Walker<'_> {
    fn visit(&mut self, v: &Value, path: &str) {
        if self.active.contains(&(v as *const _)) {
            if self.gemini {
                self.report.error(
                    "MCP130",
                    path,
                    "Gemini: replace recursive $ref with bounded nesting",
                );
            }
            return;
        }
        if !v.is_object() || !self.seen.insert(v) {
            return;
        }
        if self.active.len() > 128 {
            self.report
                .error("MCP102", path, "schema reference chain too deep");
            return;
        }
        self.active.insert(v);
        if self.openai {
            let object = v["type"] == "object"
                || v["type"]
                    .as_array()
                    .is_some_and(|types| types.iter().any(|t| t == "object"));
            if object || v.get("properties").is_some() {
                if v["additionalProperties"] != false {
                    self.report.error(
                        "MCP110",
                        path,
                        "OpenAI strict: set additionalProperties to false",
                    );
                }
                for key in v["properties"]
                    .as_object()
                    .into_iter()
                    .flat_map(|m| m.keys())
                {
                    if !v["required"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|k| k == key))
                    {
                        self.report.error(
                            "MCP111",
                            path,
                            format!("OpenAI strict: add {key} to required"),
                        );
                    }
                }
            }
            for key in [
                "oneOf",
                "patternProperties",
                "allOf",
                "not",
                "if",
                "then",
                "else",
                "dependentRequired",
                "dependentSchemas",
                "unevaluatedProperties",
            ] {
                if v.get(key).is_some() {
                    self.report.error(
                        "MCP112",
                        path,
                        format!("OpenAI strict: remove unsupported {key}"),
                    );
                }
            }
            if std::ptr::eq(self.root, v) && v.get("anyOf").is_some() {
                self.report
                    .error("MCP112", path, "OpenAI strict: move anyOf below the root");
            }
        }
        if self.gemini {
            if v.get("additionalProperties").is_some() {
                self.report.warn(
                    "MCP131",
                    path,
                    "Gemini may ignore additionalProperties, validate extra keys locally",
                );
            }
            if v.get("const").is_some() {
                self.report.error(
                    "MCP132",
                    path,
                    "Gemini: replace const with a single-value enum",
                );
            }
            if v.get("anyOf").is_some()
                && v.as_object()
                    .unwrap()
                    .keys()
                    .any(|k| !matches!(k.as_str(), "anyOf" | "description" | "title"))
            {
                self.report.error(
                    "MCP133",
                    path,
                    "Gemini: move sibling constraints into each anyOf branch",
                );
            }
        }
        if let Some(reference) = v["$ref"].as_str() {
            self.report.check(&["MCP103"]);
            if let Some(target) = reference
                .strip_prefix('#')
                .and_then(percent_decode)
                .and_then(|s| self.root.pointer(&s))
            {
                self.visit(target, &format!("{path}.$ref"));
            } else {
                self.report.warn(
                    "MCP103",
                    path,
                    "use a resolvable local JSON Pointer for $ref",
                );
            }
        }
        for key in [
            "properties",
            "patternProperties",
            "$defs",
            "definitions",
            "dependentSchemas",
        ] {
            if let Some(map) = v[key].as_object() {
                for (name, item) in map {
                    self.visit(item, &format!("{path}.{key}.{name}"));
                }
            }
        }
        for key in [
            "items",
            "additionalProperties",
            "contains",
            "prefixItems",
            "anyOf",
            "oneOf",
            "allOf",
            "not",
            "if",
            "then",
            "else",
            "propertyNames",
            "unevaluatedProperties",
        ] {
            if let Some(items) = v[key].as_array() {
                for (i, item) in items.iter().enumerate() {
                    self.visit(item, &format!("{path}.{key}[{i}]"));
                }
            } else {
                self.visit(&v[key], &format!("{path}.{key}"));
            }
        }
        self.active.remove(&(v as *const _));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::Format;
    use serde_json::json;

    fn check(v: Value, p: Provider) -> String {
        let mut r = Report::default();
        document(&v, &[p], &mut r);
        r.render(Format::Text, "schema")
    }

    #[test]
    fn nullable_object_must_be_closed() {
        for (kind, found) in [("object", true), ("string", false)] {
            let text = check(
                json!({"type":"object","additionalProperties":false,"required":["x"],
                    "properties":{"x":{"type":[kind,"null"]}}}),
                Provider::Openai,
            );
            assert_eq!(text.contains("MCP110"), found, "{text}");
        }
    }

    #[test]
    fn reference_fragments_are_percent_decoded() {
        for (reference, rule) in [
            ("#/$defs/a%20b", "MCP130"),
            ("#/$defs/a b", "MCP130"),
            ("#/$defs/a%2", "MCP103"),
            ("#/$defs/a%+2b", "MCP103"),
            ("#/$defs/a%FFb", "MCP103"),
        ] {
            let text = check(
                json!({"type":"object","$defs":{"a b":{"type":"object",
                    "properties":{"next":{"$ref":reference}}}}}),
                Provider::Gemini,
            );
            for id in ["MCP103", "MCP130"] {
                assert_eq!(text.contains(id), id == rule, "{reference}: {text}");
            }
        }
    }
}
