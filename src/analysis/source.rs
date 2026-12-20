use crate::{
    Report,
    cli::Cli,
    discovery::Filters,
    navigation,
    query::{enough, git, name},
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write,
    fs,
    path::Path,
    sync::LazyLock,
};
use tree_sitter::{Node, Parser, Tree};
pub enum Mode<'a> {
    Ast(&'a str),
    Count(usize),
    Spell,
}
fn parse(p: &Path, s: &str) -> Result<Tree> {
    let mut parser = Parser::new();
    parser.set_language(&navigation::language(p).context("unsupported source language")?)?;
    parser.parse(s, None).context("parse cancelled")
}
fn nodes(root: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    let mut c = root.walk();
    let mut done = false;
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        let n = c.node();
        if !c.goto_first_child() {
            while !c.goto_next_sibling() {
                if !c.goto_parent() {
                    done = true;
                    break;
                }
            }
        }
        Some(n)
    })
}
fn same(a: Node, b: Node, s: &str, t: &str) -> bool {
    if a.has_error() || b.has_error() {
        return false;
    }
    let mut right = nodes(b);
    for l in nodes(a) {
        let Some(r) = right.next() else { return false };
        if l.kind() != r.kind() || l.child_count() != r.child_count() {
            return false;
        }
        if (l.child_count() == 0 || l.kind().contains("string") || l.kind() == "template_literal")
            && s[l.byte_range()] != t[r.byte_range()]
        {
            return false;
        }
    }
    right.next().is_none()
}
fn matches_pattern(a: Node, b: Node, s: &str, t: &str) -> bool {
    let mut bindings = HashMap::new();
    let mut stack = vec![(a, b)];
    while let Some((l, r)) = stack.pop() {
        let token = &s[l.byte_range()];
        if l.child_count() == 0
            && l.kind().contains("identifier")
            && let Some(key) = token.strip_prefix("__ye_capture_")
        {
            if !r.is_named() {
                return false;
            }
            let value = &t[r.byte_range()];
            if key != "_" && bindings.insert(key, value).is_some_and(|old| old != value) {
                return false;
            }
            continue;
        }
        if l.kind() != r.kind() || l.child_count() != r.child_count() {
            return false;
        }
        if l.child_count() == 0 && token != &t[r.byte_range()] {
            return false;
        }
        for i in 0..l.child_count() {
            stack.push((l.child(i).unwrap(), r.child(i).unwrap()))
        }
    }
    true
}
fn pattern_root(mut n: Node<'_>) -> Node<'_> {
    while n.named_child_count() == 1
        && matches!(
            n.kind(),
            "module"
                | "source_file"
                | "program"
                | "chunk"
                | "expression_statement"
                | "ERROR"
                | "statement_block"
                | "statement_list"
                | "pipeline"
        )
    {
        n = n.named_child(0).unwrap()
    }
    n
}
fn correction(word: &str) -> Option<&'static str> {
    static TEXT: &str = include_str!(concat!(env!("OUT_DIR"), "/spelling.txt"));
    static INDEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/spelling.idx"));
    let (offsets, _) = INDEX.as_chunks::<4>();
    let offset = |i: usize| u32::from_le_bytes(offsets[i]) as usize;
    let key = word.to_ascii_lowercase();
    let (mut lo, mut hi) = (0, offsets.len() - 1);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let (candidate, value) = TEXT[offset(mid)..offset(mid + 1)].split_once('\t')?;
        match candidate.cmp(&key) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => return Some(value),
        }
    }
    None
}

#[test]
fn packed_spelling_matches_dictionary() {
    for (word, expected) in typos_dict::WORD.map.entries() {
        let key = word.convert().to_folded_case();
        let text = expected.join(", ");
        assert_eq!(correction(&key), Some(text.as_str()), "{key}");
        assert_eq!(correction(&key.to_ascii_uppercase()), Some(text.as_str()));
    }
    assert_eq!(correction(""), None);
    assert_eq!(correction("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"), None);
}

