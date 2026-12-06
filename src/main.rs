mod config;
mod hotkeys;
mod mover;

use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread::sleep;
use std::time::{Duration, Instant};

use clap::Parser;

use crate::config::Config;
use crate::hotkeys::{Action, Hotkeys};
use crate::mover::Mover;

/// Polling period of the keyboard driver, about 60 ticks per second.
const TICK: Duration = Duration::from_millis(16);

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

    /// Disable Ctrl+Super+HJKL keyboard control
    #[arg(long)]
    no_hotkeys: bool,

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
    let mut config = Config::load(cli.config.as_deref())?.with_overrides(cli.interval, cli.step);
    if cli.no_hotkeys {
        config.hotkeys.enabled = false;
    }
    config.validate()?;

    if cli.dry_run {
        println!("interval: {}s", config.interval_secs);
        println!("step: {}px", config.step);
        if config.hotkeys.enabled {
            println!(
                "hotkeys: Ctrl+Super+HJKL moves, U clicks; step {}px, fast {}px (Shift), slow {}px (Alt+Shift)",
                config.hotkeys.step, config.hotkeys.fast_step, config.hotkeys.slow_step
            );
        } else {
            println!("hotkeys: off");
        }
        println!("dry run: the pointer was not moved");
        return Ok(());
    }

    let (conn, screen) = x11rb::connect(None)?;
    let mut mover = Mover::new(&conn, screen)?;

    if cli.once {
        let movement = mover.jiggle(i32::from(config.step))?;
        println!("{movement:?}");
        return Ok(());
    }

    let mut hotkeys = if config.hotkeys.enabled {
        Some(Hotkeys::grab(&conn, screen, config.hotkeys)?)
    } else {
        None
    };

    eprintln!(
        "mouse-engine: interval {}s, step {}px. Press Ctrl+C to stop.",
        config.interval_secs, config.step
    );
    if hotkeys.is_some() {
        eprintln!("mouse-engine: hold Ctrl+Super and HJKL to move, U to click");
    }

    let mut last_jiggle = Instant::now();
    let mut manual = false;

    loop {
        let action = match &mut hotkeys {
            Some(hotkeys) => hotkeys.poll()?,
            None => Action::default(),
        };

        if action.click {
            mover.click()?;
            if cli.verbose {
                eprintln!("keyboard: click");
            }
            manual = true;
            last_jiggle = Instant::now();
        }

        match action.move_to {
            Some(plan) => {
                let movement = mover.slide(plan.dx, plan.dy, plan.step)?;
                if cli.verbose && !manual {
                    eprintln!(
                        "keyboard: moving from ({}, {})",
                        movement.from.0, movement.from.1
                    );
                }
                // The user is active, so the idle jiggle has nothing to do.
                manual = true;
                last_jiggle = Instant::now();
            }
            None => {
                if manual {
                    manual = false;
                    if cli.verbose {
                        eprintln!("keyboard: stopped");
                    }
                }
                if last_jiggle.elapsed() >= Duration::from_secs(config.interval_secs) {
                    let movement = mover.jiggle(i32::from(config.step))?;
                    if cli.verbose {
                        eprintln!(
                            "moved pointer ({}, {}) -> ({}, {})",
                            movement.from.0, movement.from.1, movement.to.0, movement.to.1
                        );
                    }
                    last_jiggle = Instant::now();
                }
            }
        }

        sleep(TICK);
    }
}
