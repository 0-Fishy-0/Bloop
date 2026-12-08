use std::env;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let Some(command) = env::args().nth(1) else {
        eprintln!("Usage: bloopctl [toggle|stop]");
        return ExitCode::FAILURE;
    };
    if command != "toggle" && command != "stop" {
        eprintln!("Unknown command: {command}");
        return ExitCode::FAILURE;
    }
    let Some(runtime_dir) = env::var_os("XDG_RUNTIME_DIR") else {
        eprintln!("XDG_RUNTIME_DIR is not set");
        return ExitCode::FAILURE;
    };

    let socket = PathBuf::from(runtime_dir).join("bloop.sock");
    match UnixStream::connect(&socket).and_then(|mut s| s.write_all(command.as_bytes())) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Failed to reach Bloop: {e}");
            ExitCode::FAILURE
        }
    }
}