fn spell(word: &str) -> impl Iterator<Item = (&str, &'static str)> {
    static PART: LazyLock<Regex> = LazyLock::new(|| Regex::new("[A-Z]+[a-z]*|[a-z]+").unwrap());
    PART.find_iter(word)
        .flat_map(|m| {
            let s = m.as_str();
            let upper = s.bytes().take_while(u8::is_ascii_uppercase).count();
            let split = if upper > 1 && upper < s.len() {
                upper - 1
            } else {
                0
            };
            [&s[..split], &s[split..]]
        })
        .filter(|s| s.len() > 1)
        .filter_map(|s| correction(s).map(|v| (s, v)))
}
pub fn scan(path: &Path, filters: &Filters, mode: Mode, cli: &Cli) -> Result<Report> {
    let mut out = String::new();
    let mut limit = cli.budget as usize;
    let mut languages = BTreeMap::new();
    let mut hotspots = vec![];
    let mut patterns = HashMap::new();
    let mut valid = false;
    let mut supported = false;
    let pattern = if let Mode::Ast(p) = mode {
        ensure!(!p.trim().is_empty(), "empty pattern");
        let vars = Regex::new(r"\$([A-Z_][A-Z_0-9]*)")?;
        vars.replace_all(p, "__ye_capture_$1").into_owned()
    } else {
        String::new()
    };
    for p in filters.walk(path, false)? {
        let Some(lang) = navigation::language(&p) else {
            continue;
        };
        supported = true;
        let label = lang
            .name()
            .map(str::to_owned)
            .unwrap_or_else(|| p.extension().unwrap().to_string_lossy().to_lowercase());
        let src = fs::read_to_string(&p).with_context(|| name(&p))?;
        let tree = parse(&p, &src)?;
        let root = tree.root_node();
        match mode {
            Mode::Ast(_) => {
                let pattern_tree = match patterns.entry(lang) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => e.insert(parse(&p, &pattern)?),
                };
                let target = pattern_root(pattern_tree.root_node());
                if target.has_error() || target.byte_range().is_empty() {
                    continue;
                }
                valid = true;
                for n in nodes(root).filter(|n| n.is_named()) {
                    if matches_pattern(target, n, &pattern, &src) {
                        if !cli.compact() || path != p {
                            write!(out, "{}:", name(&p))?;
                        }
                        writeln!(
                            out,
                            "{} {}",
                            n.start_position().row + 1,
                            &src[n.byte_range()]
                        )?;
                        if enough(&out, &mut limit, cli) {
                            return Ok(Report::ok(out));
                        }
                    }
                }
            }
            Mode::Spell => {
                for n in
                    nodes(root).filter(|n| n.child_count() == 0 && n.kind().contains("identifier"))
                {
                    for (word, suggestions) in spell(&src[n.byte_range()]) {
                        writeln!(
                            out,
                            "{}:{} {} -> {}",
                            name(&p),
                            n.start_position().row + 1,
                            word,
                            suggestions
                        )?;
                        if enough(&out, &mut limit, cli) {
                            return Ok(Report {
                                code: 1,
                                ..Report::ok(out)
                            });
                        }
                    }
                }
            }
            Mode::Count(_) => {
                let points = nodes(root)
                    .filter(|n| {
                        matches!(
                            n.kind(),
                            "if_statement"
                                | "if_expression"
                                | "while_statement"
                                | "while_expression"
                                | "for_statement"
                                | "for_expression"
                                | "for_in_statement"
                                | "match_arm"
                                | "switch_case"
                                | "catch_clause"
                                | "except_clause"
                                | "conditional_expression"
                                | "ternary_expression"
                                | "elif_clause"
                                | "&&"
                                | "||"
                                | "and"
                                | "or"
                        )
                    })
                    .count();
                let stats = languages.entry(label).or_insert((0usize, 0usize, 0usize));
                stats.0 += 1;
                stats.1 += src.lines().count();
                stats.2 += points;
                hotspots.push((std::cmp::Reverse(points), name(&p)))
            }
        }
    }
    ensure!(supported || !path.is_file(), "unsupported source language");
    if matches!(mode, Mode::Ast(_)) && supported {
        ensure!(valid, "invalid pattern for selected languages")
    }
    if let Mode::Count(top) = mode {
        writeln!(out, "language files lines branches")?;
        for (lang, (files, lines, points)) in languages {
            writeln!(out, "{lang} {files} {lines} {points}")?
        }
        hotspots.sort();
        for (std::cmp::Reverse(points), file) in hotspots.into_iter().take(top) {
            if cli.compact() && points == 0 {
                break;
            }
            writeln!(out, "{points} branches {file}")?
        }
    }
    Ok(Report {
        code: i32::from(matches!(mode, Mode::Spell) && !out.is_empty()),
        ..Report::ok(out)
    })
}

