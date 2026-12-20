use super::State;

fn token_len(s: &str) -> Option<usize> {
    let first = *s.as_bytes().first()?;
    match first {
        b'=' | b';' | b'|' => Some(1),
        b'\'' | b'"' => {
            let end = 1 + s[1..].find(first as char)?;
            if first == b'"' && s[1..end].contains(['$', '`']) {
                return None;
            }
            Some(end + 1)
        }
        b'2' if s.starts_with("2>$null") => Some("2>$null".len()),
        b'$' => {
            let name = &s[1..];
            if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
                return None;
            }
            let end = 1 + name
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                .count();
            let Some(range) = s[end..].strip_prefix('[') else {
                return Some(end);
            };
            let close = range.find(']')?;
            let (a, b) = range[..close].split_once("..")?;
            [a, b]
                .iter()
                .all(|v| !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit()))
                .then_some(end + close + 2)
        }
        _ => {
            let len = s
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || b"_./:\\-".contains(b))
                .count();
            (len > 0).then_some(len)
        }
    }
}

pub(crate) fn tokens(mut s: &str) -> Option<Vec<&str>> {
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b" \t_./:\\-".contains(&b))
    {
        return Some(s.split_ascii_whitespace().collect());
    }
    if s.contains(['‘', '’', '“', '”', '\r', '\n']) || s.contains("\\\"") {
        return None;
    }
    let mut out = Vec::new();
    while !s.is_empty() {
        s = s.trim_start_matches([' ', '\t']);
        let (word, rest) = s.split_at(token_len(s)?);
        s = rest;
        if !s.is_empty()
            && !s.starts_with([' ', '\t', ';', '|', '='])
            && !matches!(word, ";" | "|" | "=")
        {
            return None;
        }
        out.push(word);
    }
    Some(out)
}

pub(crate) fn literal(s: &str) -> Option<&str> {
    if s.starts_with(['"', '\'']) {
        if s.len() < 2 || s.as_bytes().last() != s.as_bytes().first() {
            return None;
        }
        Some(&s[1..s.len() - 1])
    } else {
        (!s.starts_with('$') && !matches!(s, "=" | "2>$null")).then_some(s)
    }
}

fn path(s: &str) -> bool {
    literal(s).is_some_and(|p| !p.is_empty() && !p.starts_with('-') && !p.contains(['*', '?', '[']))
}

pub(crate) fn search<'a>(args: &[&'a str], direct: bool) -> Option<Vec<&'a str>> {
    let mut result = vec!["ye", "find"];
    let mut operands = Vec::new();
    let mut files = false;
    let mut numbered = false;
    let mut it = args.iter().copied();
    while let Some(arg) = it.next() {
        match arg {
            "-g" | "--glob" => {
                let glob = it.next()?;
                if literal(glob)?.starts_with('-') || literal(glob)? == "!" {
                    return None;
                }
                result.extend(["-g", glob]);
            }
            "-e" | "--regexp" if operands.is_empty() && !args.contains(&"--files") => {
                operands.push(it.next()?)
            }
            "--files" => files = true,
            "--no-ignore" | "--max-columns-preview" => result.push(arg),
            "-M" | "--max-columns" => {
                let n = it.next()?;
                if n.parse::<u32>().ok()? == 0 {
                    return None;
                }
                result.extend(["--max-columns", n]);
            }
            "-i"
            | "-F"
            | "-l"
            | "-c"
            | "--hidden"
            | "--ignore-case"
            | "--fixed-strings"
            | "--files-with-matches"
            | "--count" => result.push(arg),
            "--line-number" => numbered = true,
            "--max-depth" | "--context" | "-C" => {
                let n = it.next()?;
                n.parse::<usize>().ok()?;
                result.extend([if arg == "-C" { "--context" } else { arg }, n]);
            }
            _ if arg.starts_with('-') && arg.len() > 1 => {
                for c in arg[1..].chars() {
                    match c {
                        'n' => numbered = true,
                        'i' => result.push("-i"),
                        'l' => result.push("-l"),
                        'F' => result.push("-F"),
                        'c' => result.push("-c"),
                        _ => return None,
                    }
                }
            }
            _ => operands.push(arg),
        }
    }
    if files {
        if operands.len() > 1
            || !result[2..].iter().all(|v| {
                !v.starts_with('-')
                    || matches!(*v, "-g" | "--hidden" | "--max-depth" | "--no-ignore")
            })
        {
            return None;
        }
        result[1] = "files";
        if let Some(root) = operands.first() {
            if !path(root) {
                return None;
            }
            result.extend(["", root]);
        }
        return Some(result);
    }
    if result.contains(&"--max-columns-preview") && !result.contains(&"--max-columns") {
        return None;
    }
    if literal(operands.first()?)?.starts_with('-') || !operands[1..].iter().all(|p| path(p)) {
        return None;
    }
    if direct && numbered {
        result.push("-n");
    }
    result.extend(operands);
    Some(result)
}

