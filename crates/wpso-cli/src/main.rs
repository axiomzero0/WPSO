// Project-wide Clippy baseline (RES.md 25.2).
#![deny(clippy::all)]
#![warn(clippy::pedantic)]

//! The WPSO command-line driver.
//!
//! # Usage
//!
//! `wpso optimize <input.tir> -o <output.tir> [--report <file>]`
//! reads a verified TIR-TXT-1 module, optimizes it under the default
//! job configuration, runs the acceptance gate, and writes the
//! admitted module (or the baseline on rejection) plus the job
//! report.
//!
//! `wpso verify <input.tir>` runs the input verifier alone.

use std::process::ExitCode;

use wpso_core::config::JobConfig;
use wpso_opt::report::optimize;
use wpso_tir::parse::Parser;
use wpso_tir::print::print_module;
use wpso_tir::verify::Verifier;

const USAGE: &str = "\
usage:
  wpso optimize <input.tir> -o <output.tir> [--report <file>]
  wpso verify <input.tir>
";

enum RunError {
    Usage(String),
    Io(String),
    Parse(wpso_tir::parse::ParseError),
    Verify(Vec<wpso_tir::verify::VerifyError>),
    Rejected(String),
}

fn read(path: &str) -> Result<String, RunError> {
    std::fs::read_to_string(path).map_err(|e| RunError::Io(format!("{path}: {e}")))
}

fn parse_and_verify(text: &str) -> Result<wpso_tir::model::Module, RunError> {
    let module = Parser::new(text).parse().map_err(RunError::Parse)?;
    let report = Verifier::new(&module).verify();
    if !report.is_ok() {
        return Err(RunError::Verify(report.errors));
    }
    Ok(module)
}

fn run(args: &[String]) -> Result<(), RunError> {
    match args.first().map(String::as_str) {
        Some("verify") => {
            let Some(input) = args.get(1) else {
                return Err(RunError::Usage(USAGE.to_string()));
            };
            if args.len() > 2 {
                return Err(RunError::Usage(USAGE.to_string()));
            }
            let text = read(input)?;
            parse_and_verify(&text)?;
            println!("verified");
            Ok(())
        }
        Some("optimize") => {
            let mut input: Option<&String> = None;
            let mut output: Option<&String> = None;
            let mut report_path: Option<&String> = None;
            let mut index = 1;
            while index < args.len() {
                match args[index].as_str() {
                    "-o" => {
                        output = args.get(index + 1);
                        index += 2;
                    }
                    "--report" => {
                        let Some(path) = args.get(index + 1) else {
                            return Err(RunError::Usage(USAGE.to_string()));
                        };
                        report_path = Some(path);
                        index += 2;
                    }
                    _ if input.is_none() => {
                        input = Some(&args[index]);
                        index += 1;
                    }
                    _ => return Err(RunError::Usage(USAGE.to_string())),
                }
            }
            let (Some(input), Some(output)) = (input, output) else {
                return Err(RunError::Usage(USAGE.to_string()));
            };
            let text = read(input)?;
            let module = parse_and_verify(&text)?;
            let config = JobConfig::default();
            config
                .validate()
                .map_err(|e| RunError::Usage(e.to_string()))?;
            let (optimized, report) = optimize(&module, &config);
            let rendered = report.render();
            if let Some(path) = report_path {
                std::fs::write(path, &rendered)
                    .map_err(|e| RunError::Io(format!("{path}: {e}")))?;
            }
            if !report.admitted {
                // Fail closed: emit the verified baseline and the
                // rejection, never the unadmitted candidate.
                std::fs::write(output, &text)
                    .map_err(|e| RunError::Io(format!("{output}: {e}")))?;
                print!("{rendered}");
                eprintln!("candidate rejected; baseline written to {output}");
                return Err(RunError::Rejected(report.gate_error.unwrap_or_default()));
            }
            let printed = print_module(&optimized);
            std::fs::write(output, &printed).map_err(|e| RunError::Io(format!("{output}: {e}")))?;
            print!("{rendered}");
            Ok(())
        }
        _ => Err(RunError::Usage(USAGE.to_string())),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(RunError::Usage(message) | RunError::Rejected(message)) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
        Err(RunError::Io(message)) => {
            eprintln!("{message}");
            ExitCode::from(3)
        }
        Err(RunError::Parse(error)) => {
            eprintln!("{error}");
            ExitCode::from(1)
        }
        Err(RunError::Verify(errors)) => {
            for error in &errors {
                eprintln!("{error}");
            }
            ExitCode::from(1)
        }
    }
}
