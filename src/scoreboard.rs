//! Renders JSON check reports as a rule matrix. Output depends only on the arguments and files.
use crate::report::RULES;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Finding {
    rule_id: String,
    severity: String,
}

#[derive(Deserialize)]
struct Input {
    errors: usize,
    warnings: usize,
    checked: BTreeSet<String>,
    diagnostics: Vec<Finding>,
}

impl Input {
    fn read(path: &Path) -> Result<Self> {
        let input: Self = serde_json::from_slice(&fs::read(path)?)?;
        let count = |s| input.diagnostics.iter().filter(|d| d.severity == s).count();
        ensure!(
            count("error") == input.errors
                && count("warning") == input.warnings
                && input.errors + input.warnings == input.diagnostics.len(),
            "error and warning counts do not match the diagnostics"
        );
        for id in input
            .checked
            .iter()
            .chain(input.diagnostics.iter().map(|d| &d.rule_id))
        {
            ensure!(RULES.iter().any(|(r, _)| r == id), "unknown rule {id}");
        }
        Ok(input)
    }

    fn status(&self, rule: &str) -> &'static str {
        let has = |s| {
            self.diagnostics
                .iter()
                .any(|d| d.rule_id == rule && d.severity == s)
        };
        if has("error") {
            "FAIL"
        } else if has("warning") {
            "WARN"
        } else if self.checked.contains(rule) {
            "PASS"
        } else {
            "N/A"
        }
    }
}

/// Accepts a calendar date in YYYY-MM-DD form.
pub fn date(s: &str) -> Result<String> {
    let parts: Vec<u32> = s.split('-').filter_map(|p| p.parse().ok()).collect();
    let digits = s.bytes().enumerate().all(|(i, b)| match i {
        4 | 7 => b == b'-',
        _ => b.is_ascii_digit(),
    });
    let valid = s.len() == 10
        && digits
        && matches!(parts[..], [year, month, day] if {
            let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            let days = match month {
                2 => 28 + u32::from(leap),
                4 | 6 | 9 | 11 => 30,
                1..=12 => 31,
                _ => 0,
            };
            (1..=days).contains(&day)
        });
    ensure!(valid, "expected a calendar date as YYYY-MM-DD");
    Ok(s.into())
}

pub fn write(date: &str, output: &Path, paths: &[PathBuf]) -> Result<()> {
    let mut reports = BTreeMap::new();
    for path in paths {
        let label = path
            .file_stem()
            .with_context(|| format!("{}: not a file", path.display()))?
            .to_string_lossy()
            .into_owned();
        let input = Input::read(path).with_context(|| path.display().to_string())?;
        ensure!(
            reports.insert(label.clone(), input).is_none(),
            "duplicate report name {label}"
        );
    }
    let table = table(&reports);
    fs::create_dir_all(output).with_context(|| output.display().to_string())?;
    for (extension, text) in [("md", markdown(date, &table)), ("html", html(date, &table))] {
        let path = output.join(format!("scoreboard-{date}.{extension}"));
        fs::write(&path, text).with_context(|| path.display().to_string())?;
    }
    Ok(())
}

/// Header, one row per rule, then one total row per status.
fn table(reports: &BTreeMap<String, Input>) -> Vec<Vec<String>> {
    let mut rows = vec![vec!["Rule".to_string(), "Check".to_string()]];
    rows[0].extend(reports.keys().cloned());
    for (id, title) in RULES {
        let mut row = vec![id.to_string(), title.to_string()];
        row.extend(reports.values().map(|r| r.status(id).to_string()));
        rows.push(row);
    }
    for status in ["PASS", "WARN", "FAIL", "N/A"] {
        let mut row = vec!["Total".to_string(), status.to_string()];
        row.extend(reports.values().map(|r| {
            let n = RULES.iter().filter(|(id, _)| r.status(id) == status);
            n.count().to_string()
        }));
        rows.push(row);
    }
    rows
}

const LEGEND: &str = "PASS: evaluated without findings. WARN: warnings only. FAIL: at least one error. N/A: not evaluated.";

fn markdown(date: &str, table: &[Vec<String>]) -> String {
    let mut out = format!("# MCP conformance scoreboard {date}\n\n{LEGEND}\n\n");
    for (i, row) in table.iter().enumerate() {
        for cell in row {
            write!(out, "| {} ", markdown_text(cell)).unwrap();
        }
        out.push_str("|\n");
        if i == 0 {
            writeln!(out, "|{}", " --- |".repeat(row.len())).unwrap();
        }
    }
    out
}

fn html(date: &str, table: &[Vec<String>]) -> String {
    let mut out = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <title>MCP conformance scoreboard {date}</title>\n<style>\n\
         body {{ font-family: sans-serif; }}\n\
         table {{ border-collapse: collapse; }}\n\
         th, td {{ border: 1px solid #999; padding: 0.3em 0.6em; text-align: left; }}\n\
         .pass {{ background: #d7f5dd; color: #111; }}\n\
         .warn {{ background: #fff0c2; color: #111; }}\n\
         .fail {{ background: #ffd6d6; color: #111; }}\n\
         </style>\n</head>\n<body>\n<h1>MCP conformance scoreboard {date}</h1>\n\
         <p>{LEGEND}</p>\n<table>\n"
    );
    for (i, row) in table.iter().enumerate() {
        out.push_str("<tr>");
        for (j, cell) in row.iter().enumerate() {
            let cell = html_text(cell);
            let class = match cell.as_str() {
                "PASS" => " class=\"pass\"",
                "WARN" => " class=\"warn\"",
                "FAIL" => " class=\"fail\"",
                _ => "",
            };
            if i == 0 {
                write!(out, "<th scope=\"col\">{cell}</th>").unwrap();
            } else if j == 0 {
                write!(out, "<th scope=\"row\">{cell}</th>").unwrap();
            } else {
                write!(out, "<td{class}>{cell}</td>").unwrap();
            }
        }
        out.push_str("</tr>\n");
    }
    out.push_str("</table>\n</body>\n</html>\n");
    out
}

fn html_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn markdown_text(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\n' | '\r' => out.push(' '),
            '\\' | '|' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '&' => out.extend(['\\', c]),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_calendar_dates() {
        for s in ["2026-12-26", "2024-02-29", "2000-02-29"] {
            assert!(date(s).is_ok(), "{s}");
        }
        for s in [
            "2026-02-29",
            "1900-02-29",
            "2026-13-01",
            "2026-04-31",
            "2026-1-001",
            "../../../x",
            "+026-01-01",
            "",
        ] {
            assert!(date(s).is_err(), "{s}");
        }
    }
}
