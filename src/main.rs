mod config;
mod parser;
mod pull;
mod range;
mod view;

use anyhow::{Context, Result};
use chrono::NaiveDate;
use clap::{Parser, Subcommand};
use range::RangeKind;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "icaru", about = "iCal calendar viewer/syncer")]
struct Cli {
    /// Data directory (defaults to ~/.icaru/)
    #[arg(short = 'd', long, global = true)]
    dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Show today's events (default)
    Today,
    /// Show yesterday's events
    Yesterday,
    /// Show tomorrow's events
    Tomorrow,
    /// Show events for a specific date (YYYY-MM-DD)
    Date { date: NaiveDate },
    /// Show events for the current week (Monday–Sunday)
    ThisWeek,
    /// Show events for next week
    NextWeek,
    /// Show events for last week
    LastWeek,
    /// Show events for the current month
    ThisMonth,
    /// Show events for next month
    NextMonth,
    /// Show events for last month
    LastMonth,
    /// Show events for the next N days starting from today
    Days { n: u32 },
    /// Sync calendars from Google Calendar
    Pull,
}

fn data_dir(dir_opt: &Option<PathBuf>) -> Result<PathBuf> {
    if let Some(d) = dir_opt {
        return Ok(d.clone());
    }
    let home = home::home_dir().context("could not determine home directory")?;
    Ok(home.join(".icaru"))
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let command = cli.command.unwrap_or(Commands::Today);

    if let Commands::Pull = command {
        let data_dir = data_dir(&cli.dir)?;
        let cfg = config::load_config(&data_dir)?;
        let fetcher = pull::UreqFetcher;
        let mut synced = 0;
        for cal in &cfg.cals {
            if let Some(url) = &cal.url {
                let dest = data_dir.join(&cal.file);
                println!("syncing: {} → {}", cal.name, dest.display());
                pull::pull_calendar(&fetcher, url, &dest)
                    .with_context(|| format!("failed to sync {}", cal.name))?;
                synced += 1;
            }
        }
        println!("synced {} calendar(s)", synced);
        return Ok(());
    }

    let today = chrono::Local::now().date_naive();
    let kind = command_to_range_kind(&command, today);
    let (from, to) = range::compute_range(kind, today)?;

    let data_dir = data_dir(&cli.dir)?;
    let cfg = config::load_config(&data_dir).unwrap_or_else(|e| {
        eprintln!("warning: could not load config: {:#}", e);
        config::Config { cals: vec![] }
    });

    let mut all_events: Vec<parser::Event> = Vec::new();
    for cal in &cfg.cals {
        let path = data_dir.join(&cal.file);
        if !path.exists() {
            continue;
        }
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let events = parser::parse_ics(&content, &cal.name, &cal.color)
            .with_context(|| format!("failed to parse {}", cal.name))?;
        all_events.extend(events);
    }

    let all_events = parser::expand_recurring(all_events, from, to);
    let filtered = view::filter_events(&all_events, from, to);
    if filtered.is_empty() {
        println!("No events to display");
    } else {
        print!("{}", view::format_events(&filtered));
    }
    Ok(())
}

fn command_to_range_kind(command: &Commands, today: NaiveDate) -> RangeKind {
    match command {
        Commands::Today => RangeKind::Single(today),
        Commands::Yesterday => RangeKind::Single(today - chrono::Duration::days(1)),
        Commands::Tomorrow => RangeKind::Single(today + chrono::Duration::days(1)),
        Commands::Date { date } => RangeKind::Single(*date),
        Commands::ThisWeek => RangeKind::ThisWeek,
        Commands::NextWeek => RangeKind::NextWeek,
        Commands::LastWeek => RangeKind::LastWeek,
        Commands::ThisMonth => RangeKind::ThisMonth,
        Commands::NextMonth => RangeKind::NextMonth,
        Commands::LastMonth => RangeKind::LastMonth,
        Commands::Days { n } => RangeKind::Days(*n),
        Commands::Pull => unreachable!("Pull handled earlier"),
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {:#}", e);
        std::process::exit(1);
    }
}
