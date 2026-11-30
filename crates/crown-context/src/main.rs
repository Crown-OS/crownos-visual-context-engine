//! `crown-context`: the engine from a terminal.

mod util;

use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use context_protocol::context::{ActionRecorded, Client, ContextChanged, Event, SegmentClosed};
use context_protocol::{
    CommandReport, ForgetRequest, Granularity, Redaction, ResultKind, SearchQuery, TimeSelector,
    TimelineQuery,
};

use crate::util::time::{clock, duration_text};

const REPLY_TIMEOUT: Option<Duration> = Some(Duration::from_secs(10));
/// The hook runs in the background of the shell. It stops soon when the engine is slow.
const HOOK_REPLY_TIMEOUT: Option<Duration> = Some(Duration::from_secs(1));

#[derive(Debug, Parser)]
#[command(name = "crown-context", about, version)]
struct Cli {
    /// Print replies as JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Whether the engine observes, and how it is doing.
    Status,
    /// What the user is doing right now.
    Context,
    /// Follow context changes and closed segments as they happen.
    Tail,
    /// Segments and episodes over a time range.
    Timeline {
        #[arg(long, conflicts_with_all = ["yesterday", "hours"])]
        today: bool,
        #[arg(long)]
        yesterday: bool,
        /// The last N hours.
        #[arg(long)]
        hours: Option<u32>,
        #[arg(long, default_value_t = 0.0)]
        min_importance: f32,
        /// Group by episode.
        #[arg(long)]
        episodes: bool,
    },
    /// Search the text seen on screen and the places visited.
    Search {
        text: Vec<String>,
        #[arg(long, default_value_t = 10)]
        limit: u32,
    },
    /// Forget everything in a stretch of time.
    Forget {
        #[arg(long)]
        last_minutes: u32,
        #[arg(long)]
        app: Option<String>,
    },
    /// Stop observing; without seconds, until resumed.
    Pause {
        #[arg(long, default_value_t = 0)]
        seconds: u64,
    },
    /// Observe again.
    Resume,
    /// The most likely next actions, most likely first.
    Predict {
        #[arg(long, default_value_t = 5)]
        count: u32,
    },
    /// The context pack an assistant gets: context, predictions, actions, facts, preferences,
    /// screen text and related memories.
    Pack {
        #[arg(long, default_value_t = 1_000)]
        budget_tokens: u32,
    },
    /// Report a finished shell command. The CrownOS shell hook calls this after each command;
    /// only the program and its subcommand leave this process.
    #[command(hide = true)]
    ShellHook {
        #[arg(long)]
        exit: i32,
        #[arg(long)]
        duration_ms: u64,
        #[arg(long)]
        cwd: String,
        /// The command line as the shell saw it.
        #[arg(last = true)]
        line: Vec<String>,
    },
}

