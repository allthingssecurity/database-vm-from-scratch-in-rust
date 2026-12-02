//! The `platodb` command line. In chapter 2 it can only say which platodb
//! it is; later chapters add `inspect`, `kv`, `asm`, `run`, `sql` and
//! `serve`.
#![forbid(unsafe_code)]

use std::process::ExitCode;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const USAGE: &str = "usage: platodb [--version | --help]";

/// What the command line asked for. Parsing is kept apart from acting on
/// it, so a unit test can check it without starting a process.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Version,
    Help,
    Unknown(String),
}

fn parse(args: &[String]) -> Command {
    match args.first().map(String::as_str) {
        None | Some("--help" | "-h") => Command::Help,
        Some("--version" | "-V") => Command::Version,
        Some(other) => Command::Unknown(other.to_string()),
    }
}

fn main() -> ExitCode {
    // args_os, not args: std::env::args panics on an argument that is not
    // valid Unicode, and platodb never panics on input.
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    match parse(&args) {
        Command::Version => {
            println!("platodb {VERSION}");
            ExitCode::SUCCESS
        }
        Command::Help => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Command::Unknown(arg) => {
            eprintln!("platodb: unknown argument '{arg}'");
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn version_flags() {
        assert_eq!(parse(&args(&["--version"])), Command::Version);
        assert_eq!(parse(&args(&["-V"])), Command::Version);
    }

    #[test]
    fn no_arguments_is_help() {
        assert_eq!(parse(&[]), Command::Help);
    }

    #[test]
    fn unknown_argument_is_kept_for_the_message() {
        assert_eq!(
            parse(&args(&["--frobnicate"])),
            Command::Unknown("--frobnicate".to_string())
        );
    }
}
