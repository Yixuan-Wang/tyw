mod config;
mod util;

// Subcommands
mod agent;
mod py;
mod tg;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use clap_verbosity_flag::{OffLevel, Verbosity};

use config::AppConfig;

#[derive(Parser)]
#[command(name = "tyw", about = "Yixuan \"Tom\" Wang's command line utilities")]
struct Cli {
    /// Config file (default: `$XDG_CONFIG_HOME/tyw.toml`)
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    #[command(flatten)]
    verbose: Verbosity<OffLevel>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Python utilities
    #[command(subcommand)]
    Py(py::Commands),
    /// Telegram utilities
    #[command(subcommand)]
    Tg(tg::Commands),
    /// Coding agent utilities
    #[command(subcommand)]
    Agent(agent::Commands),
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    env_logger::Builder::new()
        .filter_level(cli.verbose.log_level_filter())
        .target(env_logger::Target::Stderr)
        .init();

    let config = AppConfig::load(cli.config.as_deref())?;

    match cli.command {
        Commands::Py(command) => py::dispatch(&config.py, command),
        Commands::Tg(command) => tg::dispatch(&config.tg, command),
        Commands::Agent(command) => agent::dispatch(command),
    }
}
