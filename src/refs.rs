use crate::{
    Item, Report,
    cli::{Cli, Lines, Refs, Server},
    navigation,
    query::{self, name},
    storage,
};
use anyhow::{Context, Result, bail, ensure};
use process_wrap::std::*;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{ChildStdin, ChildStdout, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use url::Url;
mod symbols;
pub use symbols::server_declaration;
pub use symbols::{Symbols, symbols};

#[derive(clap::Args)]
pub struct Diagnostics {
    file: std::path::PathBuf,
    #[arg(
        long,
        help = "Show severity, one-based position and message within the requested file"
    )]
    locations: bool,
    #[arg(long, help = "Limit to a one-based inclusive line range")]
    lines: Option<Lines>,
    #[arg(long, default_value_t=4, value_parser=clap::value_parser!(u8).range(1..=4),help="1 error, 2 warning, 3 information, 4 hint (include more severe)")]
    severity: u8,
    #[command(flatten)]
    lsp: Server,
}

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    References,
    Enclosing,
    Callers,
    Definition,
    Declaration,
    Implementations,
    Hover,
    Diagnostics,
    Rename,
    Symbols,
}

fn language(file: &Path) -> (&'static str, &'static str, &'static [&'static str]) {
    match file.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "rs" => ("rust", "rust-analyzer", &[]),
        "py" | "pyi" => ("python", "pyright-langserver", &["--stdio"]),
        "ts" | "mts" | "cts" => ("typescript", "typescript-language-server", &["--stdio"]),
        "tsx" => (
            "typescriptreact",
            "typescript-language-server",
            &["--stdio"],
        ),
        "jsx" => (
            "javascriptreact",
            "typescript-language-server",
            &["--stdio"],
        ),
        "js" | "cjs" | "mjs" => ("javascript", "typescript-language-server", &["--stdio"]),
        "lua" | "luau" => ("luau", "luau-lsp", &["lsp"]),
        "ps1" | "psm1" | "psd1" => ("powershell", "", &[]),
        "go" => ("go", "gopls", &[]),
        "c" | "h" => ("c", "clangd", &[]),
        "cpp" | "hpp" | "cc" => ("cpp", "clangd", &[]),
        _ => ("plaintext", "", &[]),
    }
}

pub fn server(file: &Path) -> &'static str {
    language(file).1
}

fn position(
    file: &Path,
    source: &str,
    symbol: &str,
    index: Option<&navigation::Declarations>,
) -> Result<Value> {
    if let Some((row, col)) = symbol.split_once(':')
        && let (Ok(row), Ok(col)) = (row.parse::<usize>(), col.parse::<usize>())
    {
        ensure!(row > 0 && col > 0, "positions start at 1");
        let line = source.lines().nth(row - 1).context("line outside file")?;
        let mut units = 0;
        ensure!(
            line.chars().any(|c| {
                let start = units;
                units += c.len_utf16();
                start == col - 1
            }),
            "column outside line or inside a UTF-16 pair"
        );
        return Ok(json!({"line":row-1,"character":col-1}));
    }
    if navigation::language(file).is_none() {
        ensure!(!symbol.trim().is_empty(), "provide a symbol");
        return Ok(Value::String(symbol.to_owned()));
    }
    let offset = if let Some(index) = index {
        index.get(file, symbol)?.name_offset
    } else {
        navigation::declaration_at(file, source, symbol)?.name_offset
    };
    Ok(position_at(source, offset))
}

fn position_at(source: &str, offset: usize) -> Value {
    let before = &source[..offset];
    let col = before.rsplit('\n').next().unwrap().encode_utf16().count();
    json!({"line":before.bytes().filter(|b| *b==b'\n').count(),"character":col})
}

fn pattern_position(source: &str, scope: std::ops::Range<usize>, pattern: &str) -> Result<Value> {
    let regex = regex::Regex::new(pattern)?;
    let mut matches = regex.captures_iter(&source[scope.clone()]);
    let captures = matches.next().context("pattern not found")?;
    ensure!(
        matches.next().is_none(),
        "ambiguous pattern · narrow it or use --within"
    );
    let hit = captures
        .get(usize::from(regex.captures_len() > 1))
        .context("first capture did not participate")?;
    ensure!(!hit.is_empty(), "empty pattern match");
    Ok(position_at(source, scope.start + hit.start()))
}