fn single(words: &[&str], state: &State) -> Option<String> {
    let (words, redirect) = match words {
        [rest @ .., "2>$null"] => (rest, " 2>$null"),
        _ => (words, ""),
    };
    if !words.iter().all(|w| literal(w).is_some()) {
        return None;
    }
    let native = || format!("ye {}", words.join(" "));
    let (part, mut cmd) = match words {
        ["git", "status"] | ["git", "status", "-s" | "--short"] | ["rtk", "git", "status"] => {
            ("status", "ye status".to_owned())
        }
        ["git", "diff"] | ["rtk", "git", "diff"] => ("diff", "ye diff".into()),
        ["git", "diff", "--staged" | "--cached"] => ("diff", "ye diff --staged".into()),
        ["git", "diff", args @ ..]
            if args.iter().all(|a| {
                matches!(
                    *a,
                    "--name-only" | "--stat" | "--staged" | "--cached" | "--no-color"
                )
            }) =>
        {
            ("diff", native())
        }
        ["git", "branch", "--show-current"]
        | ["git", "rev-parse", "--show-toplevel" | "HEAD"]
        | ["git", "rev-parse", "--short", "HEAD"]
        | ["git", "ls-files"]
        | ["git", "log", "--oneline"] => ("status", native()),
        ["git", "log", "--oneline", "-n", n] if n.parse::<usize>().is_ok() => ("status", native()),
        ["Get-Content", file, "-TotalCount" | "-Head" | "-Tail", n]
            if path(file) && n.parse::<usize>().is_ok() =>
        {
            ("read", native())
        }
        ["Get-Content", file, "-Raw"] | ["Get-Content", "-Raw", file] if path(file) => {
            ("read", native())
        }
        ["Get-Location" | "Get-Date" | "Get-Process" | "date" | "df"] => ("read", native()),
        [
            "Get-Item" | "Test-Path" | "Resolve-Path" | "stat" | "du" | "head" | "tail"
            | "basename",
            file,
        ] if path(file) => ("read", native()),
        ["wc", "-l" | "-w" | "-c" | "-m", file] if path(file) => ("read", native()),
        ["grep", args @ ..]
            if args.len() >= 2
                && path(args.last()?)
                && args.iter().all(|a| {
                    !a.starts_with('-') || a[1..].chars().all(|c| "iEFnvclqhHxw".contains(c))
                }) =>
        {
            ("search", native())
        }
        ["Get-ChildItem", args @ ..]
            if args.iter().any(|a| {
                matches!(
                    *a,
                    "-File" | "-Directory" | "-Recurse" | "-Force" | "-Filter"
                )
            }) && args.iter().all(|a| {
                matches!(
                    *a,
                    "-File" | "-Directory" | "-Recurse" | "-Force" | "-Filter" | "-Name" | "-Path"
                ) || !a.starts_with('-')
            }) =>
        {
            ("search", native())
        }
        ["cat" | "Get-Content", file] | ["Get-Content", "-LiteralPath" | "-Path", file]
            if path(file) =>
        {
            ("read", format!("ye read {file}"))
        }
        ["brief-log", file] if path(file) => ("logs", format!("ye compact {file}")),
        ["rg", args @ ..] => (
            "search",
            search(args, false)?
                .iter()
                .map(|s| if s.is_empty() { "''" } else { *s })
                .collect::<Vec<_>>()
                .join(" "),
        ),
        ["Get-FileHash", file] | ["Get-FileHash", "-LiteralPath" | "-Path", file] if path(file) => {
            ("read", format!("ye hash {file}"))
        }
        [
            "Get-Content",
            "-LiteralPath" | "-Path",
            file,
            "-Tail" | "-Head" | "-TotalCount",
            n,
        ] if path(file) && n.parse::<usize>().is_ok() => {
            let op = if words[3] == "-Tail" { "tail" } else { "head" };
            ("read", format!("ye {op} -n {n} {file}"))
        }
        ["ls" | "Get-ChildItem" | "dir", args @ ..] => {
            let mut cmd = String::from("ye ls");
            for arg in args {
                match *arg {
                    "-Name" | "-1" => cmd.push_str(" -1"),
                    "-Path" | "-LiteralPath" => (),
                    _ if path(arg) => {
                        cmd.push(' ');
                        cmd.push_str(arg);
                    }
                    _ => return None,
                }
            }
            ("search", cmd)
        }
        ["head" | "tail", "-n", n, file] if path(file) && n.parse::<usize>().is_ok() => {
            ("read", format!("ye {}", words.join(" ")))
        }
        _ => return None,
    };
    let policy_key = match words {
        ["rg", args @ ..] if args.contains(&"--files") => "files",
        ["rg", ..] => "find",
        _ => part,
    };
    if !state.enabled(part) || crate::route::prefer_native(policy_key) {
        return None;
    }
    cmd.push_str(redirect);
    Some(cmd)
}

