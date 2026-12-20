use crate::{
    Report, checks,
    cli::{Cli, Verify},
};
use anyhow::Result;
use clap::Subcommand;
use std::path::PathBuf;

mod kits;
pub(crate) use kits::{migrate_kits, purge_kits};
mod media;
mod start;
mod suggest;

pub(crate) use start::{automatic, task_file};
pub use suggest::hint;

#[derive(Subcommand)]
pub enum Creation {
    #[command(
        about = "Read a creation task and install compatible built-in tools in a fresh directory"
    )]
    Start(start::Start),
    #[command(about = "Create a project without replacing files")]
    Init {
        #[arg(value_enum)]
        profile: kits::Profile,
        #[arg(default_value = ".")]
        directory: PathBuf,
        #[arg(long)]
        plan: bool,
    },
    #[command(about = "List kits, preview one, or install its files with --into DIR")]
    Kit {
        name: Option<String>,
        #[arg(long, requires = "name")]
        into: Option<PathBuf>,
    },
    #[command(
        about = "Run ye.build.json, an explicit -f recipe or detected checks, stopping on failure"
    )]
    Build {
        #[arg(long)]
        plan: bool,
        #[arg(short, long)]
        file: Option<PathBuf>,
        #[arg(short = 'j', long, requires = "file", value_parser = clap::value_parser!(u8).range(1..=8), help = "Run independent explicit steps in groups of N without stdin. Default 1. A failed group finishes before later groups are skipped")]
        jobs: Option<u8>,
        #[arg(short = 't', long, value_parser = clap::value_parser!(u64).range(1..))]
        timeout: Option<u64>,
    },
    #[command(about = "Check a local page, image, video or 3D asset and optionally capture a PNG")]
    Inspect(media::Inspect),
    #[command(about = "Restore missing starter files and normalize UTF-8 BOMs and final newlines")]
    Fix {
        #[arg(value_enum)]
        profile: Option<kits::Profile>,
        #[arg(long)]
        plan: bool,
    },
    #[command(about = "Save selected local source files as a private, reusable kit")]
    Remember {
        name: String,
        #[arg(required_unless_present = "forget", conflicts_with = "forget")]
        files: Vec<PathBuf>,
        #[arg(long)]
        forget: bool,
    },
    #[command(
        subcommand,
        about = "Build, light, render, export and validate Blender scenes"
    )]
    Blender(media::Blender),
}

impl Creation {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Start(_) => "start",
            Self::Init { .. } => "init",
            Self::Kit { .. } => "kit",
            Self::Build { .. } => "build",
            Self::Inspect(_) => "inspect",
            Self::Fix { .. } => "fix",
            Self::Remember { .. } => "remember",
            Self::Blender(_) => "blender",
        }
    }
}

pub fn execute(action: &Creation, cli: &Cli) -> Result<Report> {
    match action {
        Creation::Start(start) => start::execute(start, cli),
        Creation::Init {
            profile,
            directory,
            plan,
        } => kits::init(*profile, directory, *plan),
        Creation::Kit { name, into } => kits::kit(name.as_deref(), into.as_deref(), cli.no_store),
        Creation::Build {
            plan,
            file,
            jobs,
            timeout,
        } => {
            let recipe = PathBuf::from("ye.build.json");
            let file = match file {
                Some(path) => Some(path.clone()),
                None => recipe.try_exists()?.then_some(recipe),
            };
            checks::verify(
                &Verify {
                    affected: false,
                    actions: false,
                    plan: *plan,
                    file,
                    jobs: *jobs,
                    fail_fast: true,
                    timeout: *timeout,
                },
                cli,
            )
        }
        Creation::Inspect(options) => media::inspect(options, cli),
        Creation::Fix { profile, plan } => kits::fix(*profile, *plan),
        Creation::Remember {
            name,
            files,
            forget,
        } => kits::remember(name, files, *forget, cli.no_store),
        Creation::Blender(media::Blender::Build(options)) => media::build(options, cli),
    }
}