pub(crate) fn offset(text: &str, starts: &[usize], pos: &Value) -> Result<usize> {
    let line = pos["line"].as_u64().context("missing LSP line")? as usize;
    let mut col = pos["character"].as_u64().context("missing LSP column")?;
    let start = *starts.get(line).context("LSP line outside file")?;
    let end = starts.get(line + 1).map_or(text.len(), |next| next - 1);
    let s = text[start..end].trim_end_matches('\r');
    for (i, c) in s.char_indices() {
        if col == 0 {
            return Ok(start + i);
        }
        col = col
            .checked_sub(c.len_utf16() as u64)
            .context("LSP position inside UTF-16 pair")?;
    }
    ensure!(col == 0, "LSP column outside line");
    Ok(start + s.len())
}

struct Client {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    folders: Value,
    idle: bool,
    id: u32,
    diagnostics: Option<Value>,
    document: Value,
    capabilities: Value,
    symbols: Option<Vec<symbols::Entry>>,
}

impl Client {
    fn send(&mut self, value: Value) -> Result<()> {
        let body = serde_json::to_vec(&value)?;
        write!(self.input, "Content-Length: {}\r\n\r\n", body.len())?;
        self.input.write_all(&body)?;
        self.input.flush()?;
        Ok(())
    }

    fn receive(&mut self) -> Result<Value> {
        let mut size = None;
        let mut header = String::new();
        loop {
            header.clear();
            ensure!(
                self.output.by_ref().take(8192).read_line(&mut header)? > 0,
                "language server exited before replying"
            );
            if header.trim().is_empty() {
                break;
            }
            let (key, val) = header.split_once(':').context("invalid LSP header")?;
            if key.eq_ignore_ascii_case("Content-Length") {
                size = Some(val.trim().parse::<usize>()?);
            }
        }
        let len = size.context("missing LSP Content-Length")?;
        ensure!(len <= 32 * 1024 * 1024, "LSP reply exceeds 32 MiB");
        let mut buf = vec![0; len];
        self.output.read_exact(&mut buf)?;
        let message: Value = serde_json::from_slice(&buf)?;
        if let Some(method) = message["method"].as_str() {
            if method == "textDocument/publishDiagnostics"
                && (message["params"]["uri"] == self.document
                    || cfg!(windows)
                        && message["params"]["uri"].as_str().is_some_and(|uri| {
                            uri.eq_ignore_ascii_case(self.document.as_str().unwrap_or(""))
                        }))
                && message["params"]["version"].as_u64().is_none_or(|v| v == 1)
            {
                self.diagnostics = Some(message["params"]["diagnostics"].clone());
            }
            if method.ends_with("/serverStatus") {
                let params = &message["params"];
                ensure!(
                    params["health"] != "error",
                    "server error: {}",
                    params["message"]
                );
                self.idle = params["quiescent"] == true;
            }
            if let Some(id) = message.get("id") {
                let result = match method {
                    "workspace/workspaceFolders" => self.folders.clone(),
                    "workspace/configuration" => {
                        let n = message["params"]["items"].as_array().map_or(0, Vec::len);
                        Value::Array(vec![Value::Null; n])
                    }
                    "window/workDoneProgress/create"
                    | "client/registerCapability"
                    | "client/unregisterCapability" => Value::Null,
                    _ => {
                        self.send(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"unsupported client method"}}))?;
                        return Ok(message);
                    }
                };
                self.send(json!({"jsonrpc":"2.0","id":id,"result":result}))?;
            }
        }
        Ok(message)
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}))?;
        loop {
            let response = self.receive()?;
            if response.get("method").is_none() && response["id"] == self.id {
                if let Some(error) = response.get("error") {
                    bail!("{method}: {}", error["message"]);
                }
                return response
                    .get("result")
                    .cloned()
                    .context("LSP reply has no result");
            }
        }
    }

    fn initialize(&mut self, doc: &Value, rust_analyzer: bool, op: Operation) -> Result<()> {
        let options = if rust_analyzer {
            json!({"cargo":{"buildScripts":{"enable":false},"autoreload":false},"procMacro":{"enable":false},
                   "checkOnSave":false,"diagnostics":{"enable":op==Operation::Diagnostics},"cachePriming":{"enable":false}})
        } else {
            Value::Null
        };
        let mut params = json!({
            "processId":std::process::id(),"rootUri":self.folders[0]["uri"],"workspaceFolders":self.folders,
            "capabilities":{"experimental":{"serverStatusNotification":true},
                "textDocument":{"references":{},"callHierarchy":{},"definition":{"linkSupport":true},
                    "declaration":{"linkSupport":true},"implementation":{"linkSupport":true},
                    "hover":{"contentFormat":["plaintext","markdown"]},"rename":{},
                    "documentSymbol":{"hierarchicalDocumentSymbolSupport":true},
                    "diagnostic":{},"publishDiagnostics":{"versionSupport":true}},
                "workspace":{"workspaceFolders":true,"workspaceEdit":{"documentChanges":true}}},
            "initializationOptions":options
        });
        if rust_analyzer {
            params["capabilities"]["textDocument"]
                .as_object_mut()
                .unwrap()
                .remove("diagnostic");
        }
        let init = self.request("initialize", params)?;
        if let Some(encoding) = init["capabilities"]["positionEncoding"].as_str() {
            ensure!(
                encoding == "utf-16",
                "unsupported LSP offset encoding: {encoding}"
            );
        }
        self.capabilities = init["capabilities"].clone();
        if rust_analyzer {
            self.capabilities["diagnosticProvider"] = Value::Null;
        }
        self.send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}))?;
        self.send(
            json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":doc}}),
        )?;
        // rust-analyzer can return partial results while its workspace is loading.
        while rust_analyzer && !self.idle {
            self.receive()?;
        }
        Ok(())
    }
    fn query(&mut self, uri: &Value, pos: Value, op: Operation) -> Result<Value> {
        if op == Operation::Symbols {
            return self.request(
                "textDocument/documentSymbol",
                json!({"textDocument":{"uri":uri}}),
            );
        }
        let at = if op == Operation::Rename {
            &pos["position"]
        } else {
            &pos
        };
        let at = if let Some(symbol) = at.as_str() {
            if self.symbols.is_none() {
                let reply = self.request(
                    "textDocument/documentSymbol",
                    json!({"textDocument":{"uri":uri}}),
                )?;
                self.symbols = Some(symbols::entries(&reply, uri)?);
            }
            symbols::resolve(self.symbols.as_ref().unwrap(), symbol)?
        } else {
            at.clone()
        };
        let mut params = json!({"textDocument":{"uri":uri},"position":at});
        match op {
            Operation::Symbols => unreachable!(),
            Operation::Definition => return self.request("textDocument/definition", params),
            Operation::Declaration => return self.request("textDocument/declaration", params),
            Operation::Implementations => {
                return self.request("textDocument/implementation", params);
            }
            Operation::Hover => return self.request("textDocument/hover", params),
            Operation::Rename => {
                params["newName"] = pos["newName"].clone();
                return self.request("textDocument/rename", params);
            }
            Operation::Diagnostics => {
                if !matches!(
                    self.capabilities["diagnosticProvider"],
                    Value::Null | Value::Bool(false)
                ) {
                    let mut request = json!({"textDocument":{"uri":uri}});
                    if let Some(identifier) =
                        self.capabilities["diagnosticProvider"].get("identifier")
                    {
                        request["identifier"] = identifier.clone();
                    }
                    let report = self.request("textDocument/diagnostic", request)?;
                    return report
                        .get("items")
                        .cloned()
                        .context("expected full diagnostic report");
                }
                loop {
                    if let Some(items) = self.diagnostics.take() {
                        return Ok(items);
                    }
                    self.receive()?;
                }
            }
            Operation::References | Operation::Enclosing => {
                params["context"] = json!({"includeDeclaration":false});
                return self.request("textDocument/references", params);
            }
            Operation::Callers => (),
        }
        let prepared = self.request("textDocument/prepareCallHierarchy", params)?;
        let symbols = prepared
            .as_array()
            .filter(|a| !a.is_empty())
            .context("no call hierarchy at this position")?;
        ensure!(
            symbols.len() == 1,
            "ambiguous call hierarchy · use a specific LINE:COLUMN"
        );
        self.request("callHierarchy/incomingCalls", json!({"item":symbols[0]}))
    }
}

