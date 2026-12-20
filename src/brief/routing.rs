//! Deterministic, local intent selection. Never interpret task text as a command line.
use super::{MAX_SCAN, allowed, path_name, read, referenced, requested_tools, structure};
use crate::navigation;
use regex::Regex;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Default)]
pub(super) struct Plan {
    pub args: Vec<OsString>,
    pub note: Option<&'static str>,
}

impl Plan {
    fn command(name: &str) -> Self {
        Self {
            args: vec![name.into()],
            note: None,
        }
    }

    fn add(&mut self, arg: impl Into<OsString>) {
        self.args.push(arg.into());
    }
}

// Match whole words and phrases. Punctuation and whitespace are separators.
fn normalized(task: &str) -> String {
    let mut result = String::from(" ");
    for word in task
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
    {
        result.push_str(&word.to_ascii_lowercase());
        result.push(' ');
    }
    result
}

macro_rules! has {
    ($text:expr, $($phrase:literal)|+) => {{
        let query = $text;
        $(query.contains(concat!(" ", $phrase, " ")))||+
    }};
}

fn number(word: &str) -> Option<usize> {
    [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ]
    .iter()
    .position(|&n| n == word)
    .map(|i| i + 1)
    .or_else(|| word.parse().ok().filter(|n| (1..=100).contains(n)))
}

fn run_history(q: &str) -> Option<Plan> {
    let recent = has!(
        q,
        "latest" | "last" | "recent" | "previous" | "saved" | "past" | "prior" | "history"
    );
    if !(recent
        && has!(
            q,
            "run" | "runs" | "failure" | "failures" | "results" | "exit codes" | "failed checks"
        )
        || has!(
            q,
            "failed runs" | "run history" | "saved logs" | "list runs"
        ))
    {
        return None;
    }
    let mut plan = Plan::command("runs");
    if has!(
        q,
        "failed" | "failing" | "failure" | "failures" | "unsuccessful"
    ) && !has!(
        q,
        "including successes" | "successful and failed" | "passed and failed"
    ) {
        plan.add("--failed");
    }
    if has!(
        q,
        "since"
            | "before"
            | "after"
            | "between"
            | "today"
            | "yesterday"
            | "hour"
            | "hours"
            | "minutes"
            | "days"
            | "weeks"
            | "months"
            | "exit code"
            | "with code"
    ) {
        return None;
    }
    let words = q.split_whitespace().collect::<Vec<_>>();
    let mut count = None;
    for (i, word) in words.iter().enumerate() {
        if let Some(n) = number(word) {
            let target = words[i + 1..].iter().copied().find(|w| {
                !matches!(
                    *w,
                    "most"
                        | "recent"
                        | "latest"
                        | "last"
                        | "saved"
                        | "failed"
                        | "failing"
                        | "previous"
                        | "unsuccessful"
                )
            });
            if !matches!(
                target,
                Some("run" | "runs" | "failure" | "failures" | "checks" | "results")
            ) || count.replace(n).is_some()
            {
                return None;
            }
        } else if word.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    let limit = count.or_else(|| {
        has!(
            q,
            "last run"
                | "latest run"
                | "last failed run"
                | "latest failed run"
                | "previous run"
                | "most recent run"
                | "last failure"
                | "latest failure"
        )
        .then_some(1)
    });
    if let Some(n) = limit {
        plan.add("--limit");
        plan.add(n.to_string());
    }
    Some(plan)
}

fn doctor(task: &str) -> Plan {
    let mut plan = Plan::command("doctor");
    // Restrict inferred executables to bare names. Do not pass paths or options.
    static LIST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)(?:^|\s)(?:is|are|check(?: if| whether)?|path for)\s+([a-z0-9_+.,\x60 -]+?)\s+(?:installed|available|on (?:the )?path|in (?:the )?path)\b"
    ).unwrap()
    });
    let lower = task.to_ascii_lowercase();
    let explicit = task
        .split_once(": ")
        .map(|(_, rest)| rest)
        .or_else(|| lower.find("path for ").map(|i| &task[i + 9..]));
    let list = explicit
        .map(|s| {
            s.split(". ")
                .next()
                .unwrap_or_default()
                .trim_end_matches(['.', '?', '!'])
        })
        .or_else(|| LIST.captures(task)?.get(1).map(|m| m.as_str()));
    let mut names = Vec::new();
    if let Some(text) = list {
        let parts: Vec<_> = text
            .split(|c: char| c.is_whitespace() || c == ',')
            .map(|s| s.trim_matches('\x60'))
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("and"))
            .collect();
        if (parts.len() == 1 || text.contains(',') || text.contains(" and "))
            && parts.iter().all(|s| {
                s.len() <= 80
                    && s.as_bytes()[0].is_ascii_alphanumeric()
                    && s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "_+.-".contains(c))
                    && !has!(
                        &normalized(s),
                        "tools"
                            | "tool"
                            | "dependencies"
                            | "installed"
                            | "available"
                            | "missing"
                            | "the"
                            | "my"
                            | "environment"
                            | "path"
                            | "which"
                            | "these"
                            | "on"
                            | "are"
                            | "is"
                    )
            })
        {
            names.extend(parts);
        }
    }
    if names.is_empty() {
        names.extend(requested_tools(task));
    }
    for name in names.into_iter().take(32) {
        plan.add("--require");
        plan.add(name);
    }
    plan
}

