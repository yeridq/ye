use super::{Output, stdin};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{collections::BTreeMap, fs};

mod commands;
mod items;
mod objects;

type Rows = Vec<Value>;

#[derive(Default)]
struct Params {
    options: BTreeMap<String, String>,
    args: Vec<String>,
    literal_path: bool,
}

impl Params {
    fn parse(name: &str, input: &[String]) -> Result<Self> {
        let mut params = Self::default();
        let mut iter = input.iter();
        while let Some(arg) = iter.next() {
            if arg == "--" {
                params.args.extend(iter.cloned());
                break;
            }
            if arg.starts_with('-') && arg.as_bytes().get(1).is_some_and(u8::is_ascii_alphabetic) {
                let k = arg[1..].to_ascii_lowercase();
                let key = match k.as_str() {
                    "literalpath" => {
                        params.literal_path = true;
                        "path"
                    }
                    "pid" => "id",
                    "args" => "argumentlist",
                    _ => &k,
                };
                if matches!(name, "Rename-Item" | "Get-ItemProperty") {
                    let supported = match key {
                        "path" | "force" | "erroraction" | "ea" => true,
                        "newname" | "whatif" | "passthru" => name == "Rename-Item",
                        "name" => name == "Get-ItemProperty",
                        _ => false,
                    };
                    ensure!(
                        supported && !params.has(key),
                        "invalid or repeated parameter {arg}"
                    );
                }
                let value = match key {
                    "append" | "notypeinformation" | "noclobber" | "recurse" | "file"
                    | "directory" | "force" | "raw" | "nameonly" | "wait" | "whatif"
                    | "passthru" | "noprofile" | "compress" | "descending" | "unique"
                    | "autosize" | "wrap" | "stream" | "line" | "word" | "character" | "sum"
                    | "average" | "minimum" | "maximum" | "casesensitive" | "simplematch"
                    | "notmatch" | "quiet" | "nonewline" | "usebasicparsing" | "leaf"
                    | "parent" | "isabsolute" | "qualifier" | "asstring" | "noelement"
                    | "noprocess" | "lastwrite" | "noenumerate" => String::new(),
                    "name" if name == "Get-ChildItem" => String::new(),
                    "newname" if name == "Rename-Item" => iter
                        .next()
                        .filter(|s| !s.starts_with('-'))
                        .context("-NewName needs a value")?
                        .clone(),
                    "path"
                    | "childpath"
                    | "name"
                    | "algorithm"
                    | "itemtype"
                    | "type"
                    | "filepath"
                    | "destination"
                    | "value"
                    | "encoding"
                    | "pathtype"
                    | "filter"
                    | "include"
                    | "exclude"
                    | "first"
                    | "last"
                    | "skip"
                    | "skiplast"
                    | "head"
                    | "totalcount"
                    | "tail"
                    | "property"
                    | "expandproperty"
                    | "inputobject"
                    | "membername"
                    | "width"
                    | "depth"
                    | "pattern"
                    | "eq"
                    | "ne"
                    | "gt"
                    | "lt"
                    | "ge"
                    | "le"
                    | "like"
                    | "match"
                    | "id"
                    | "localport"
                    | "remoteport"
                    | "localaddress"
                    | "remoteaddress"
                    | "state"
                    | "owningprocess"
                    | "classname"
                    | "query"
                    | "typename"
                    | "milliseconds"
                    | "seconds"
                    | "format"
                    | "argumentlist"
                    | "windowstyle"
                    | "workingdirectory"
                    | "redirectstandardoutput"
                    | "redirectstandarderror"
                    | "uri"
                    | "method"
                    | "body"
                    | "contenttype"
                    | "timeoutsec"
                    | "outfile"
                    | "erroraction"
                    | "ea"
                    | "psprovider" => iter
                        .next()
                        .with_context(|| format!("{arg} needs a value"))?
                        .clone(),
                    _ => bail!("unsupported parameter {arg}"),
                };
                params.options.insert(key.into(), value);
            } else {
                params.args.push(arg.clone());
            }
        }
        Ok(params)
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.options.get(k).map(String::as_str)
    }
    fn has(&self, k: &str) -> bool {
        self.options.contains_key(k)
    }
    fn at(&self, k: &str, i: usize) -> Option<&str> {
        self.get(k).or_else(|| self.args.get(i).map(String::as_str))
    }
    fn require(&self, k: &str) -> Result<&str> {
        self.at(k, 0)
            .filter(|s| !s.is_empty())
            .with_context(|| format!("expected {k}"))
    }
    fn number(&self, k: &str) -> Result<Option<usize>> {
        self.get(k).map(str::parse).transpose().map_err(Into::into)
    }
    fn silent(&self) -> bool {
        self.get("erroraction")
            .or(self.get("ea"))
            .is_some_and(|s| s.eq_ignore_ascii_case("SilentlyContinue"))
    }
}

