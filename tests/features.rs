use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mcp-touchstone"))
        .args(args)
        .output()
        .unwrap()
}

/// Runs a check and returns its report with the sorted `severity rule` pairs it found.
fn check(args: &[&str]) -> (Value, Vec<String>) {
    let out = cli(&[&["--format", "json"], args].concat());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{out:?}"));
    let code = i32::from(report["errors"] != 0);
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    let mut found: Vec<_> = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            let text = |key: &str| d[key].as_str().unwrap().to_owned();
            format!("{} {}", text("severity"), text("rule_id"))
        })
        .collect();
    found.sort();
    (report, found)
}

fn checked(report: &Value, rule: &str) -> bool {
    report["checked"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r == rule)
}

fn stdio(mode: &str, extra: &[&str]) -> (Value, Vec<String>) {
    let args = [
        &["check-server", "--providers", "openai"][..],
        &["--call", r#"count={"x":1}"#],
        extra,
        &["--", "sh", "tests/features-server.sh", mode],
    ];
    check(&args.concat())
}

#[test]
fn stdio_server_features() {
    let (report, found) = stdio("good", &[]);
    assert_eq!(found, [""; 0], "{report}");
    for rule in [
        "MCP033", "MCP034", "MCP036", "MCP060", "MCP061", "MCP070", "MCP071", "MCP072",
    ] {
        assert!(checked(&report, rule), "{rule}: {report}");
    }
    assert!(!checked(&report, "MCP084"));

    let (report, found) = stdio("bad", &[]);
    let expected = [
        "error MCP033",
        "error MCP034",
        "error MCP060",
        "error MCP071",
        "error MCP072",
        "warning MCP035",
    ];
    assert_eq!(found, expected, "{report}");
}

#[test]
fn elicitation_must_be_negotiated() {
    let (report, found) = stdio("good", &["--without-elicitation"]);
    assert_eq!(found, [""; 0], "{report}");
    let (report, found) = stdio("unnegotiated", &["--without-elicitation"]);
    assert_eq!(found, ["error MCP020"], "{report}");
}

#[test]
fn client_answers_elicitation() {
    for (mode, expected) in [
        ("good", &[][..]),
        ("bad", &["error MCP061"]),
        ("refuse", &["error MCP061"]),
    ] {
        let (report, found) = check(&[
            "check-client",
            "--providers",
            "openai",
            "--",
            "sh",
            "tests/elicitation-client.sh",
            mode,
        ]);
        assert_eq!(found, expected, "{report}");
        assert!(checked(&report, "MCP060"));
    }
}

/// Serves MCP over HTTP until the test ends. A lax server ignores every header.
fn http(session: &'static str, strict: bool) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let mut open = true;
        for socket in listener.incoming() {
            let mut socket = socket.unwrap();
            let mut input = BufReader::new(&socket);
            let lines: Vec<_> = input
                .by_ref()
                .lines()
                .map(Result::unwrap)
                .take_while(|s| !s.is_empty())
                .collect();
            let headers: HashMap<_, _> = lines[1..]
                .iter()
                .filter_map(|l| l.split_once(": "))
                .map(|(k, v)| (k.to_lowercase(), v))
                .collect();
            let length = headers
                .get("content-length")
                .map_or(0, |n| n.parse().unwrap());
            let mut body = vec![0; length];
            input.read_exact(&mut body).unwrap();
            let msg: Value = serde_json::from_slice(&body).unwrap_or_default();
            let start = msg["method"] == "initialize";
            let sent = headers.get("mcp-session-id").copied();
            let version = headers.get("mcp-protocol-version");
            let status = if strict && headers.contains_key("origin") {
                "403 Forbidden"
            } else if strict && !start && !session.is_empty() && sent.is_none() {
                "400 Bad Request"
            } else if strict && !start && !session.is_empty() && (sent != Some(session) || !open) {
                "404 Not Found"
            } else if strict && !start && version != Some(&"2025-06-18") {
                "400 Bad Request"
            } else if lines[0].starts_with("DELETE") {
                open = false;
                "204 No Content"
            } else if msg.get("id").is_none() {
                "202 Accepted"
            } else {
                "200 OK"
            };
            let mut reply = String::new();
            if status == "200 OK" {
                let result = if start {
                    json!({"protocolVersion":"2025-06-18","capabilities":{},
                        "serverInfo":{"name":"http","version":"1"}})
                } else {
                    json!({})
                };
                reply = json!({"jsonrpc":"2.0","id":msg["id"],"result":result}).to_string();
            }
            let session = if start && !session.is_empty() {
                format!("Mcp-Session-Id: {session}\r\n")
            } else {
                String::new()
            };
            write!(
                socket,
                "HTTP/1.1 {status}\r\n{session}Content-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
        }
    });
    url
}

#[test]
fn http_session_version_and_origin_edges() {
    let (report, found) = check(&["check-server", "--url", &http("fixture", true)]);
    assert_eq!(found, [""; 0], "{report}");
    for rule in ["MCP080", "MCP081", "MCP082", "MCP083", "MCP084", "MCP085"] {
        assert!(checked(&report, rule), "{rule}: {report}");
    }

    let (report, found) = check(&["check-server", "--url", &http("bad id", false)]);
    let expected = [
        "error MCP080",
        "error MCP083",
        "error MCP084",
        "error MCP085",
        "warning MCP081",
        "warning MCP082",
    ];
    assert_eq!(found, expected, "{report}");
}

