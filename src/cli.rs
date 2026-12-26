use crate::{
    protocol,
    report::Format,
    rules::Audit,
    schema::{self, Provider},
};
use anyhow::Result;
use clap::{Parser, Subcommand};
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
}

pub fn run() -> Result<bool> {
    let cli = Cli::parse();
    let mut audit = Audit::new(cli.providers);
    let mut artifact = "stdio".to_string();
    let mut file = None;
    let proxy = matches!(cli.command, Command::Proxy { .. });
    let result = match cli.command {
        Command::CheckSchema { path } => {
            artifact = path.display().to_string();
            let bytes = fs::read(path)?;
            match serde_json::from_slice(&bytes) {
                Ok(value) => schema::document(&value, &audit.providers, &mut audit.report),
                Err(e) => audit.report.error("MCP001", "$", e.to_string()),
            }
            Ok(())
        }
        Command::CheckServer { url, cmd } => {
            if url.is_some() {
                artifact = "http".into();
            }
            protocol::server(&mut audit, url, cmd)
        }
        Command::CheckClient { cmd } => protocol::client(&mut audit, cmd),
        Command::Proxy { report, cmd } => {
            file = report;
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
