use super::{Output, shell};
use crate::filter::Selection;
use anyhow::{Context, Result, ensure};
use regex::RegexBuilder;
use std::{
    collections::VecDeque,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
};

fn input(path: &str) -> Result<Box<dyn BufRead>> {
    if path == "-" {
        return Ok(super::reader());
    }
    Ok(Box::new(BufReader::with_capacity(
        65536,
        File::open(path).with_context(|| path.to_owned())?,
    )))
}

fn operand<'a>(argv: &mut std::slice::Iter<'a, String>, arg: &'a str) -> Result<&'a str> {
    if arg.len() > 2 {
        return Ok(&arg[2..]);
    }
    Ok(argv.next().context("missing option value")?)
}

pub fn run(name: &str, args: &[String]) -> Result<Output> {
    match name {
        "cat"
            if args.first().is_some_and(|a| a == "--")
                || args.iter().all(|a| !a.starts_with('-') || a == "-") =>
        {
            let mut output = Output::default();
            let operands = if args.first().is_some_and(|a| a == "--") {
                &args[1..]
            } else {
                args
            };
            for path in paths(operands) {
                if let Err(e) = input(path).and_then(|mut f| Ok(f.read_to_end(&mut output.out)?)) {
                    output.code = 1;
                    let message = match e.downcast_ref::<io::Error>().map(io::Error::kind) {
                        Some(io::ErrorKind::NotFound) => "No such file or directory",
                        Some(io::ErrorKind::PermissionDenied) => "Permission denied",
                        Some(io::ErrorKind::IsADirectory) => "Is a directory",
                        _ => &e.root_cause().to_string(),
                    };
                    writeln!(output.err, "cat: {path}: {message}")?;
                }
            }
            Ok(output)
        }
        "head" | "tail" => limit(name, args),
        "grep" => grep(args),
        "cut" => cut(args),
        "tee" if args.iter().all(|a| !a.starts_with('-') || a == "-a") => {
            let append = args.iter().any(|a| a == "-a");
            let mut files = args
                .iter()
                .filter(|a| a.as_str() != "-a")
                .map(|a| {
                    OpenOptions::new()
                        .write(true)
                        .create(true)
                        .append(append)
                        .truncate(!append)
                        .open(a)
                })
                .collect::<io::Result<Vec<_>>>()?;
            let mut out = Vec::new();
            let mut buf = [0; 65536];
            let mut stream = super::reader();
            loop {
                let len = stream.read(&mut buf)?;
                if len == 0 {
                    break;
                }
                for file in &mut files {
                    file.write_all(&buf[..len])?;
                }
                out.extend_from_slice(&buf[..len]);
            }
            Ok(Output::bytes(out))
        }
        "wc" if args.len() <= 2
            && matches!(
                args.first().map(String::as_str),
                Some("-l" | "-w" | "-c" | "-m")
            ) =>
        {
            let mut data = Vec::new();
            input(args.get(1).map_or("-", String::as_str))?.read_to_end(&mut data)?;
            let n = match args[0].as_str() {
                "-l" => data.iter().filter(|c| **c == b'\n').count(),
                "-w" => String::from_utf8_lossy(&data).split_whitespace().count(),
                "-m" => String::from_utf8_lossy(&data).chars().count(),
                _ => data.len(),
            };
            Ok(Output::line(if let Some(path) = args.get(1) {
                format!("{n} {path}")
            } else {
                n.to_string()
            }))
        }
        _ => shell::builtin(name, args),
    }
}

fn paths(args: &[String]) -> Vec<&str> {
    if args.is_empty() {
        vec!["-"]
    } else {
        args.iter().map(String::as_str).collect()
    }
}

fn limit(name: &str, args: &[String]) -> Result<Output> {
    let mut it = args.iter();
    let mut n = 10;
    let mut path = None;
    while let Some(arg) = it.next() {
        if arg.starts_with("-n")
            || (arg.starts_with('-') && arg.len() > 1 && arg.as_bytes()[1].is_ascii_digit())
        {
            let value = if arg.starts_with("-n") {
                operand(&mut it, arg)?
            } else {
                &arg[1..]
            };
            if value.starts_with(['+', '-']) {
                return shell::builtin(name, args);
            }
            n = value.parse::<usize>()?;
        } else if (arg.starts_with('-') && arg != "-") || path.is_some() {
            return shell::builtin(name, args);
        } else {
            path = Some(arg.as_str());
        }
    }
    portion(path.unwrap_or("-"), n, name == "tail")
}