struct Source {
    text: String,
    lines: Vec<usize>,
    tree: Option<tree_sitter::Tree>,
    outline: Option<navigation::Outline>,
}

impl Source {
    fn new(text: String, rust_calls: bool) -> Self {
        let lines = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(n, _)| n + 1))
            .collect();
        let tree = if rust_calls {
            let mut parser = tree_sitter::Parser::new();
            parser
                .set_language(&tree_sitter_rust::LANGUAGE.into())
                .ok()
                .and_then(|_| parser.parse(&text, None))
        } else {
            None
        };
        Self {
            text,
            lines,
            tree,
            outline: None,
        }
    }

    fn enclosing(&self, row: usize, col: usize) -> Option<&str> {
        let outline = self.outline.as_ref()?;
        let byte = self.byte(row, col)?;
        outline
            .entries
            .iter()
            .rev()
            .find(|s| s.bytes.contains(&byte))
            .map(|s| s.name.as_str())
    }

    fn byte(&self, row: usize, col: usize) -> Option<usize> {
        let mut units = 0;
        let byte = self
            .line(row)?
            .char_indices()
            .find(|(_, c)| {
                let at = units;
                units += c.len_utf16();
                at == col
            })?
            .0
            + self.lines[row];
        Some(byte)
    }

    fn line(&self, row: usize) -> Option<&str> {
        let start = *self.lines.get(row)?;
        let end = self.lines.get(row + 1).copied().unwrap_or(self.text.len());
        Some(self.text[start..end].trim_end())
    }

    // rust-analyzer's incoming hierarchy can include a stored function value.
    // Only reject proven non-calls. Unmappable macro/partial locations remain visible.
    fn direct_call(&self, row: usize, utf16: usize) -> Option<bool> {
        let tree = self.tree.as_ref()?;
        let byte = self.byte(row, utf16)?;
        let mut node = tree
            .root_node()
            .named_descendant_for_byte_range(byte, byte + 1)?;
        if !matches!(
            node.kind(),
            "identifier" | "field_identifier" | "scoped_identifier"
        ) {
            return None;
        }
        loop {
            let parent = node.parent()?;
            if parent.has_error() {
                return None;
            }
            match parent.kind() {
                "scoped_identifier"
                | "field_expression"
                | "generic_function"
                | "parenthesized_expression" => node = parent,
                "call_expression" => return Some(parent.child_by_field_name("function")? == node),
                "arguments"
                | "let_declaration"
                | "block"
                | "return_expression"
                | "assignment_expression"
                | "tuple_expression"
                | "array_expression"
                | "reference_expression"
                | "type_cast_expression" => return Some(false),
                _ => return None,
            }
        }
    }
}

