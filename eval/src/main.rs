//! `context-eval generate`: a synthetic day as JSON, for replay and for tests.

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use context_eval::{Scenario, generate};

#[derive(Debug, Parser)]
#[command(name = "context-eval", about, version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Write a replay trace and a separate Suja eval-context fixture.
    Terminal {
        #[arg(long, default_value_t = 1)]
        seed: u64,
        #[arg(long)]
        ocr: bool,
        #[arg(long)]
        switch_focus: bool,
        #[arg(long)]
        cases: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Write a synthetic trace.
    Generate {
        #[arg(long, default_value_t = 1)]
        seed: u64,
        #[arg(long, value_enum, default_value_t = ScenarioArg::Workday)]
        scenario: ScenarioArg,
        /// Where to write; stdout when absent.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ScenarioArg {
    Workday,
    Short,
}

impl From<ScenarioArg> for Scenario {
    fn from(scenario: ScenarioArg) -> Self {
        match scenario {
            ScenarioArg::Workday => Self::Workday,
            ScenarioArg::Short => Self::Short,
        }
    }
}

fn main() -> Result<()> {
    let (trace, out) = match Cli::parse().command {
        Command::Generate {
            seed,
            scenario,
            out,
        } => (generate(scenario.into(), seed), out),
        Command::Terminal {
            seed,
            ocr,
            switch_focus,
            cases,
            out,
        } => {
            anyhow::ensure!(
                out.as_ref() != Some(&cases),
                "use separate trace and case files"
            );
            let (trace, scene) = context_eval::terminal::generate(seed, ocr, switch_focus);
            std::fs::write(&cases, ron::to_string(std::slice::from_ref(&scene))?)
                .context("write Suja fixture")?;
            (trace, out)
        }
    };
    let json = trace.to_json().context("rendering the trace")?;
    match out {
        Some(path) => {
            std::fs::write(&path, json).with_context(|| format!("writing {}", path.display()))
        }
        None => {
            println!("{json}");
            Ok(())
        }
    }
}
