use crate::{Report, cli::Cli, query};
use anyhow::{Context, Result, anyhow, ensure};
use jaq_core::{
    Ctx, Vars, data,
    load::{Arena, File, Loader},
    unwrap_valr,
};
use jaq_json::Val;
use std::{
    fmt::Write,
    io::{self, BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
};

pub fn jq(code: &str, path: &Path, raw: bool, cli: &Cli) -> Result<Report> {
    let reader: Box<dyn BufRead> = if path == Path::new("-") {
        Box::new(io::stdin().lock())
    } else {
        Box::new(BufReader::new(
            std::fs::File::open(path).with_context(|| path.display().to_string())?,
        ))
    };
    filter_json(code, reader, raw, cli)
}

pub fn filter_json(code: &str, mut reader: impl BufRead, raw: bool, cli: &Cli) -> Result<Report> {
    let defs = jaq_core::defs()
        .chain(jaq_std::defs())
        .chain(jaq_json::defs());
    let funs = jaq_core::funs()
        .chain(jaq_std::funs())
        .chain(jaq_json::funs());
    let arena = Arena::default();
    let modules = Loader::new(defs)
        .load(&arena, File { code, path: () })
        .map_err(|e| anyhow!("invalid jq filter: {e:?}"))?;
    let filter = jaq_core::Compiler::default()
        .with_funs(funs)
        .compile(modules)
        .map_err(|e| anyhow!("invalid jq filter: {e:?}"))?;
    if reader.fill_buf()?.starts_with(&[239, 187, 191]) {
        reader.consume(3)
    }
    let mut output = String::new();
    let mut limit = cli.budget as usize;
    let mut emitted = false;
    'inputs: for input in jaq_json::read::read_many(reader) {
        let ctx = Ctx::<data::JustLut<Val>>::new(&filter.lut, Vars::new([]));
        for result in filter
            .id
            .run((ctx, input.context("invalid JSON")?))
            .map(unwrap_valr)
        {
            let value = result.map_err(|e| anyhow!("jq: {e}"))?;
            if emitted {
                output.push('\n')
            }
            emitted = true;
            if raw && let Val::TStr(bytes) = &value {
                output.push_str(&String::from_utf8_lossy(bytes))
            } else {
                write!(output, "{value}")?
            }
            if query::enough(&output, &mut limit, cli) {
                break 'inputs;
            }
        }
    }
    Ok(Report {
        passthrough: !emitted && !cli.json,
        ..Report::ok(output)
    })
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Feed {
    Pr,
    Issue,
    Ci,
}

pub fn github(kind: Feed, repo: Option<&str>, limit: u32) -> Result<Report> {
    let (noun, fields) = match kind {
        Feed::Pr => (
            "pr",
            "number,title,author,headRefName,isDraft,reviewDecision,url",
        ),
        Feed::Issue => ("issue", "number,title,author,labels,url"),
        Feed::Ci => (
            "run",
            "databaseId,workflowName,headBranch,status,conclusion,url",
        ),
    };
    let Ok(exe) = which::which("gh") else {
        return public_github(kind, repo, limit);
    };
    let mut cmd = Command::new(exe);
    cmd.args([
        noun,
        "list",
        "--json",
        fields,
        "--limit",
        &limit.to_string(),
    ]);
    if let Some(repo) = repo {
        cmd.arg(format!("--repo={repo}"));
    }
    let output = cmd
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .output()
        .context("start gh")?;
    ensure!(
        output.status.success(),
        "gh {noun}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    summarize(kind, &output.stdout)
}

fn public_github(kind: Feed, repo: Option<&str>, limit: u32) -> Result<Report> {
    let origin;
    let repo = if let Some(repo) = repo {
        repo
    } else {
        origin = query::git(&["remote", "get-url", "origin"], None).unwrap_or_default();
        let path = origin
            .strip_prefix("https://github.com/")
            .or_else(|| origin.strip_prefix("git@github.com:"))
            .or_else(|| origin.strip_prefix("ssh://git@github.com/"))
            .context("specify -R OWNER/REPO or install and authenticate gh")?;
        path.trim_end_matches('/').trim_end_matches(".git")
    };
    ensure!(
        repo.split('/').count() == 2
            && repo.split('/').all(|s| !matches!(s, "" | "." | "..")
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))),
        "expected OWNER/REPO"
    );
    let endpoint = match kind {
        Feed::Pr => format!("repos/{repo}/pulls?state=open&per_page={limit}"),
        Feed::Issue => {
            format!("search/issues?q=repo:{repo}+is:issue+is:open&sort=created&per_page={limit}")
        }
        Feed::Ci => format!("repos/{repo}/actions/runs?per_page={limit}"),
    };
    static PUBLIC: std::sync::LazyLock<ureq::Agent> = std::sync::LazyLock::new(|| {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(20)))
            .build();
        ureq::Agent::new_with_config(config)
    });
    let mut response=PUBLIC.get(format!("https://api.github.com/{endpoint}"))
        .header("User-Agent","ye-cli").call().context("GitHub public API request failed. For private repositories install and authenticate gh")?;
    let data: serde_json::Value = serde_json::from_reader(
        response
            .body_mut()
            .with_config()
            .limit(32 * 1024 * 1024)
            .reader(),
    )?;
    let rows = match kind {
        Feed::Pr => &data,
        Feed::Issue => &data["items"],
        Feed::Ci => &data["workflow_runs"],
    };
    let rows=rows.as_array().context("invalid GitHub response")?.iter().map(|row|serde_json::json!({
        "number":row["number"],"title":row["title"],"author":row["user"],"labels":row["labels"],
        "isDraft":row["draft"],"headRefName":row["head"]["ref"],"url":row["html_url"],
        "workflowName":row["name"],"headBranch":row["head_branch"],"databaseId":row["id"],
        "status":row["status"],"conclusion":row["conclusion"]
    })).collect();
    Ok(format_rows(kind, rows))
}

