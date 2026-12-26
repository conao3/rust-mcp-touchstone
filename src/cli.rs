use crate::{
    protocol,
    report::Format,
    rules::Audit,
    schema::{self, Provider},
    scoreboard,
};
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use serde_json::Value;
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[arg(long, global = true, value_enum, default_value = "text")]
    format: Format,
    #[arg(
        long,
        global = true,
        value_enum,
        value_delimiter = ',',
        default_value = "openai,anthropic,gemini"
    )]
    providers: Vec<Provider>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Probe a stdio or Streamable HTTP server
    CheckServer {
        #[arg(long, conflicts_with = "cmd")]
        url: Option<String>,
        /// Execute a tool and validate its result, as NAME or NAME=JSON_ARGUMENTS
        #[arg(long, value_name = "NAME[=JSON]", value_parser = tool_call)]
        call: Vec<(String, Value)>,
        /// Omit the elicitation capability from initialize
        #[arg(long)]
        without_elicitation: bool,
        #[arg(last = true, required_unless_present = "url")]
        cmd: Vec<String>,
    },
    /// Exercise a client that reads MCP requests and responses over stdio
    CheckClient {
        #[arg(last = true, required = true)]
        cmd: Vec<String>,
    },
    /// Forward stdio frames unchanged and report violations
    Proxy {
        #[arg(long)]
        report: Option<PathBuf>,
        #[arg(last = true, required = true)]
        cmd: Vec<String>,
    },
    /// Inspect a tool, tools/list result or input schema
    CheckSchema { path: PathBuf },
    /// Combine JSON check reports into a dated Markdown and HTML scoreboard
    Scoreboard {
        /// Date shown in the scoreboard and its file names, as YYYY-MM-DD
        #[arg(long, value_parser = scoreboard::date)]
        date: String,
        /// Directory that receives scoreboard-DATE.md and scoreboard-DATE.html
        #[arg(long, default_value = ".")]
        output: PathBuf,
        /// JSON reports, each labelled by its file name without the extension
        #[arg(required = true)]
        reports: Vec<PathBuf>,
    },
}

fn tool_call(s: &str) -> Result<(String, Value)> {
    let (name, arguments) = s.split_once('=').unwrap_or((s, "{}"));
    let arguments: Value = serde_json::from_str(arguments).context("invalid JSON arguments")?;
    anyhow::ensure!(
        !name.is_empty() && arguments.is_object(),
        "expected NAME or NAME=JSON_OBJECT"
    );
    Ok((name.into(), arguments))
}

pub fn run() -> Result<bool> {
    let cli = Cli::parse();
    if let Command::Scoreboard {
        date,
        output,
        reports,
    } = &cli.command
    {
        scoreboard::write(date, output, reports)?;
        return Ok(true);
    }
    let mut audit = Audit::new(cli.providers);
    let mut artifact = "stdio".to_string();
    let mut file = None;
    let proxy = matches!(cli.command, Command::Proxy { .. });
    let result = match cli.command {
        Command::CheckSchema { path } => {
            artifact = path.display().to_string();
            let bytes = fs::read(path)?;
            audit.report.check(&["MCP001"]);
            match serde_json::from_slice(&bytes) {
                Ok(value) => schema::document(&value, &audit.providers, &mut audit.report),
                Err(e) => audit.report.error("MCP001", "$", e.to_string()),
            }
            Ok(())
        }
        Command::CheckServer {
            url,
            call,
            without_elicitation,
            cmd,
        } => {
            audit.report.check(&["MCP090"]);
            if url.is_some() {
                artifact = "http".into();
            }
            let options = protocol::Options {
                elicitation: !without_elicitation,
                calls: call,
            };
            protocol::server(&mut audit, url, cmd, &options)
        }
        Command::CheckClient { cmd } => {
            audit.report.check(&["MCP090"]);
            protocol::client(&mut audit, cmd)
        }
        Command::Scoreboard { .. } => unreachable!(),
        Command::Proxy { report, cmd } => {
            file = report;
            audit.report.check(&["MCP090"]);
            protocol::proxy(&mut audit, cmd)
        }
    };
    if let Err(e) = result {
        audit.report.error("MCP090", &artifact, format!("{e:#}"));
    }
    audit.finish();
    let output = audit.report.render(cli.format, &artifact);
    if let Some(path) = file {
        fs::write(path, output)?;
    } else if proxy {
        writeln!(io::stderr(), "{output}")?;
    } else {
        writeln!(io::stdout(), "{output}")?;
    }
    Ok(audit.report.errors == 0)
}
