//! Cargo entry point for the app's local screenshot and preview suite.

use std::{
    env, io,
    path::Path,
    process::{Command, ExitCode},
};

fn main() -> io::Result<ExitCode> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("visual/run.sh");
    let status = Command::new("sh")
        .arg(script)
        .args(env::args_os().skip(1))
        .status()?;
    Ok(status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .map_or(ExitCode::FAILURE, ExitCode::from))
}