fn limit(words: &[&str]) -> Option<String> {
    let (op, n) = match words {
        ["Select-Object" | "select", "-First", n] | ["head", "-n", n] => ("head", n),
        ["Select-Object" | "select", "-Last", n] | ["tail", "-n", n] => ("tail", n),
        _ => return None,
    };
    n.parse::<usize>().ok()?;
    Some(format!("{op} -n {n}"))
}

pub(super) fn rewrite(cmd: &str, state: &State, program: &str) -> Option<String> {
    let words = tokens(cmd.trim())?;
    let mut statements = words.split(|w| *w == ";").peekable();
    let mut output = Vec::new();
    while let Some(statement) = statements.next() {
        if let [var, "=", "Get-Content", file] = statement {
            if !state.enabled("read")
                || crate::route::prefer_native("read")
                || !var.starts_with('$')
                || !path(file)
            {
                return None;
            }
            let mut ranges = Vec::new();
            while let Some([range]) = statements.peek().copied() {
                let Some(pair) = range.strip_prefix(var).and_then(|s| s.strip_prefix('[')) else {
                    break;
                };
                let (a, b) = pair.strip_suffix(']')?.split_once("..")?;
                let (a, b) = (
                    a.parse::<usize>().ok()?.checked_add(1)?,
                    b.parse::<usize>().ok()?.checked_add(1)?,
                );
                if a > b {
                    return None;
                }
                ranges.push(format!("{a}-{b}"));
                statements.next();
            }
            if ranges.is_empty() {
                return None;
            }
            output.push(format!("{program} slice {file} {}", ranges.join(" ")));
        } else {
            let mut parts = statement.split(|w| *w == "|");
            let line = single(parts.next()?, state)?;
            let body = line.strip_prefix("ye ")?;
            let line = if let Some(part) = parts.next() {
                if parts.next().is_some() {
                    return None;
                }
                format!("{program} --raw {body} | {program} {}", limit(part)?)
            } else {
                format!("{program} {body}")
            };
            output.push(line);
        }
    }
    Some(output.join("; "))
}
