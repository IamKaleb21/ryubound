//! The launcher's arguments, parsed without opening a window (so they are testable).

use std::path::PathBuf;

/// What a run of `ryu` does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Run {
    /// The launcher, as a person uses it.
    Window,
    /// `--smoke`: open the window, log that it works, close it again.
    Smoke,
    /// `--smoke-shot <file>`: open the window, save a PNG of it alone, close it again.
    SmokeShot(PathBuf),
    /// `--help`: print the usage and do nothing else.
    Help,
}

/// Parse the arguments after the program name.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Run, String> {
    let mut run = Run::Window;
    let mut rest = args.into_iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Run::Help),
            "--smoke" => run = Run::Smoke,
            "--smoke-shot" => {
                let file = rest
                    .next()
                    .ok_or_else(|| "--smoke-shot needs a file to write".to_string())?;
                run = Run::SmokeShot(PathBuf::from(file));
            }
            other => return Err(format!("unexpected argument: {other}")),
        }
    }
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Run, String> {
        parse(args.iter().map(|arg| (*arg).to_string()))
    }

    #[test]
    fn no_arguments_open_the_launcher() {
        assert_eq!(parse_args(&[]), Ok(Run::Window));
    }

    #[test]
    fn the_smoke_flag_still_means_smoke() {
        assert_eq!(parse_args(&["--smoke"]), Ok(Run::Smoke));
    }

    #[test]
    fn the_smoke_shot_flag_takes_the_file_to_write() {
        assert_eq!(
            parse_args(&["--smoke-shot", "/tmp/launcher shot.png"]),
            Ok(Run::SmokeShot(PathBuf::from("/tmp/launcher shot.png")))
        );
    }

    #[test]
    fn the_smoke_shot_flag_without_a_file_is_refused() {
        let message = parse_args(&["--smoke-shot"]).expect_err("no file");
        assert!(message.contains("--smoke-shot"), "{message}");
    }

    #[test]
    fn both_help_spellings_print_the_usage() {
        assert_eq!(parse_args(&["--help"]), Ok(Run::Help));
        assert_eq!(parse_args(&["-h"]), Ok(Run::Help));
    }

    #[test]
    fn an_unknown_argument_is_refused_by_name() {
        let message = parse_args(&["--play"]).expect_err("unknown");
        assert!(message.contains("--play"), "{message}");
    }
}