pub(super) fn portion(path: &str, n: usize, last: bool) -> Result<Output> {
    if last && path != "-" {
        let mut file = File::open(path).with_context(|| path.to_owned())?;
        let mut position = file.seek(SeekFrom::End(0))?;
        let end = position;
        let mut buf = [0; 65536];
        let mut rows = 0;
        'reverse: while position > 0 && n > 0 {
            let size = position.min(buf.len() as u64) as usize;
            position -= size as u64;
            file.seek(SeekFrom::Start(position))?;
            file.read_exact(&mut buf[..size])?;
            for offset in (0..size).rev() {
                if buf[offset] == b'\n' && position + offset as u64 + 1 < end {
                    rows += 1;
                    if rows == n {
                        position += offset as u64 + 1;
                        break 'reverse;
                    }
                }
            }
        }
        let mut out = Vec::new();
        file.seek(SeekFrom::Start(position))?;
        file.read_to_end(&mut out)?;
        return Ok(Output::bytes(out));
    }
    let mut reader = input(path)?;
    let mut out = Vec::new();
    if !last {
        for _ in 0..n {
            if reader.read_until(b'\n', &mut out)? == 0 {
                break;
            }
        }
    } else if n > 0 {
        let mut tail = VecDeque::new();
        loop {
            let mut line = Vec::new();
            if reader.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            if tail.len() == n {
                tail.pop_front();
            }
            tail.push_back(line);
        }
        out.extend(tail.into_iter().flatten());
    }
    Ok(Output::bytes(out))
}

fn cut(args: &[String]) -> Result<Output> {
    let mut it = args.iter();
    let (mut delimiter, mut columns, mut chars, mut suppress) = (None, None, false, false);
    let mut files = Vec::new();
    while let Some(arg) = it.next() {
        if arg == "-s" {
            suppress = true;
        } else if arg.starts_with("-d") {
            delimiter = Some(operand(&mut it, arg)?.to_owned());
        } else if arg.starts_with("-f") || arg.starts_with("-c") {
            ensure!(columns.is_none(), "select fields or characters");
            chars = arg.starts_with("-c");
            columns = Some(operand(&mut it, arg)?);
        } else if arg.starts_with('-') && arg != "-" {
            return shell::builtin("cut", args);
        } else {
            files.push(arg.clone());
        }
    }
    ensure!(
        !chars || (delimiter.is_none() && !suppress),
        "separator requires field mode"
    );
    let delimiter = delimiter.unwrap_or_else(|| "\t".into());
    ensure!(delimiter.chars().count() == 1, "expected one delimiter");
    let selection = Selection::cut(
        columns.context("cut needs -f or -c")?,
        Some(delimiter.clone()),
        chars,
    )?;
    let mut out = String::new();
    for path in paths(&files) {
        for line in input(path)?.lines() {
            let line = line?;
            if !suppress || line.contains(&delimiter) {
                out.push_str(&selection.project(&line));
                out.push('\n');
            }
        }
    }
    Ok(Output::bytes(out))
}

fn grep(args: &[String]) -> Result<Output> {
    let mut it = args.iter();
    let mut flags = String::new();
    let mut positional = Vec::new();
    let mut limit = usize::MAX;
    while let Some(arg) = it.next() {
        if arg == "--" {
            positional.extend(it.cloned());
            break;
        }
        if arg.starts_with("-m") {
            limit = operand(&mut it, arg)?.parse()?;
        } else if arg.starts_with('-') && arg != "-" {
            if !arg[1..].chars().all(|c| "iEFnvclqhHxw".contains(c)) {
                return shell::builtin("grep", args);
            }
            flags.push_str(&arg[1..]);
        } else {
            positional.push(arg.clone());
        }
    }
    let (pattern, files) = positional.split_first().context("grep PATTERN [FILE...]")?;
    let mut pattern = if flags.contains('F') {
        regex::escape(pattern)
    } else {
        pattern.clone()
    };
    if flags.contains('w') {
        pattern = format!(r"\b(?:{pattern})\b");
    }
    if flags.contains('x') {
        pattern = format!("^(?:{pattern})$");
    }
    let re = RegexBuilder::new(&pattern)
        .case_insensitive(flags.contains('i'))
        .build()?;
    let prefix = flags.contains('H') || files.len() > 1 && !flags.contains('h');
    let mut out = Vec::new();
    let mut found = false;
    for path in paths(files) {
        let mut stream = input(path)?;
        let mut line = String::new();
        let (mut hits, mut index) = (0, 0);
        while hits < limit {
            line.clear();
            if stream.read_line(&mut line)? == 0 {
                break;
            }
            index += 1;
            let body = line.trim_end_matches(['\r', '\n']);
            if re.is_match(body) == flags.contains('v') {
                continue;
            }
            found = true;
            hits += 1;
            if flags.contains('q') {
                return Ok(Output::default());
            }
            if flags.contains('l') {
                writeln!(out, "{path}")?;
                break;
            }
            if flags.contains('c') {
                continue;
            }
            if prefix {
                write!(out, "{path}:")?;
            }
            if flags.contains('n') {
                write!(out, "{index}:")?;
            }
            writeln!(out, "{body}")?;
        }
        if flags.contains('c') && !flags.contains(['l', 'q']) {
            if prefix {
                write!(out, "{path}:")?;
            }
            writeln!(out, "{hits}")?;
        }
    }
    Ok(Output {
        out,
        code: i32::from(!found),
        ..Default::default()
    })
}
