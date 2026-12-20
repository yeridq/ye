use crate::storage::private;
use crate::{
    Report, checks,
    cli::{Cli, Verify},
    edit, query, storage,
};
use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use std::{collections::BTreeMap, path::Path};

#[derive(Subcommand)]
pub enum Memory {
    #[command(about = "Create an onboarding note from project files and the verification plan")]
    Init,
    #[command(about = "List names, optionally under a topic")]
    List {
        topic: Option<String>,
    },
    #[command(visible_alias = "read", about = "Read a note, use --raw for full text")]
    Get {
        name: String,
    },
    #[command(
        visible_alias = "write",
        about = "Save a note, omit text to read stdin"
    )]
    Set {
        name: String,
        text: Option<String>,
    },
    #[command(about = "Replace a literal phrase or regex within a note")]
    Edit {
        name: String,
        from: String,
        to: String,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        regex: bool,
    },
    Rename {
        name: String,
        to: String,
    },
    Delete {
        name: String,
    },
}

fn validate(name: &str) -> Result<()> {
    ensure!(
        name.len() <= 200
            && name.split('/').all(|part| !part.trim().is_empty()
                && !matches!(part, "." | "..")
                && !part.contains(['\\', '\n', '\r'])
                && !part.chars().any(char::is_control)),
        "invalid memory name · use topic/name"
    );
    Ok(())
}

fn onboarding(cli: &Cli) -> Result<String> {
    let root = storage::project()?;
    ensure!(
        std::env::current_dir()?.canonicalize()? == root,
        "run memory init from the project root"
    );
    let mut counts = BTreeMap::new();
    let mut files = Vec::new();
    for p in query::discover(std::path::Path::new("."))? {
        if crate::navigation::language(&p).is_some() {
            *counts
                .entry(p.extension().unwrap().to_string_lossy().to_string())
                .or_insert(0usize) += 1;
        }
        if p.parent().is_some_and(|parent| {
            parent == std::path::Path::new(".") || parent.as_os_str().is_empty()
        }) && crate::brief::allowed(&p)
        {
            files.push(query::name(&p));
        }
    }
    let plan = checks::verify(
        &Verify {
            affected: false,
            actions: false,
            plan: true,
            file: None,
            jobs: None,
            fail_fast: false,
            timeout: None,
        },
        cli,
    )
    .map(|r| r.text)
    .unwrap_or_else(|e| e.to_string());
    Ok(format!(
        "Project {}\nRoot files {}\nSource counts {}\nVerification plan\n{plan}",
        root.file_name().unwrap_or_default().to_string_lossy(),
        files.join(", "),
        serde_json::to_string(&counts)?
    ))
}

pub(crate) fn migrate(dir: &Path) -> Result<()> {
    private::migrate(&dir.join("memory.ye"), private::NOTES, |notes| {
        for name in notes.keys() {
            validate(name)?;
        }
        Ok(())
    })
}

pub(crate) fn purge() -> Result<bool> {
    let dir = storage::workspace_dir(&storage::base_dir()?)?;
    migrate(&dir)?;
    if !dir.try_exists()? {
        return Ok(false);
    }
    let _lock = private::lock(&dir)?;
    private::delete(&dir.join("memory.ye"))
}

pub fn run(command: &Memory, cli: &Cli) -> Result<Report> {
    let dir = storage::workspace_dir(&storage::base_dir()?)?;
    let path = dir.join("memory.ye");
    if !cli.no_store {
        migrate(&dir)?;
    }
    let write = !matches!(command, Memory::List { .. } | Memory::Get { .. });
    let mut body = None;
    let _lock = if write {
        ensure!(!cli.no_store, "memory writes disabled by --no-store");
        match command {
            Memory::Set { text, .. } => body = Some(edit::input(text.as_deref())?),
            Memory::Init => body = Some(onboarding(cli)?),
            _ => (),
        }
        Some(private::lock(&dir)?)
    } else {
        None
    };
    let mut notes = private::load(&path, private::NOTES)?.unwrap_or_default();
    let message = match command {
        Memory::List { topic } => {
            let names = notes
                .keys()
                .filter(|k| {
                    topic
                        .as_ref()
                        .is_none_or(|t| *k == t || k.starts_with(&format!("{t}/")))
                })
                .cloned()
                .collect::<Vec<_>>();
            return Ok(Report::ok(if names.is_empty() {
                "No memories".into()
            } else {
                names.join("\n")
            }));
        }
        Memory::Get { name } => {
            return Ok(Report::ok(
                notes.get(name).context("memory not found")?.clone(),
            ));
        }
        Memory::Set { .. } | Memory::Init => {
            let name = if let Memory::Set { name, .. } = command {
                name.as_str()
            } else {
                ensure!(
                    !notes.contains_key("onboarding"),
                    "onboarding note already exists"
                );
                "onboarding"
            };
            validate(name)?;
            let text = body.unwrap();
            ensure!(!text.trim().is_empty(), "empty memory");
            notes.insert(name.into(), text);
            format!("Saved {name}")
        }
        Memory::Edit {
            name,
            from,
            to,
            all,
            regex,
        } => {
            ensure!(!from.is_empty(), "provide a nonempty pattern");
            let note = notes.get_mut(name).context("memory not found")?;
            let pattern = regex::Regex::new(&if *regex {
                from.clone()
            } else {
                regex::escape(from)
            })?;
            let count = pattern.find_iter(note).count();
            ensure!(
                count == 1 || (*all && count > 0),
                "found {count} matches · expected one or use --all"
            );
            let mut out = String::new();
            let mut prev = 0;
            for captures in pattern.captures_iter(note) {
                let hit = captures.get(0).unwrap();
                out.push_str(&note[prev..hit.start()]);
                if *regex {
                    captures.expand(to, &mut out);
                } else {
                    out.push_str(to);
                }
                ensure!(
                    out.len() <= 256 * 1024,
                    "memory limit exceeded (256 KiB per note)"
                );
                prev = hit.end();
            }
            out.push_str(&note[prev..]);
            *note = out;
            format!("Edited {name}")
        }
        Memory::Rename { name, to } => {
            validate(to)?;
            ensure!(!notes.contains_key(to), "destination already exists");
            let text = notes.remove(name).context("memory not found")?;
            notes.insert(to.clone(), text);
            format!("Renamed {name} to {to}")
        }
        Memory::Delete { name } => {
            notes.remove(name).context("memory not found")?;
            format!("Deleted {name}")
        }
    };
    ensure!(
        notes.values().all(|s| s.len() <= 256 * 1024)
            && notes.values().map(String::len).sum::<usize>() <= 8 * 1024 * 1024,
        "memory limit exceeded (256 KiB per note, 8 MiB total)"
    );
    if notes.is_empty() {
        private::delete(&path)?;
    } else {
        private::save(&path, &notes, private::NOTES, true)?;
    }
    Ok(Report::ok(message))
}