pub(super) fn display(value: &Value) -> String {
    match value {
        Value::String(s) => s.to_owned(),
        Value::Null => String::new(),
        Value::Bool(v) => {
            if *v {
                "True".into()
            } else {
                "False".into()
            }
        }
        _ => value.to_string(),
    }
}

fn render(rows: &[Value]) -> String {
    if let Some(first) = rows.first().and_then(Value::as_object)
        && rows.len() > 1
        && rows
            .iter()
            .all(|r| r.as_object().is_some_and(|o| o.keys().eq(first.keys())))
    {
        let mut lines = vec![first.keys().cloned().collect::<Vec<_>>().join("\t")];
        lines.extend(rows.iter().map(|v| {
            first
                .keys()
                .map(|k| display(&v[k]))
                .collect::<Vec<_>>()
                .join("\t")
        }));
        return lines.join("\n");
    }
    rows.iter().map(display).collect::<Vec<_>>().join("\n")
}

fn output(rows: Rows) -> Output {
    if rows.is_empty() {
        return Output::default();
    }
    Output::line(render(&rows))
}

fn apply(name: &str, args: &[String], mut rows: Rows, pipe: bool) -> Result<Rows> {
    let (_, name) = super::lookup(name)?;
    if name == "Write-Output" {
        return Ok(args.iter().cloned().map(Value::String).collect());
    }
    let mut p = Params::parse(name, args)?;
    if !pipe && matches!(name, "Out-File" | "Tee-Object") && !p.has("inputobject") {
        rows = String::from_utf8(stdin()?)?
            .lines()
            .map(|s| Value::String(s.into()))
            .collect();
    }
    if !pipe && name == "Export-Csv" {
        rows = serde_json::from_slice(&stdin()?)?;
    }
    if let Some(v) = p.get("inputobject") {
        rows = vec![Value::String(v.into())];
    } else if !pipe && objects::filter(name) && !p.has("path") && name != "New-Object" {
        let text = String::from_utf8(stdin()?)?;
        rows = text.lines().map(|s| Value::String(s.into())).collect();
    }
    if matches!(name, "Set-Content" | "Add-Content")
        && !p.has("value")
        && p.args.len() <= usize::from(!p.has("path"))
        && !pipe
    {
        p.options.insert(
            "value".into(),
            String::from_utf8(stdin()?)?
                .trim_end_matches(['\r', '\n'])
                .to_owned(),
        );
    }
    let result = if objects::filter(name) {
        objects::run(name, &p, rows)
    } else {
        commands::run(name, &p, rows)
    };
    if p.silent() {
        Ok(result.unwrap_or_default())
    } else {
        result
    }
}

pub(super) fn direct(name: &str, args: &[String]) -> Result<Output> {
    Ok(output(apply(name, args, Vec::new(), false)?))
}

fn split(text: &str, separator: char) -> Result<Vec<String>> {
    fields(text, separator, None)
}

fn fields(
    text: &str,
    separator: char,
    vars: Option<&BTreeMap<String, Rows>>,
) -> Result<Vec<String>> {
    let mut list = Vec::new();
    let mut field = String::new();
    let mut literal = false;
    let resolve = |s: String, literal: bool, first: bool| -> Result<String> {
        if !first
            && !literal
            && variable(&s)
            && let Some(values) = vars.and_then(|m| m.get(&s.to_ascii_lowercase()))
        {
            ensure!(values.len() == 1, "expected one scalar value for {s}");
            return Ok(display(&values[0]));
        }
        Ok(s)
    };
    let mut quote = None;
    let mut depth = 0usize;
    let mut escaped = false;
    let mut started = false;
    for ch in text.chars() {
        if escaped {
            field.push(ch);
            escaped = false;
            continue;
        }
        if ch == char::from(96) && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            if separator != ' ' || depth > 0 || ch != q {
                field.push(ch);
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            literal |= ch == '\'';
            started = true;
            quote = Some(ch);
            if separator != ' ' || depth > 0 {
                field.push(ch);
            }
            continue;
        }
        if ch == '{' {
            depth += 1;
        }
        if ch == '}' {
            depth = depth.checked_sub(1).context("unexpected }")?;
        }
        if depth == 0
            && (ch == separator
                || separator == ' ' && ch.is_whitespace()
                || separator == ';' && ch == '\n')
        {
            if started {
                list.push(resolve(
                    std::mem::take(&mut field),
                    literal,
                    list.is_empty(),
                )?);
                literal = false;
                started = false;
            }
        } else {
            field.push(ch);
            started = true;
        }
    }
    ensure!(
        quote.is_none() && depth == 0 && !escaped,
        "incomplete PowerShell expression"
    );
    if started {
        list.push(resolve(field, literal, list.is_empty())?);
    }
    Ok(list)
}

