//! Strict MCP conformance verifier, checking proxy, and cross-LLM tool JSON Schema validator.

pub const CRATE_NAME: &str = "mcp-touchstone";

pub mod cli;
mod protocol;
mod report;
mod rules;
mod schema;
mod scoreboard;