struct Sources {
    cache: BTreeMap<std::path::PathBuf, Option<Source>>,
    remaining: usize,
}
impl Sources {
    fn new() -> Self {
        Self {
            cache: BTreeMap::new(),
            remaining: 8 * 1024 * 1024,
        }
    }
}

fn format_locations(
    value: Value,
    op: Operation,
    root: &Path,
    sources: &mut Sources,
    locations: bool,
) -> Result<String> {
    let callers = op == Operation::Callers;
    if op == Operation::Hover {
        if value.is_null() {
            return Ok("No hover information".into());
        }
        let content = &value["contents"];
        let parts = content
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(std::slice::from_ref(content));
        return Ok(parts
            .iter()
            .map(|part| {
                part.as_str()
                    .or_else(|| part["value"].as_str())
                    .context("invalid hover content")
            })
            .collect::<Result<Vec<_>>>()?
            .join("\n"));
    }
    let mut rows = BTreeSet::new();
    let mut excluded = 0;
    if !value.is_null() {
        for entry in value
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(std::slice::from_ref(&value))
        {
            let location = if callers { &entry["from"] } else { entry };
            let uri = Url::parse(
                location["uri"]
                    .as_str()
                    .or_else(|| location["targetUri"].as_str())
                    .context("missing location URI")?,
            )?;
            let file = uri
                .to_file_path()
                .ok()
                .map(|p| p.canonicalize().unwrap_or(p));
            let rel = file.as_deref().and_then(|f| f.strip_prefix(root).ok());
            let path = rel
                .or(file.as_deref())
                .map(name)
                .unwrap_or_else(|| uri.to_string());
            let source = rel.filter(|_| !locations).and_then(|p| {
                sources
                    .cache
                    .entry(p.to_owned())
                    .or_insert_with(|| {
                        if sources.remaining == 0 || !crate::brief::allowed(p) {
                            return None;
                        }
                        let text = crate::brief::read(root, &root.join(p))?;
                        if text.len() > sources.remaining {
                            return None;
                        }
                        sources.remaining -= text.len();
                        let mut src =
                            Source::new(text, callers && p.extension().is_some_and(|s| s == "rs"));
                        if op == Operation::Enclosing {
                            src.outline = navigation::definitions(p, &src.text)
                                .ok()
                                .filter(|o| !o.damaged);
                        }
                        Some(src)
                    })
                    .as_ref()
            });
            let range = if callers {
                &location["selectionRange"]
            } else if location.get("targetUri").is_some() {
                &location["targetSelectionRange"]
            } else {
                &location["range"]
            };
            let line = range["start"]["line"]
                .as_u64()
                .and_then(|n| n.checked_add(1))
                .context("invalid location line")?;
            let column = range["start"]["character"]
                .as_u64()
                .and_then(|n| n.checked_add(1))
                .context("invalid location column")?;
            let label = if callers {
                location["name"].as_str().context("missing caller name")?
            } else if op == Operation::Enclosing {
                source
                    .and_then(|src| src.enclosing(line as usize - 1, column as usize - 1))
                    .unwrap_or("")
            } else {
                ""
            };
            let mut evidence = String::new();
            if let Some(src) = source {
                let mut site = line as usize - 1;
                if callers
                    && let Some(ranges) = entry["fromRanges"].as_array().filter(|r| !r.is_empty())
                {
                    let mut actual = None;
                    let mut unknown = false;
                    for range in ranges {
                        let at = &range["start"];
                        let (Some(r), Some(c)) = (at["line"].as_u64(), at["character"].as_u64())
                        else {
                            unknown = true;
                            continue;
                        };
                        if src.tree.is_none() {
                            actual = Some(r as usize);
                            break;
                        }
                        match src.direct_call(r as usize, c as usize) {
                            Some(true) => {
                                actual = Some(r as usize);
                                break;
                            }
                            None => unknown = true,
                            Some(false) => (),
                        }
                    }
                    if let Some(row) = actual {
                        site = row;
                    } else if unknown {
                        evidence.push_str(" · unresolved call site");
                    } else {
                        excluded += 1;
                        continue;
                    }
                }
                if let Some(line_text) = src.line(site) {
                    let mut snippet = line_text.trim().to_owned();
                    crate::clip(&mut snippet, 180, "…");
                    if callers {
                        evidence.push_str(&format!(" · line {}", site + 1));
                    }
                    evidence.push_str(" | ");
                    evidence.push_str(&snippet);
                }
            }
            rows.insert((path, line, column, label.to_owned(), evidence));
        }
    }
    if locations && !rows.is_empty() {
        return Ok(rows
            .into_iter()
            .map(|(path, row, col, _, _)| format!("{path}:{row}:{col}"))
            .collect::<Vec<_>>()
            .join("\n"));
    }
    let mut output = format!(
        "{} semantic {}",
        rows.len(),
        match op {
            Operation::Callers => "callers",
            Operation::Definition => "definitions",
            Operation::Declaration => "declarations",
            Operation::Implementations => "implementations",
            _ => "references",
        }
    );
    if excluded > 0 {
        output.push_str(&format!(" · {excluded} non-call entries excluded"));
    }
    if matches!(op, Operation::References | Operation::Enclosing) {
        output.push_str(" · declaration excluded");
    }
    for (path, row, col, label, evidence) in rows {
        output.push_str(&format!("\n{path}:{row}:{col}"));
        if !label.is_empty() {
            output.push(' ');
            output.push_str(&label);
        }
        output.push_str(&evidence);
    }
    Ok(output)
}

