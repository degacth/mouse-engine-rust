mod config;
mod mover;

use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread::sleep;
use std::time::Duration;

use clap::Parser;

use crate::config::Config;
use crate::mover::Mover;

/// Moves the mouse pointer on a timer so the session never goes idle.
#[derive(Parser, Debug)]
#[command(name = "mouse-engine", version, about)]
struct Cli {
    /// Seconds between two moves
    #[arg(short, long, value_name = "SECONDS")]
    interval: Option<u64>,

    /// Offset of a single move, in pixels
    #[arg(short, long, value_name = "PIXELS")]
    step: Option<u16>,

    /// Path to a config file, defaults to $XDG_CONFIG_HOME/mouse-engine/config.toml
    #[arg(short, long, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Move the pointer once and exit
    #[arg(long)]
    once: bool,

    /// Print the effective settings without touching the pointer
    #[arg(long)]
    dry_run: bool,

    /// Print every move
    #[arg(short, long)]
    verbose: bool,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("mouse-engine: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), Box<dyn Error>> {
    let config = Config::load(cli.config.as_deref())?.with_overrides(cli.interval, cli.step);
    config.validate()?;

    if cli.dry_run {
        println!("interval: {}s", config.interval_secs);
        println!("step: {}px", config.step);
        println!("dry run: the pointer was not moved");
        return Ok(());
    }

    let mut mover = Mover::connect()?;

    if cli.once {
        let movement = mover.jiggle(i32::from(config.step))?;
        println!("{movement:?}");
        return Ok(());
    }

    eprintln!(
        "mouse-engine: interval {}s, step {}px. Press Ctrl+C to stop.",
        config.interval_secs, config.step
    );

    loop {
        let movement = mover.jiggle(i32::from(config.step))?;
        if cli.verbose {
            eprintln!(
                "moved pointer ({}, {}) -> ({}, {})",
                movement.from.0, movement.from.1, movement.to.0, movement.to.1
            );
        }
        sleep(Duration::from_secs(config.interval_secs));
    }
}