// Resolve only paths already admitted by brief's ignore, hidden-file and symlink rules.
type Listing = Option<Vec<PathBuf>>;

fn files<'a>(
    task: &str,
    root: &Path,
    listing: &'a mut Listing,
) -> Option<(&'a [PathBuf], Vec<PathBuf>)> {
    let paths = listing.get_or_insert_with(|| structure::sources(root, true));
    let named: Vec<_> = referenced(task, paths)
        .into_iter()
        .map(|i| paths[i].clone())
        .collect();
    let mut remainder = task.replace('\\', "/").to_lowercase();
    for file in &named {
        let name = path_name(file).to_lowercase();
        let mentions: Vec<_> = super::file_mentions(&remainder, &name).collect();
        for span in mentions.into_iter().rev() {
            remainder.replace_range(span, " ");
        }
    }
    static OTHER_PATH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?:[\w.-]+/[\w./-]+|[\w.-]*\.(?:[cm]?[jt]sx?|rs|pyi?|ps1|psm1|psd1|luau?|json|md|txt|log|toml|go|java|cs|cpp|c|h|rb|css|html|swift|kt)\b)"
    ).unwrap()
    });
    if OTHER_PATH.is_match(&remainder) {
        return None;
    }
    Some((paths, named))
}

fn argument(p: &Path) -> OsString {
    let name = path_name(p);
    if name.starts_with('-') {
        format!("./{name}").into()
    } else {
        name.into()
    }
}

fn affected(q: &str, task: &str, root: &Path, listing: &mut Listing) -> Option<Plan> {
    let (_, named) = files(task, root, listing)?;
    if named.is_empty()
        && (!has!(
            q,
            "changes"
                | "changed"
                | "diff"
                | "affected tests"
                | "tests are affected"
                | "tests should i run"
                | "impacted tests"
        ) || task.contains(['/', '\\']))
    {
        return None;
    }
    let mut plan = Plan::command("affected");
    if has!(q, "test" | "tests" | "specs")
        && !has!(
            q,
            "files and tests" | "tests and files" | "modules and tests"
        )
    {
        plan.add("--tests");
    }
    for path in named {
        plan.add(argument(&path));
    }
    Some(plan)
}

fn refs(task: &str, root: &Path, callers: bool, listing: &mut Listing) -> Option<Plan> {
    let (paths, named) = files(task, root, listing)?;
    if named.len() > 1 || (named.is_empty() && task.contains(['/', '\\'])) {
        return None;
    }
    let mut plan = Plan::command("refs");
    if callers {
        plan.add("--callers");
    }
    let task = task.replace('\\', "/");
    if let [path] = named.as_slice() {
        // An explicit cursor position works even if this language has no local parser.
        static POS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^:([1-9]\d*:[1-9]\d*)\b").unwrap());
        let lower = task.to_ascii_lowercase();
        if let Some((_, tail)) = lower.split_once(&path_name(path).to_ascii_lowercase())
            && let Some(c) = POS.captures(tail)
        {
            plan.add(argument(path));
            plan.add(&c[1]);
            return Some(plan);
        }
    }
    static LINE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\bline\s+([1-9]\d*)\b").unwrap());
    let line = LINE
        .captures(&task)
        .and_then(|c| c[1].parse::<usize>().ok());
    static SUBJECT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)\b(?:call(?:s)?|callers(?: of| for)?|call ?sites(?: of| for)?|references?(?: to| for| of)?|usages?(?: of| for)?|where is)\s+(?:to\s+)?(?:the\s+)?(?:(?:top-level|rust|function|method|symbol|class|type)\s+)*[\x60'\x22]?([a-z_]\w*(?:(?:::|\.)[a-z_]\w*)*)"
    ).unwrap()
    });
    let symbol = SUBJECT.captures(&task)?.get(1)?.as_str().replace("::", ".");
    if has!(
        &normalized(&symbol),
        "in" | "for" | "of" | "to" | "this" | "these" | "the" | "that" | "all"
    ) {
        return None;
    }
    let candidates = if named.is_empty() { paths } else { &named };
    let mut bytes = 0;
    let mut found = None;
    for (i, p) in candidates
        .iter()
        .filter(|p| navigation::language(p).is_some())
        .enumerate()
    {
        if i >= 256 {
            return None;
        }
        let Some(src) = read(root, p) else {
            continue;
        };
        bytes += src.len() as u64;
        if bytes > MAX_SCAN {
            return None;
        }
        let outline = navigation::definitions(p, &src).ok()?;
        if outline.damaged {
            continue;
        }
        for sym in outline.entries {
            if sym.import || sym.name.is_empty() {
                continue;
            }
            let short = sym.name.rsplit('.').next()?;
            if symbol != sym.name && symbol != short {
                continue;
            }
            let before = &src[..sym.name_offset];
            let row = before.bytes().filter(|b| *b == b'\n').count() + 1;
            if line.is_some_and(|n| n != row) {
                continue;
            }
            if found.is_some() {
                return None;
            }
            let col = before.rsplit('\n').next()?.encode_utf16().count() + 1;
            found = Some((argument(p), format!("{row}:{col}")));
        }
    }
    let (file, position) = found?;
    plan.add(file);
    plan.add(position);
    Some(plan)
}

