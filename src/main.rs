use std::{
    io::{self, Write},
    process::ExitCode,
};

fn main() -> ExitCode {
    match mcp_touchstone::cli::run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            let _ = writeln!(io::stderr(), "{e:#}");
            ExitCode::from(2)
        }
    }
}