pub fn lookup(opts: &Refs, cli: &Cli) -> Result<Report> {
    let root = storage::project()?;
    let file = opts
        .file
        .canonicalize()
        .with_context(|| opts.file.display().to_string())?;
    ensure!(file.starts_with(&root), "file outside workspace");
    let names: Vec<_> = std::iter::once(&opts.symbol).chain(&opts.also).collect();
    let multi = names.len() > 1;
    if multi {
        query::validate_batch(names.len(), cli)?;
    }
    let source = fs::read_to_string(&file)?;
    let scope = if let Some(within) = &opts.within {
        navigation::declaration_at(&file, &source, within)?.bytes
    } else {
        0..source.len()
    };
    let index = if multi
        && !opts.pattern
        && navigation::language(&file).is_some()
        && names.iter().any(|s| {
            !s.split_once(':')
                .is_some_and(|(r, c)| r.parse::<usize>().is_ok() && c.parse::<usize>().is_ok())
        }) {
        Some(navigation::Declarations::new(&file, &source)?)
    } else {
        None
    };
    let mut positions = Vec::new();
    let slots: Vec<_> = names
        .iter()
        .map(|needle| {
            let pos = if opts.pattern {
                pattern_position(&source, scope.clone(), needle)?
            } else {
                position(&file, &source, needle, index.as_ref())?
            };
            Ok::<_, anyhow::Error>(positions.iter().position(|p| *p == pos).unwrap_or_else(|| {
                positions.push(pos);
                positions.len() - 1
            }))
        })
        .collect();
    let replies = if positions.is_empty() {
        vec![]
    } else {
        let count = positions.len();
        let op = if opts.callers {
            Operation::Callers
        } else if opts.enclosing {
            Operation::Enclosing
        } else if opts.definition {
            Operation::Definition
        } else if opts.declaration {
            Operation::Declaration
        } else if opts.implementations {
            Operation::Implementations
        } else if opts.hover {
            Operation::Hover
        } else {
            Operation::References
        };
        let mut sources = Sources::new();
        match session(&opts.lsp, &root, &file, source, positions, op, |v| {
            format_locations(v, op, &root, &mut sources, opts.locations)
        }) {
            Ok(replies) => replies,
            Err(e) if !multi => return Err(e),
            Err(e) => (0..count).map(|_| Err(anyhow::anyhow!("{e:#}"))).collect(),
        }
    };
    let path = name(file.strip_prefix(&root)?);
    let mut items = Vec::new();
    for (needle, slot) in names.iter().zip(slots) {
        let answer = slot.and_then(|i| replies[i].as_ref().map_err(|e| anyhow::anyhow!("{e:#}")));
        if !multi {
            if opts.locations {
                return Ok(Report::ok(answer?));
            }
            return Ok(Report::ok(format!(
                "{}\nLSP target {needle} in {path}",
                answer?
            )));
        }
        let mut result = match answer {
            Ok(text) => Report::ok(text),
            Err(err) => Report::error(err),
        };
        if cli.compact() && !items.is_empty() {
            result.text.insert_str(0, &format!("{needle}\n"));
        } else {
            result.text.insert_str(0, &format!("{needle} in {path}\n"));
        }
        items.push(Item::from_report("refs", result));
    }
    Ok(query::batch_report(items))
}