fn arithmetic(text: &str, depth: u8) -> Result<f64> {
    ensure!(depth < 64, "arithmetic expression too deep");
    let text = text.trim();
    if let Ok(value) = text.parse::<f64>() {
        return Ok(value);
    }
    for operators in ["+-", "*/%"] {
        let mut level = 0i32;
        for (i, ch) in text.char_indices().rev() {
            match ch {
                ')' => level += 1,
                '(' => level -= 1,
                _ if level == 0
                    && operators.contains(ch)
                    && i > 0
                    && !text[..i].trim_end().ends_with(['+', '-', '*', '/', '%']) =>
                {
                    let a = arithmetic(&text[..i], depth + 1)?;
                    let b = arithmetic(&text[i + 1..], depth + 1)?;
                    ensure!(b != 0. || !matches!(ch, '/' | '%'), "division by zero");
                    return Ok(match ch {
                        '+' => a + b,
                        '-' => a - b,
                        '*' => a * b,
                        '/' => a / b,
                        _ => a % b,
                    });
                }
                _ => {}
            }
        }
    }
    if let Some(inner) = text.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        return arithmetic(inner, depth + 1);
    }
    bail!("unsupported numeric expression")
}

fn variable(s: &str) -> bool {
    s.strip_prefix('$')
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
}

fn scalar(stage: &str, vars: &BTreeMap<String, Rows>) -> Result<Option<Value>> {
    if stage.starts_with(['\'', '"', '$']) && stage.contains('+') {
        let parts = split(stage, '+')?;
        if parts.len() > 1 {
            ensure!(!stage.ends_with('+'), "expected value after +");
            let mut result = String::new();
            for (i, part) in parts.iter().enumerate() {
                let term = part.trim();
                let value = if variable(term) {
                    let rows = vars
                        .get(&term.to_ascii_lowercase())
                        .context("unknown variable")?;
                    ensure!(rows.len() == 1, "expected one scalar value");
                    rows[0].clone()
                } else if let Ok(n) = term.parse::<i64>() {
                    Value::from(n)
                } else {
                    scalar_term(term, vars)?.context("unsupported string expression")?
                };
                ensure!(i > 0 || value.is_string(), "expected string on left of +");
                result.push_str(&display(&value));
            }
            return Ok(Some(Value::String(result)));
        }
    }
    scalar_term(stage, vars)
}

fn scalar_term(stage: &str, vars: &BTreeMap<String, Rows>) -> Result<Option<Value>> {
    let (value, tail) = if let Some(quote @ ('\'' | '"')) = stage.chars().next() {
        let mut rest = stage[1..].chars();
        let mut text = String::new();
        loop {
            let ch = rest.next().context("unterminated string")?;
            if ch == quote {
                if !rest.as_str().starts_with(quote) {
                    break;
                }
                rest.next();
            } else if quote == '"' && ch == '$' {
                let mut name = String::from("$");
                while let Some(c) = rest
                    .clone()
                    .next()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                {
                    name.push(c);
                    rest.next();
                }
                if name.len() == 1 {
                    text.push('$');
                } else if let Some(rows) = vars.get(&name.to_ascii_lowercase()) {
                    text.push_str(&rows.iter().map(display).collect::<Vec<_>>().join(" "));
                }
                continue;
            }
            text.push(ch);
        }
        (Value::String(text), rest.as_str())
    } else if let Some((key, chain)) = stage.split_once('.')
        && variable(key.trim())
    {
        let key = key.trim();
        let rows = vars
            .get(&key.to_ascii_lowercase())
            .with_context(|| format!("unknown variable {key}"))?;
        let value = if rows.len() == 1 {
            rows[0].clone()
        } else {
            Value::Array(rows.clone())
        };
        return objects::members(value, chain).map(Some);
    } else {
        return Ok(None);
    };
    let tail = tail.trim();
    if tail.is_empty() {
        Ok(Some(value))
    } else {
        let chain = tail
            .strip_prefix('.')
            .context("unsupported string expression")?;
        objects::members(value, chain).map(Some)
    }
}

