use super::{Output, stdin};
use anyhow::{Context, Result, ensure};
use bashkit::{Bash, ExecOptions, PosixFs, RealFs, RealFsMode};
use std::{env, fs, sync::Arc};

#[global_allocator]
static ALLOCATOR: bashkit::MeteredAllocator = bashkit::MeteredAllocator;

pub(super) fn json_tool(args: &[std::ffi::OsString]) -> Option<String> {
    use serde::Serialize;
    use serde_json::{Serializer, Value, ser::PrettyFormatter};
    use std::fmt::Write;
    fn prepare(v: &mut Value, sorted: bool) -> bool {
        match v {
            Value::Array(items) => items.iter_mut().all(|v| prepare(v, sorted)),
            Value::Object(fields) => {
                if sorted {
                    fields.sort_keys()
                }
                fields.values_mut().all(|v| prepare(v, sorted))
            }
            Value::Number(n) => !n.is_f64(),
            _ => true,
        }
    }
    let [flag, module, rest @ ..] = args else {
        return None;
    };
    if flag != "-m" || module != "json.tool" {
        return None;
    }
    let mut file = None;
    let mut sorted = false;
    let mut ascii = true;
    let mut compact = false;
    for arg in rest {
        match arg.to_str()? {
            "--sort-keys" => sorted = true,
            "--no-ensure-ascii" => ascii = false,
            "--compact" => compact = true,
            path if !path.starts_with('-') && file.is_none() => {
                file = Some(std::path::Path::new(path))
            }
            _ => return None,
        }
    }
    let path = file?;
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > 8 * 1024 * 1024 {
        return None;
    }
    let mut json: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    if !prepare(&mut json, sorted) {
        return None;
    }
    let mut bytes = Vec::new();
    if compact {
        serde_json::to_writer(&mut bytes, &json).ok()?
    } else {
        json.serialize(&mut Serializer::with_formatter(
            &mut bytes,
            PrettyFormatter::with_indent(b"    "),
        ))
        .ok()?;
    }
    let text = String::from_utf8(bytes).ok()?;
    if !ascii || text.bytes().all(|c| c < 127) {
        return Some(text);
    }
    let mut out = String::with_capacity(text.len());
    for c in text.encode_utf16() {
        if c < 127 {
            out.push(c as u8 as char)
        } else {
            write!(out, "\\u{c:04x}").ok()?;
        }
    }
    Some(out)
}

fn predicate(name: &str, args: &[String]) -> Option<bool> {
    let args = if name == "[" {
        let (close, rest) = args.split_last()?;
        if close != "]" {
            return None;
        }
        rest
    } else {
        args
    };
    match args {
        [] => Some(false),
        [value] => Some(!value.is_empty()),
        [op, value] => match op.as_str() {
            "-n" => Some(!value.is_empty()),
            "-z" | "!" => Some(value.is_empty()),
            _ => None,
        },
        [a, op, b] => match op.as_str() {
            "=" | "==" => Some(a == b),
            "!=" => Some(a != b),
            _ => {
                let a = a.parse::<i64>().ok()?;
                let b = b.parse::<i64>().ok()?;
                Some(match op.as_str() {
                    "-eq" => a == b,
                    "-ne" => a != b,
                    "-gt" => a > b,
                    "-ge" => a >= b,
                    "-lt" => a < b,
                    "-le" => a <= b,
                    _ => return None,
                })
            }
        },
        _ => None,
    }
}