fn formatting_only(p: &Path, block: &str) -> bool {
    if block
        .lines()
        .any(|line| line.starts_with("old mode ") || line.starts_with("new mode "))
        || navigation::language(p).is_none()
        || block.lines().filter(|l| l.starts_with("@@ ")).count() != 1
    {
        return false;
    }
    let mut old = String::new();
    let mut new = String::new();
    for line in block.lines().skip_while(|s| !s.starts_with("@@ ")).skip(1) {
        let Some(rest) = line.get(1..) else {
            return false;
        };
        match line.as_bytes()[0] {
            b' ' => {
                old.push_str(rest);
                old.push('\n');
                new.push_str(rest);
                new.push('\n')
            }
            b'-' => {
                old.push_str(rest);
                old.push('\n')
            }
            b'+' => {
                new.push_str(rest);
                new.push('\n')
            }
            _ => return false,
        }
    }
    if old.is_empty() || new.is_empty() {
        return false;
    }
    let (Ok(a), Ok(b)) = (parse(p, &old), parse(p, &new)) else {
        return false;
    };
    same(a.root_node(), b.root_node(), &old, &new)
}
pub fn syntax(path: Option<&Path>, cli: &Cli) -> Result<Report> {
    let mut out = String::new();
    let mut limit = cli.budget as usize;
    for stage in ["staged", "unstaged"] {
        let mut args = vec![
            "--literal-pathspecs",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "-U10000000",
        ];
        if stage == "staged" {
            args.push("--cached")
        }
        let patch = git(&args, path)?;
        for block in patch.split("\ndiff --git ").filter(|b| !b.is_empty()) {
            let file = block
                .lines()
                .find_map(|l| l.strip_prefix("+++ b/"))
                .map(str::trim_end);
            let header = block
                .lines()
                .next()
                .unwrap_or("")
                .trim_start_matches("diff --git ");
            let hidden = file.is_some_and(|p| formatting_only(Path::new(p), block));
            if hidden {
                writeln!(out, "{stage} {header} (formatting only)")?;
            } else {
                writeln!(out, "{stage} {header}")?;
                let mut old = 0;
                let mut new = 0;
                for l in block.lines().skip(1) {
                    if l.starts_with("@@ ") {
                        old = 1;
                        new = 1;
                        continue;
                    }
                    if old == 0 {
                        if !l.starts_with("index ")
                            && !l.starts_with("--- ")
                            && !l.starts_with("+++ ")
                        {
                            writeln!(out, "{l}")?
                        }
                        continue;
                    }
                    match l.as_bytes().first() {
                        Some(b'-') => {
                            writeln!(out, "{old} {l}")?;
                            old += 1
                        }
                        Some(b'+') => {
                            writeln!(out, "{new} {l}")?;
                            new += 1
                        }
                        Some(b' ') => {
                            old += 1;
                            new += 1
                        }
                        _ => writeln!(out, "{l}")?,
                    }
                    if enough(&out, &mut limit, cli) {
                        return Ok(Report::ok(out));
                    }
                }
            }
        }
    }
    if out.is_empty() {
        out = "No tracked changes".into()
    }
    Ok(Report::ok(out))
}