pub fn rename(
    server: &Server,
    root: &Path,
    file: &Path,
    source: &str,
    symbol: &str,
    new_name: &str,
) -> Result<Value> {
    let pos = position(file, source, symbol, None)?;
    let param = json!({"position":pos,"newName":new_name});
    session(
        server,
        root,
        file,
        source.to_owned(),
        vec![param],
        Operation::Rename,
        Ok,
    )?
    .remove(0)
}

pub fn ensure_unused(
    server: &Server,
    root: &Path,
    file: &Path,
    source: &str,
    name_offset: usize,
) -> Result<()> {
    let pos = position_at(source, name_offset);
    let value = session(
        server,
        root,
        file,
        source.to_owned(),
        vec![pos],
        Operation::References,
        Ok,
    )?
    .remove(0)?;
    let uses = value
        .as_array()
        .context("server did not confirm zero references")?;
    ensure!(
        uses.is_empty(),
        "{} references remain\n{}",
        uses.len(),
        format_locations(
            value,
            Operation::Enclosing,
            root,
            &mut Sources::new(),
            false
        )?
    );
    Ok(())
}

pub fn diagnostics(opts: &Diagnostics) -> Result<Report> {
    let root = storage::project()?;
    let file = opts.file.canonicalize()?;
    let path = name(file.strip_prefix(&root).context("file outside workspace")?);
    let items = session(
        &opts.lsp,
        &root,
        &file,
        fs::read_to_string(&file)?,
        vec![Value::Null],
        Operation::Diagnostics,
        Ok,
    )?
    .remove(0)
    .context("no diagnostic report received · server must support pull or publish diagnostics")?;
    let mut lines = Vec::new();
    for item in items.as_array().context("invalid diagnostics")? {
        let start = &item["range"]["start"];
        let line = start["line"]
            .as_u64()
            .and_then(|v| v.checked_add(1))
            .context("invalid diagnostic line")?;
        let col = start["character"]
            .as_u64()
            .and_then(|v| v.checked_add(1))
            .context("invalid diagnostic column")?;
        let severity = item["severity"].as_u64().unwrap_or(1);
        if severity > opts.severity.into()
            || opts
                .lines
                .is_some_and(|Lines(a, b)| !(a..=b).contains(&(line as usize)))
        {
            continue;
        }
        let label = match severity {
            1 => "error",
            2 => "warning",
            3 => "info",
            _ => "hint",
        };
        let message = item["message"]
            .as_str()
            .context("missing diagnostic message")?;
        let text = if opts.locations {
            format!("{label} {line}:{col} {message}")
        } else {
            format!("{path}:{line}:{col} {label} {message}")
        };
        lines.push((line, col, text));
    }
    lines.sort();
    if opts.locations && !lines.is_empty() {
        return Ok(Report::ok(
            lines
                .into_iter()
                .map(|(_, _, line)| line)
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    let mut text = format!("{} diagnostics in {path}", lines.len());
    for (_, _, line) in lines {
        text.push('\n');
        text.push_str(&line);
    }
    Ok(Report::ok(text))
}

fn session<T>(
    opts: &Server,
    root: &Path,
    file: &Path,
    source: String,
    positions: Vec<Value>,
    op: Operation,
    mut process: impl FnMut(Value) -> Result<T>,
) -> Result<Vec<Result<T>>> {
    let (id, default, args) = language(file);
    let program = opts
        .server
        .clone()
        .unwrap_or_else(|| OsString::from(default));
    ensure!(!program.is_empty(), "provide --server for this language");
    let executable = which::which(&program).with_context(|| {
        format!(
            "{} unavailable · install a language server or use --server",
            program.to_string_lossy()
        )
    })?;
    let rust_analyzer =
        id == "rust" && executable.file_stem().is_some_and(|s| s == "rust-analyzer");
    let root_uri =
        Url::from_directory_path(root).map_err(|_| anyhow::anyhow!("invalid workspace path"))?;
    let uri = Url::from_file_path(file).map_err(|_| anyhow::anyhow!("invalid file path"))?;
    let folders = json!([{"uri":root_uri.as_str(),"name":root.file_name().unwrap_or_default().to_string_lossy()}]);
    let doc = json!({"uri":uri.as_str(),"languageId":opts.language_id.as_deref().unwrap_or(id),"version":1,"text":source});
    let mut cmd = CommandWrap::with_new(executable, |c| {
        if opts.server.is_some() {
            c.args(&opts.server_arg);
        } else {
            c.args(args);
        }
        if rust_analyzer {
            c.env("CARGO_NET_OFFLINE", "true");
        }
        c.current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
    });
    #[cfg(windows)]
    cmd.wrap(JobObject);
    #[cfg(unix)]
    cmd.wrap(ProcessGroup::leader());
    let timeout = opts.timeout.unwrap_or(if rust_analyzer { 60 } else { 30 });
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let mut child = cmd.spawn().context("start language server")?;
    let mut client = Client {
        input: child.stdin().take().unwrap(),
        output: BufReader::new(child.stdout().take().unwrap()),
        folders,
        idle: false,
        id: 0,
        document: doc["uri"].clone(),
        diagnostics: None,
        capabilities: Value::Null,
        symbols: None,
    };
    let n = positions.len();
    let (tx, rx) = mpsc::sync_channel(1);
    let (finished, cleanup) = mpsc::channel();
    let worker = thread::spawn(move || {
        if let Err(e) = client.initialize(&doc, rust_analyzer, op) {
            for _ in 0..n {
                if tx.send(Err(anyhow::anyhow!("{e:#}"))).is_err() {
                    break;
                }
            }
        } else {
            for pos in positions {
                let reply = client.query(&doc["uri"], pos, op);
                if tx.send(reply).is_err() {
                    return;
                }
            }
            let _ = client.request("shutdown", Value::Null);
            let _ = client.send(json!({"jsonrpc":"2.0","method":"exit","params":null}));
        }
        let _ = finished.send(());
    });
    let remaining = || deadline.saturating_duration_since(Instant::now());
    let mut replies = Vec::with_capacity(n);
    for _ in 0..n {
        let reply = rx
            .recv_timeout(remaining())
            .context("language server timed out or stopped · try --timeout or check the server")
            .and_then(|r| r)
            .and_then(&mut process);
        replies.push(reply);
    }
    drop(rx);
    let _ = cleanup.recv_timeout(remaining().min(Duration::from_millis(100)));
    let _ = child.kill();
    child.wait().context("reap language server")?;
    let _ = worker.join();
    Ok(replies)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_rust_call_sites_by_utf16_position() {
        let prefix = "fn caller(){ let _ = \"🙂\"; ";
        for (expr, expect) in [
            ("Type::flush::<u8>();", Some(true)),
            ("let _f = Type::flush;", Some(false)),
            ("a.flush();", Some(true)),
            ("let _f = register(Type::flush);", Some(false)),
            ("let _f = Type::flush; a.flush();", Some(false)),
            ("(Type::flush)();", Some(true)),
            ("use_macro!(Type::flush);", None),
        ] {
            let src = format!("{prefix}{expr} }}");
            let col = src[..src.find("flush").unwrap()].encode_utf16().count();
            assert_eq!(Source::new(src, true).direct_call(0, col), expect, "{expr}");
        }
    }

    #[test]
    fn snippets_are_limited_to_local_non_sensitive_sources() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("project");
        fs::create_dir(&root).unwrap();
        let mut entries = vec![];
        for (path, line) in [
            ("a.rs", "let ok = sample();"),
            ("b.rs", "let token = sample();"),
            ("../external.rs", "let private = sample();"),
        ] {
            let p = root.join(path);
            fs::write(&p, line).unwrap();
            let url = Url::from_file_path(p.canonicalize().unwrap()).unwrap();
            entries.push(json!({"uri":url.as_str(),"range":{"start":{"line":0,"character":0}}}));
        }
        let report = format_locations(
            Value::Array(entries),
            Operation::References,
            &root,
            &mut Sources::new(),
            false,
        )
        .unwrap();
        assert!(report.contains("a.rs:1:1 | let ok"));
        assert!(!report.contains("let private") && !report.contains("let token"));
    }
}