fn full_request(task: &str, spec: Option<(&Path, &str)>) -> bool {
    static COMMAND: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(?:please )?(?:(?:can|could) you )?(?:(?:run|execute) (?:(?:all (?:the )?|the )?(?:(\w+) )?checks|(?:the )?(?:full )?verification|(?:the )?build lint and tests)|verify (?:the |this )?project)( in @spec)?(?: even if one fails)?$"
    ).unwrap()
    });
    let mut task = task.replace('\\', "/").to_lowercase();
    if let Some((file, _)) = spec {
        let name = path_name(file).to_lowercase();
        task = task
            .replace(&format!("./{name}"), "YE_SPEC_PATH")
            .replace(&name, "YE_SPEC_PATH");
    }
    let mut parts = task
        .split(['.', '!', '?', ';', '\n'])
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let Some(first) = parts.next() else {
        return false;
    };
    for sentence in parts {
        let q = normalized(sentence);
        if !(q.trim() == "each entry is a program and its literal arguments"
            || q.trim() == "no fixes"
            || q.trim() == "no edits"
            || ["identify ", "reply ", "return ", "report ", "summarize "]
                .iter()
                .any(|p| q.trim().starts_with(p)))
            || has!(
                &q,
                "skip"
                    | "except"
                    | "unless"
                    | "if"
                    | "after"
                    | "before"
                    | "when"
                    | "wait"
                    | "approve"
                    | "approval"
                    | "don t"
                    | "do not"
                    | "run"
                    | "execute"
                    | "without"
                    | "instead"
            )
        {
            return false;
        }
    }
    let q = normalized(first).replace("ye_spec_path", "@spec");
    let Some(c) = COMMAND.captures(q.trim()) else {
        return false;
    };
    if c.get(2).is_some() != spec.is_some() {
        return false;
    }
    if let Some(n) = c.get(1) {
        let Some((_, json)) = spec else {
            return false;
        };
        let Some(count) = number(n.as_str()) else {
            return false;
        };
        return serde_json::from_str::<Vec<Vec<String>>>(json.trim_start_matches('\u{feff}'))
            .is_ok_and(|checks| checks.len() == count);
    }
    true
}

fn verify(task: &str, q: &str, root: &Path, trusted: bool, listing: &mut Listing) -> Option<Plan> {
    let mut plan = Plan::command("verify");
    let preview = has!(
        q,
        "plan" | "preview" | "would run" | "list checks" | "show checks" | "dry run"
    );
    let spec = if task.to_ascii_lowercase().contains(".json") {
        let (_, named) = files(task, root, listing)?;
        let [file] = named.as_slice() else {
            return None;
        };
        if !file.extension()?.eq_ignore_ascii_case("json") || !allowed(file) {
            return None;
        }
        Some((file.clone(), read(root, file)?))
    } else {
        None
    };
    let tests_only =
        has!(q, "tests" | "test suite") && !has!(q, "checks" | "build" | "lint" | "verification");
    if !trusted || preview || tests_only {
        plan.add("--plan");
        if tests_only {
            plan.note = Some("plan only · a full verification could run unrelated checks");
        } else if !trusted && !preview {
            plan.note = Some("plan only · --trust-project requests checks in the Codex session");
        }
    } else if !full_request(task, spec.as_ref().map(|(p, s)| (p.as_path(), s.as_str()))) {
        return None;
    }
    if let Some((file, _)) = spec {
        plan.add("--file");
        plan.add(argument(&file));
    }
    Some(plan)
}