fn summarize(kind: Feed, bytes: &[u8]) -> Result<Report> {
    let rows: Vec<serde_json::Value> =
        serde_json::from_slice(bytes).context("invalid gh response")?;
    Ok(format_rows(kind, rows))
}

fn format_rows(kind: Feed, rows: Vec<serde_json::Value>) -> Report {
    let mut lines = vec![];
    for row in rows {
        let field = |k: &str| row[k].as_str().unwrap_or("");
        let author = row["author"]["login"].as_str().unwrap_or("unknown");
        let summary = match kind {
            Feed::Pr => format!(
                "#{} {} {} @{} {}",
                row["number"],
                if row["isDraft"] == true {
                    "DRAFT"
                } else {
                    field("reviewDecision")
                },
                field("headRefName"),
                author,
                field("title")
            ),
            Feed::Issue => {
                let labels = row["labels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v["name"].as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    "#{} @{} {} {}",
                    row["number"],
                    author,
                    labels,
                    field("title")
                )
            }
            Feed::Ci => format!(
                "{} {} {} {}",
                row["databaseId"],
                if field("conclusion").is_empty() {
                    field("status")
                } else {
                    field("conclusion")
                },
                field("workflowName"),
                field("headBranch")
            ),
        };
        lines.push(format!(
            "{} {}",
            summary.split_whitespace().collect::<Vec<_>>().join(" "),
            field("url")
        ));
    }
    Report::ok(if lines.is_empty() {
        "No results".into()
    } else {
        lines.join("\n")
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn github_feeds() {
        for (kind, json, expected) in [
            (
                Feed::Pr,
                r#"[{"number":42,"author":{"login":"ava"},"isDraft":true,"headRefName":"fix","title":"Patch","url":"link"}]"#,
                "#42 DRAFT fix @ava Patch link",
            ),
            (
                Feed::Issue,
                r#"[{"number":6,"author":{"login":"eve"},"labels":[{"name":"bug"}],"title":"Fail","url":"link"}]"#,
                "#6 @eve bug Fail link",
            ),
            (
                Feed::Ci,
                r#"[{"databaseId":88,"workflowName":"Build","status":"completed","conclusion":"failure","headBranch":"main","url":"link"}]"#,
                "88 failure Build main link",
            ),
        ] {
            assert_eq!(summarize(kind, json.as_bytes()).unwrap().text, expected);
        }
        assert!(summarize(Feed::Ci, b"invalid").is_err());
    }
}