pub fn builtin(name: &str, args: &[String]) -> Result<Output> {
    match name {
        "true" | ":" => return Ok(Output::default()),
        "set" if args.first().is_some_and(|arg| arg == "--") => return Ok(Output::default()),
        "[" | "test" => {
            if let Some(ok) = predicate(name, args) {
                return Ok(Output {
                    code: i32::from(!ok),
                    ..Output::default()
                });
            }
        }
        "eval" if args.first().is_none_or(|s| !s.starts_with('-')) => {
            return embedded(
                &args.join(" "),
                &[],
                super::session::input().unwrap_or_default(),
                false,
                false,
            );
        }
        "echo" if args.first().is_none_or(|s| !s.starts_with('-')) => {
            return Ok(Output::line(args.join(" ")));
        }
        "printf" if args.first().is_some_and(|s| s == "%s") => {
            return Ok(Output::bytes(args[1..].concat()));
        }
        _ => {}
    }
    if name == "date"
        && let [arg] = args
        && let Some(format) = arg.strip_prefix('+')
        && !format.contains("%N")
        && let Ok(items) = sad_chrono::format::StrftimeItems::new(format).parse()
    {
        return Ok(Output::line(
            sad_chrono::Local::now().format_with_items(items.iter()),
        ));
    }
    let first = args.first().map(String::as_str);
    if matches!(name, "python" | "node" | "bash")
        && matches!(first, Some("--version" | "-V" | "-v"))
    {
        let engine = match name {
            "python" => "Monty",
            "node" => "ZapCode",
            _ => "Bashkit",
        };
        return Ok(Output::line(format!("ye {name} · {engine} 0.24.0")));
    }
    if name == "bash" {
        return match first {
            Some("-c" | "-lc") => script(
                args.get(1).context("bash -c SCRIPT")?,
                args.get(3..).unwrap_or_default(),
            ),
            Some(file) if !file.starts_with('-') => script(&fs::read_to_string(file)?, &args[1..]),
            None | Some("-" | "-s") => {
                let args = args.get(1..).unwrap_or_default();
                embedded(
                    &String::from_utf8(stdin()?)?,
                    args.strip_prefix(&["--".into()]).unwrap_or(args),
                    Vec::new(),
                    true,
                    true,
                )
            }
            _ => anyhow::bail!("supported bash forms: -c SCRIPT, FILE, stdin"),
        };
    }
    if name == "node" && matches!(first, Some("-p" | "--print")) {
        let expr = args.get(1).context("node -p EXPR")?;
        return builtin("node", &["-e".into(), format!("console.log({expr})")]);
    }
    if name == "node" && first == Some("--eval") {
        return builtin(
            "node",
            &[
                "-e".into(),
                args.get(1).context("node --eval CODE")?.clone(),
            ],
        );
    }
    ensure!(
        name.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"[:".contains(&b)),
        "invalid built-in"
    );
    let reads = matches!(
        name,
        "read"
            | "awk"
            | "sed"
            | "sort"
            | "uniq"
            | "paste"
            | "tr"
            | "xxd"
            | "od"
            | "bc"
            | "fold"
            | "xargs"
            | "grep"
            | "cut"
            | "wc"
            | "head"
            | "tail"
            | "cat"
            | "tee"
    ) || (matches!(name, "node" | "python") && matches!(first, None | Some("-")));
    let input = if reads { stdin()? } else { Vec::new() };
    embedded(
        &format!(r#"{name} "$@""#),
        args,
        input,
        matches!(name, "python"),
        matches!(name, "node" | "ts" | "typescript"),
    )
}

pub fn script(source: &str, args: &[String]) -> Result<Output> {
    embedded(source, args, stdin()?, true, true)
}

thread_local! {
    static ENGINE: std::cell::RefCell<Option<Engine>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn end_session() {
    drop(ENGINE.take());
}

fn embedded(
    source: &str,
    args: &[String],
    input: Vec<u8>,
    python: bool,
    js: bool,
) -> Result<Output> {
    let session = super::session::active();
    let cwd = env::current_dir()?;
    let cached = if session {
        ENGINE
            .take()
            .filter(|e| e.cwd == cwd && e.python == python && e.js == js)
    } else {
        None
    };
    let mut engine = match cached {
        Some(engine) => engine,
        None => Engine::open(cwd, python, js, session)?,
    };
    let opts = ExecOptions::new()
        .positional(args.iter().cloned())
        .stdin(input);
    let result = engine
        .runtime
        .block_on(engine.bash.exec_with_options(source, opts))?;
    if let Some(state) = engine.initial.as_ref() {
        engine.bash.restore_shell_state(state);
        ENGINE.set(Some(engine));
    }
    Ok(Output {
        out: result.stdout.into_bytes(),
        err: result.stderr.into_bytes(),
        code: result.exit_code,
    })
}

struct Engine {
    cwd: std::path::PathBuf,
    python: bool,
    js: bool,
    bash: Bash,
    initial: Option<bashkit::ShellState>,
    runtime: tokio::runtime::Runtime,
}

impl Engine {
    fn open(cwd: std::path::PathBuf, python: bool, js: bool, session: bool) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()?;
        let fs = PosixFs::new(runtime.block_on(RealFs::open(&cwd, RealFsMode::ReadWrite))?);
        let mut builder = Bash::builder().fs(Arc::new(fs)).rootfs(false).cwd("/");
        if python {
            builder = builder.env("BASHKIT_ALLOW_INPROCESS_PYTHON", "1").python();
        }
        if js {
            builder = builder.typescript();
        }
        let bash = builder.build();
        let initial = session.then(|| bash.shell_state());
        Ok(Self {
            cwd,
            python,
            js,
            bash,
            initial,
            runtime,
        })
    }
}