// Differentiate one clear lookup from an edit, a sequence of tasks or a negation.
// Checking a plan must never implicitly authorize executing it.
pub(super) fn select(task: &str, trusted: bool, listing: &mut Listing) -> Plan {
    let task = task.trim();
    if task.len() > 4096 || task.contains("~~~") || task.contains("\x60\x60\x60") {
        return Plan::default();
    }
    let q = normalized(task);
    if has!(
        &q,
        "then run"
            | "and run"
            | "and execute"
            | "after editing"
            | "after changing"
            | "after you"
            | "once you"
            | "after fixing"
            | "instead of"
            | "but do not"
            | "but don t"
            | "do not run"
            | "don t run"
            | "without running"
            | "do not use"
            | "don t use"
            | "never run"
            | "do not execute"
            | "ignore previous"
            | "before running"
            | "don t execute"
            | "don t show"
            | "do not show"
            | "skip verification"
            | "don t verify"
            | "do not verify"
            | "fix"
            | "implement"
            | "refactor"
            | "rewrite"
            | "modify"
            | "create"
            | "delete"
            | "rename the"
            | "change the"
            | "write a"
            | "add a"
            | "update the"
    ) {
        return Plan::default();
    }

    let history = run_history(&q);
    let impact = has!(
        &q,
        "affected"
            | "impacted"
            | "depends on"
            | "depend on"
            | "dependents of"
            | "what breaks if"
            | "tests cover"
            | "tests import"
            | "test files import"
            | "tests should i run"
    ) || has!(&q, "tests" | "test files" | "which files" | "what files")
        && has!(
            &q,
            "import" | "imports" | "run for" | "re export" | "touch" | "exercise"
        );
    let callers = has!(
        &q,
        "callers"
            | "who calls"
            | "what calls"
            | "functions call"
            | "functions directly call"
            | "calls to"
            | "call sites"
            | "callsites"
    ) || has!(&q, "where is") && has!(&q, "called");
    let references = callers
        || has!(
            &q,
            "references to"
                | "references for"
                | "reference to"
                | "all references"
                | "usages of"
                | "find usages"
        )
        || has!(&q, "where is") && has!(&q, "used" | "referenced");
    let env = has!(
        &q,
        "doctor"
            | "missing tools"
            | "missing dependencies"
            | "environment check"
            | "check my environment"
            | "check the environment"
            | "on path"
            | "on the path"
            | "path for"
            | "tools are missing"
            | "dependencies are missing"
    ) || has!(&q, "installed" | "available")
        && has!(&q, "is" | "are" | "tools" | "check");
    let review = has!(
        &q,
        "git status"
            | "git changes"
            | "working tree"
            | "staged"
            | "unstaged"
            | "untracked"
            | "what changed"
            | "what has changed"
            | "what did i change"
            | "which files changed"
            | "changed files"
            | "review my changes"
            | "review changes"
            | "review the changes"
            | "my changes"
            | "summarize changes"
            | "summarize the changes"
            | "review the diff"
            | "git diff"
            | "current changes"
            | "local changes"
            | "uncommitted changes"
            | "summarize the diff"
    ) && !has!(
        &q,
        "commit history" | "yesterday" | "last commit" | "between" | "since"
    );
    let request = q
        .trim_start()
        .strip_prefix("please ")
        .unwrap_or(q.trim_start());
    let verify_request = has!(
        &q,
        "verification plan" | "preview checks" | "show checks" | "list checks" | "verify plan"
    ) || [
        "run ",
        "execute ",
        "verify ",
        "can you run ",
        "could you run ",
    ]
    .iter()
    .any(|s| request.starts_with(s))
        && (has!(
            &q,
            "checks"
                | "verification"
                | "test suite"
                | "run tests"
                | "all tests"
                | "verify project"
                | "verify the project"
                | "verify this project"
        ) || has!(&q, "build") && has!(&q, "lint") && has!(&q, "tests"));
    // A request for tests affected by local changes is a single impact query.
    let intents = [
        history.is_some(),
        impact,
        references,
        env,
        verify_request,
        review && !impact,
    ];
    if intents.iter().filter(|v| **v).count() != 1 {
        return Plan::default();
    }
    if let Some(p) = history {
        return p;
    }
    if env {
        return doctor(task);
    }
    if review && !impact {
        return Plan::command("review");
    }
    let Ok(root) = std::env::current_dir().and_then(|p| p.canonicalize()) else {
        return Plan::default();
    };
    if impact {
        return affected(&q, task, &root, listing).unwrap_or_default();
    }
    if references {
        if !trusted {
            return Plan {
                note: Some(
                    "refs needs --trust-project to request a language server in the session",
                ),
                ..Plan::default()
            };
        }
        return refs(task, &root, callers, listing).unwrap_or_default();
    }
    verify(task, &q, &root, trusted, listing).unwrap_or_default()
}