pub fn pipeline(source: &str) -> Result<Output> {
    let mut result = Vec::new();
    let mut vars = BTreeMap::<String, Rows>::new();
    for raw in split(source, ';')? {
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        let (assignment, statement) = match raw.split_once('=') {
            Some((name, value)) if variable(name.trim()) => {
                (Some(name.trim().to_ascii_lowercase()), value.trim())
            }
            _ => (None, raw),
        };
        let mut rows = Vec::new();
        for (position, stage) in split(statement, '|')?.iter().enumerate() {
            if position == 0
                && let Some(value) = scalar(stage.trim(), &vars)?
            {
                rows.push(value);
                continue;
            }
            let words = fields(stage.trim(), ' ', Some(&vars))?;
            let (word, args) = words.split_first().context("empty stage")?;
            let name = match word.to_ascii_lowercase().as_str() {
                "gc" | "cat" | "type" => "Get-Content",
                "gci" | "ls" | "dir" => "Get-ChildItem",
                "gp" => "Get-ItemProperty",
                "ren" | "rni" => "Rename-Item",
                "sls" => "Select-String",
                "select" => "Select-Object",
                "sort" => "Sort-Object",
                "where" | "?" => "Where-Object",
                "foreach" | "%" => "ForEach-Object",
                "measure" => "Measure-Object",
                "group" => "Group-Object",
                "pwd" => "Get-Location",
                _ => word.as_str(),
            };
            if position == 0
                && args.is_empty()
                && variable(name)
                && !stage.trim_start().starts_with('\'')
            {
                rows = vars
                    .get(&name.to_ascii_lowercase())
                    .with_context(|| format!("unknown variable {name}"))?
                    .clone();
            } else if let Some((a, b)) = name.split_once("..")
                && args.is_empty()
            {
                let (a, b) = (a.parse::<i64>()?, b.parse::<i64>()?);
                ensure!(a.abs_diff(b) < 1_000_000, "range is too large");
                rows = (a.min(b)..=a.max(b)).map(Value::from).collect();
                if b < a {
                    rows.reverse();
                }
            } else if name.eq_ignore_ascii_case("exit") {
                let code = args
                    .first()
                    .map(|x| x.parse::<i32>())
                    .transpose()?
                    .unwrap_or_default();
                result.extend(rows);
                return Ok(Output {
                    code,
                    ..output(result)
                });
            } else if name.eq_ignore_ascii_case("write-output") || name.eq_ignore_ascii_case("echo")
            {
                rows = args.iter().map(|s| Value::String(s.clone())).collect();
            } else if stage
                .trim()
                .bytes()
                .all(|c| c.is_ascii_digit() || b" .+-*/%()".contains(&c))
            {
                rows = vec![Value::String(arithmetic(stage, 0)?.to_string())];
            } else if name.contains('-') {
                rows = apply(name, args, rows, position > 0)?;
            } else if args.is_empty() && name.parse::<i64>().is_ok() {
                rows = vec![Value::String(name.to_owned())];
            } else {
                bail!("unsupported PowerShell expression {name:?}");
            }
        }
        if let Some(key) = assignment {
            vars.insert(key, rows);
        } else {
            result.extend(rows);
        }
    }
    Ok(output(result))
}

pub fn program(args: &[String]) -> Result<Output> {
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.to_ascii_lowercase().as_str() {
            "-noprofile" | "-noninteractive" | "-nologo" => {}
            "-command" | "-c" => {
                let script = it.cloned().collect::<Vec<_>>().join(" ");
                ensure!(!script.is_empty(), "missing script after -Command");
                return if script == "-" {
                    pipeline(&String::from_utf8(stdin()?)?)
                } else {
                    pipeline(&script)
                };
            }
            "-file" | "-f" => {
                return pipeline(&fs::read_to_string(
                    it.next().context("missing script file")?,
                )?);
            }
            "--version" => {
                return Ok(Output::line(concat!(
                    "Ye object pipelines ",
                    env!("CARGO_PKG_VERSION")
                )));
            }
            _ => bail!("expected powershell -Command SCRIPT or -File PATH"),
        }
    }
    pipeline(&String::from_utf8(stdin()?)?)
}
