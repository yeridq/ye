use super::*;
use std::fmt::Write;

#[derive(clap::Args)]
pub struct Symbols {
    file: std::path::PathBuf,
    #[arg(
        help = "Optional name or suffix path, use /Type/method for an exact path and [0] for overloads"
    )]
    symbol: Option<String>,
    #[arg(long, requires = "symbol")]
    substring: bool,
    #[arg(long, help = "Include exact declaration bodies in the result")]
    body: bool,
    #[arg(
        long,
        conflicts_with = "body",
        help = "Show one-based positions and local names within the requested file"
    )]
    locations: bool,
    #[command(flatten)]
    filter: navigation::SymbolFilter,
    #[command(flatten)]
    lsp: Server,
}

const KINDS: [&str; 27] = [
    "unknown",
    "file",
    "module",
    "namespace",
    "package",
    "class",
    "method",
    "property",
    "field",
    "constructor",
    "enum",
    "interface",
    "function",
    "variable",
    "constant",
    "string",
    "number",
    "boolean",
    "array",
    "object",
    "key",
    "null",
    "enum-member",
    "struct",
    "event",
    "operator",
    "type-parameter",
];

pub(super) struct Entry {
    name: String,
    label_start: usize,
    depth: usize,
    kind: &'static str,
    position: Value,
    range: Value,
}

pub(super) fn entries(value: &Value, uri: &Value) -> Result<Vec<Entry>> {
    let mut result = Vec::new();
    if value.is_null() {
        return Ok(result);
    }
    let mut pending = value
        .as_array()
        .context("invalid document symbol list")?
        .iter()
        .rev()
        .map(|v| (v, String::new(), 0))
        .collect::<Vec<_>>();
    while let Some((symbol, parent, depth)) = pending.pop() {
        let label = symbol["name"].as_str().context("missing symbol name")?;
        let container = symbol["containerName"].as_str().unwrap_or(&parent);
        let name = if container.is_empty() {
            label.to_owned()
        } else {
            format!("{container}/{label}")
        };
        let kind = symbol["kind"]
            .as_u64()
            .and_then(|v| KINDS.get(v as usize))
            .copied()
            .unwrap_or("unknown");
        if let Some(location) = symbol.get("location") {
            let path = location["uri"].as_str().context("missing symbol URI")?;
            let target = uri.as_str().context("missing file URI")?;
            ensure!(
                path == target || cfg!(windows) && path.eq_ignore_ascii_case(target),
                "symbol outside requested document"
            );
        }
        let range = symbol.get("range").unwrap_or(&symbol["location"]["range"]);
        let position = &symbol.get("selectionRange").unwrap_or(range)["start"];
        ensure!(
            position["line"].is_u64() && position["character"].is_u64(),
            "invalid document symbol position"
        );
        if let Some(children) = symbol["children"].as_array() {
            pending.extend(children.iter().rev().map(|v| (v, name.clone(), depth + 1)));
        }
        result.push(Entry {
            label_start: name.len() - label.len(),
            name,
            depth: if parent.is_empty() && !container.is_empty() {
                1
            } else {
                depth
            },
            kind,
            position: position.clone(),
            range: range.clone(),
        });
    }
    Ok(result)
}

fn select<'a>(entries: &'a [Entry], symbol: &str, substring: bool) -> Vec<&'a Entry> {
    let (path, index) = navigation::selector(symbol);
    let needle = path
        .trim_start_matches('/')
        .replace("::", "/")
        .replace('.', "/");
    entries
        .iter()
        .filter(|e| {
            e.name == needle
                || if substring {
                    e.name.contains(&needle)
                } else {
                    !path.starts_with('/')
                        && e.name
                            .strip_suffix(&needle)
                            .is_some_and(|s| s.ends_with('/'))
                }
        })
        .skip(index.unwrap_or(0))
        .take(if index.is_some() { 1 } else { usize::MAX })
        .collect()
}

pub(super) fn resolve(entries: &[Entry], symbol: &str) -> Result<Value> {
    match select(entries, symbol, false).as_slice() {
        [entry] => Ok(entry.position.clone()),
        [] => bail!("symbol {symbol} not found · try ye symbols"),
        _ => bail!("ambiguous {symbol} · qualify the path or use LINE:COLUMN"),
    }
}

fn document(server: &Server, root: &Path, file: &Path, source: &str) -> Result<Vec<Entry>> {
    let uri = Url::from_file_path(file).map_err(|_| anyhow::anyhow!("invalid document path"))?;
    session(
        server,
        root,
        file,
        source.to_owned(),
        vec![Value::Null],
        Operation::Symbols,
        |reply| entries(&reply, &json!(uri.as_str())),
    )?
    .remove(0)
}

pub fn server_declaration(
    server: &Server,
    root: &Path,
    file: &Path,
    source: &str,
    symbol: &str,
) -> Result<navigation::Symbol> {
    let all = document(server, root, file, source)?;
    let selected = select(&all, symbol, false);
    let entry = match selected.as_slice() {
        [entry] => *entry,
        [] => bail!("symbol {symbol} not found · try ye symbols"),
        _ => bail!("ambiguous {symbol} · qualify the path or add an overload index"),
    };
    let starts = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .collect::<Vec<_>>();
    let start = offset(source, &starts, &entry.range["start"])?;
    let end = offset(source, &starts, &entry.range["end"])?;
    let name_offset = offset(source, &starts, &entry.position)?;
    ensure!(
        start <= name_offset
            && name_offset < end
            && source[start..end].trim() != entry.name.rsplit('/').next().unwrap(),
        "server did not supply a complete declaration range"
    );
    Ok(navigation::Symbol {
        name: entry.name.clone(),
        name_offset,
        bytes: start..end,
        attached_start: start,
        kind: entry.kind,
        depth: entry.depth,
        signature: String::new(),
        import: false,
        span: Lines(
            starts.partition_point(|&s| s <= start),
            starts.partition_point(|&s| s < end),
        ),
    })
}

pub fn symbols(opts: &Symbols) -> Result<Report> {
    let root = storage::project()?;
    let file = opts.file.canonicalize()?;
    let path = name(file.strip_prefix(&root).context("file outside workspace")?);
    let source = fs::read_to_string(&file)?;
    let all = document(&opts.lsp, &root, &file, &source)?;
    let found = if let Some(needle) = &opts.symbol {
        select(&all, needle, opts.substring)
    } else {
        all.iter().collect()
    };
    let starts = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .collect::<Vec<_>>();
    let mut text = String::new();
    for entry in found {
        if !opts.filter.includes(entry.depth, entry.kind) {
            continue;
        }
        offset(&source, &starts, &entry.position)?;
        let row = entry.position["line"].as_u64().unwrap() + 1;
        let col = entry.position["character"].as_u64().unwrap() + 1;
        if opts.locations {
            writeln!(text, "{row}:{col} {}", &entry.name[entry.label_start..])?;
        } else {
            writeln!(text, "{path}:{row}:{col} {} {}", entry.kind, entry.name)?;
        }
        if opts.body {
            let start = offset(&source, &starts, &entry.range["start"])?;
            let end = offset(&source, &starts, &entry.range["end"])?;
            writeln!(
                text,
                "{}",
                source.get(start..end).context("invalid symbol extent")?
            )?;
        }
    }
    if text.is_empty() {
        text = "No matches".into();
    } else {
        text.pop();
    }
    Ok(Report::ok(text))
}