fn connect() -> Result<Client> {
    Client::connect().context("crown-contextd is not running")
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Command::ShellHook {
        exit,
        duration_ms,
        cwd,
        line,
    } = &cli.command
    {
        return report_command(*exit, *duration_ms, cwd, &line.join(" "));
    }
    let mut client = connect()?;
    match cli.command {
        Command::Status => {
            let pending = client.status()?;
            let status = client.wait(pending, REPLY_TIMEOUT)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                println!(
                    "{:?}{} · compositor {} · {} observations seen, {} dropped · {} open segment(s)",
                    status.state,
                    status
                        .pause_reason
                        .map(|reason| format!(" ({reason})"))
                        .unwrap_or_default(),
                    if status.compositor_connected {
                        "connected"
                    } else {
                        "absent"
                    },
                    status.observations_seen,
                    status.observations_dropped,
                    status.open_segments
                );
            }
        }
        Command::Context => {
            let pending = client.current_context()?;
            let context = client.wait(pending, REPLY_TIMEOUT)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&context)?);
            } else {
                print_context(&context);
            }
        }
        Command::Tail => {
            client.subscribe_blocking::<ContextChanged>(REPLY_TIMEOUT)?;
            client.subscribe_blocking::<SegmentClosed>(REPLY_TIMEOUT)?;
            client.subscribe_blocking::<ActionRecorded>(REPLY_TIMEOUT)?;
            loop {
                while let Some(event) = client.next_event() {
                    match event {
                        Event::ContextChanged(ContextChanged { context }) if cli.json => {
                            println!("{}", serde_json::to_string(&context)?);
                        }
                        Event::ContextChanged(ContextChanged { context }) => {
                            print_context(&context)
                        }
                        Event::ActionRecorded(ActionRecorded { action }) if cli.json => {
                            println!("{}", serde_json::json!({ "action": action }));
                        }
                        Event::ActionRecorded(ActionRecorded { action }) => {
                            println!("action {action}");
                        }
                        Event::SegmentClosed(SegmentClosed { segment }) if cli.json => {
                            println!("{}", serde_json::to_string(&segment)?);
                        }
                        Event::SegmentClosed(SegmentClosed { segment }) => {
                            println!(
                                "segment {} {}–{} {} {} {:?} {} active, importance {:.2}",
                                segment.id,
                                clock(segment.range.start),
                                clock(segment.range.end),
                                segment.app_key,
                                segment.doc_key,
                                segment.label,
                                duration_text(segment.active),
                                segment.importance
                            );
                        }
                        Event::CaptureStateChanged(changed) => {
                            println!("capture {:?}", changed.state)
                        }
                    }
                }
                util::wait::readable(&client)?;
                client.handle_readable()?;
            }
        }
        Command::Timeline {
            today: _,
            yesterday,
            hours,
            min_importance,
            episodes,
        } => {
            let time = match (yesterday, hours) {
                (true, _) => TimeSelector::Yesterday,
                (false, Some(hours)) => TimeSelector::LastHours(hours),
                (false, None) => TimeSelector::Today,
            };
            let pending = client.timeline(TimelineQuery {
                time,
                granularity: if episodes {
                    Granularity::Episode
                } else {
                    Granularity::Segment
                },
                min_importance,
                app_key: None,
            })?;
            let timeline = client.wait(pending, REPLY_TIMEOUT)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&timeline)?);
            } else if episodes {
                for episode in &timeline.episodes {
                    println!(
                        "{}–{} {:?} {} ({} segments)",
                        clock(episode.range.start),
                        clock(episode.range.end),
                        episode.label,
                        episode.title,
                        episode.segments.len()
                    );
                }
            } else {
                for segment in &timeline.segments {
                    println!(
                        "{}–{} {:<22} {:?} {}",
                        clock(segment.range.start),
                        clock(segment.range.end),
                        segment.app_key,
                        segment.label,
                        segment.title
                    );
                }
            }
        }
        Command::Search { text, limit } => {
            if text.is_empty() {
                bail!("search needs words");
            }
            let pending = client.search(SearchQuery {
                text: text.join(" "),
                time: None,
                app_key: None,
                kinds: vec![ResultKind::Segment],
                limit,
                redaction: Redaction::Snippets,
            })?;
            let results = client.wait(pending, REPLY_TIMEOUT)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&results)?);
            } else {
                for hit in &results.hits {
                    println!(
                        "{:.2} {} {} {} {}",
                        hit.score,
                        clock(hit.t_start),
                        hit.app_key,
                        hit.title,
                        hit.snippet.as_deref().unwrap_or("")
                    );
                }
                println!("{} hits in {} ms", results.hits.len(), results.took_ms);
            }
        }
        Command::Forget { last_minutes, app } => {
            let pending = client.forget(ForgetRequest {
                time: TimeSelector::LastMinutes(last_minutes),
                app_key: app,
                cascade: true,
            })?;
            let report = client.wait(pending, REPLY_TIMEOUT)?;
            println!("{}", serde_json::to_string(&report)?);
        }
        Command::Pause { seconds } => client.pause(seconds)?,
        Command::Resume => client.resume()?,
        Command::Predict { count } => {
            let pending = client.predict_next(count)?;
            let predictions = client.wait(pending, REPLY_TIMEOUT)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&predictions)?);
            } else {
                for next in predictions {
                    println!(
                        "{:>5.1} %  {}  ({})",
                        next.probability * 100.0,
                        next.action,
                        next.source
                    );
                }
            }
        }
        Command::Pack { budget_tokens } => {
            let pending = client.context_pack(budget_tokens)?;
            let pack = client.wait(pending, REPLY_TIMEOUT)?;
            println!("{}", serde_json::to_string_pretty(&pack)?);
        }
        Command::ShellHook { .. } => {}
    }
    Ok(())
}

/// Sends the head of `line` and nothing else. A line the policy keeps nothing of, or an engine
/// that is not running, is not an error: the shell must never show one.
fn report_command(exit_code: i32, duration_ms: u64, directory: &str, line: &str) -> Result<()> {
    let Some(head) = context_policy::command_head(line) else {
        return Ok(());
    };
    let Ok(mut client) = Client::connect() else {
        return Ok(());
    };
    let pending = client.report_command(CommandReport {
        head,
        directory: directory.to_owned(),
        exit_code,
        duration_ms,
    })?;
    let _ = client.wait(pending, HOOK_REPLY_TIMEOUT);
    Ok(())
}

fn print_context(context: &context_protocol::CurrentContext) {
    match &context.focus {
        Some(focus) => println!(
            "{} {} — {} [{}]{}",
            clock(context.t),
            focus.app.name,
            focus.title,
            focus.doc_key,
            context
                .activity
                .as_ref()
                .map(|activity| format!(
                    " {:?} {:.0}%",
                    activity.label,
                    activity.confidence * 100.0
                ))
                .unwrap_or_default()
        ),
        None => println!("{} nothing focused", clock(context.t)),
    }
}
