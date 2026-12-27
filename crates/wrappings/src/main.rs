#![forbid(unsafe_code)]

mod cli;
mod computer;
mod render;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use wrappings_core::env::Env;

fn main() -> ExitCode {
    close_fds::set_fds_cloexec(3, &[]);
    let start = cli::Start {
        at: wrappings_core::launch::monotonic_nanos(),
        executable: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("wrappings")),
    };
    let editors = cli::Editors {
        visual: non_empty("VISUAL"),
        editor: non_empty("EDITOR"),
    };
    match cli::run(cli::Cli::parse(), Env::from_process(), &editors, &start) {
        Ok(code) => code,
        Err(error) => {
            render::failure(&error);
            ExitCode::from(1)
        }
    }
}

fn non_empty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|value| !value.is_empty())
}