#[test]
fn http_without_sessions_skips_session_rules() {
    let (report, found) = check(&["check-server", "--url", &http("", true)]);
    assert_eq!(found, [""; 0], "{report}");
    assert!(checked(&report, "MCP084") && checked(&report, "MCP085"));
    for rule in ["MCP080", "MCP081", "MCP082", "MCP083"] {
        assert!(!checked(&report, rule), "{rule}: {report}");
    }
}

#[test]
fn check_schema_covers_output_schemas() {
    let dir = temp("output-schema");
    let path = dir.join("tool.json");
    for (output, expected) in [
        (json!({"type":"object"}), &[][..]),
        (json!({"type":"string"}), &["error MCP033"]),
        (json!({"type":"object","properties":1}), &["error MCP033"]),
    ] {
        let tool = json!({"name":"t","inputSchema":{"type":"object"},"outputSchema":output});
        fs::write(&path, tool.to_string()).unwrap();
        let (report, found) = check(&[
            "check-schema",
            path.to_str().unwrap(),
            "--providers",
            "gemini",
        ]);
        assert_eq!(found, expected, "{report}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn tool_calls_need_a_name_and_object() {
    for call in ["=1", "t=[1]", "t={"] {
        let out = cli(&["check-server", "--call", call, "--", "true"]);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
    }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("touchstone-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn scoreboard(output: &Path, date: &str, reports: &[&Path]) -> Output {
    let mut args = vec!["scoreboard", "--date", date, "--output"];
    args.push(output.to_str().unwrap());
    args.extend(reports.iter().map(|p| p.to_str().unwrap()));
    cli(&args)
}

#[test]
fn scoreboard_is_a_deterministic_rule_matrix() {
    let dir = temp("scoreboard");
    let good = dir.join("good.json");
    let bad = dir.join("a|b<i>&.json");
    fs::write(&good, stdio("good", &[]).0.to_string()).unwrap();
    fs::write(&bad, stdio("bad", &[]).0.to_string()).unwrap();
    let mut outputs = Vec::new();
    for (name, reports) in [("x", [&*good, &*bad]), ("y", [&*bad, &*good])] {
        let output = dir.join(name);
        let out = scoreboard(&output, "2026-12-26", &reports);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        outputs.push(["md", "html"].map(|e| {
            fs::read_to_string(output.join(format!("scoreboard-2026-12-26.{e}"))).unwrap()
        }));
    }
    assert_eq!(outputs[0], outputs[1]);
    let [markdown, html] = &outputs[0];
    for line in [
        "# MCP conformance scoreboard 2026-12-26",
        r"| Rule | Check | a\|b\<i\>\& | good |",
        "| MCP034 | structuredContent matches outputSchema | FAIL | PASS |",
        "| MCP035 | structuredContent repeated as JSON text | WARN | PASS |",
        "| MCP085 | HTTP foreign Origin is rejected | N/A | N/A |",
        "| Total | FAIL | 5 | 0 |",
        "| Total | WARN | 1 | 0 |",
    ] {
        assert!(markdown.lines().any(|l| l == line), "{line}\n{markdown}");
    }
    assert!(
        html.contains("<th scope=\"col\">a|b&lt;i&gt;&amp;</th>"),
        "{html}"
    );
    assert!(
        html.contains("<td>structuredContent matches outputSchema</td><td class=\"fail\">FAIL</td><td class=\"pass\">PASS</td>"),
        "{html}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn scoreboard_rejects_invalid_input() {
    let dir = temp("scoreboard-invalid");
    let output = dir.join("out");
    let report = dir.join("report.json");
    let finding = json!({"rule_id":"MCP001","severity":"error"});
    let unknown = json!({"rule_id":"MCP999","severity":"error"});
    for (value, message) in [
        (json!({"errors":0,"warnings":0,"diagnostics":[]}), "checked"),
        (
            json!({"errors":0,"warnings":0,"checked":[],"diagnostics":[finding]}),
            "counts",
        ),
        (
            json!({"errors":1,"warnings":0,"checked":[],"diagnostics":[unknown]}),
            "MCP999",
        ),
    ] {
        fs::write(&report, value.to_string()).unwrap();
        let out = scoreboard(&output, "2026-12-26", &[&report]);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(error.contains(message), "{error}");
    }
    let valid = json!({"errors":0,"warnings":0,"checked":[],"diagnostics":[]});
    fs::write(&report, valid.to_string()).unwrap();
    for (date, reports) in [
        ("2026-02-30", &[&*report][..]),
        ("2026-12-26", &[&*report, &*report]),
        ("2026-12-26", &[&*dir.join("missing.json")]),
    ] {
        let out = scoreboard(&output, date, reports);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
    }
    assert!(!output.exists());
    fs::remove_dir_all(dir).unwrap();
}
