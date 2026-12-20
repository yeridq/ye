use crate::cli::Lines;
use anyhow::{Context, Result, bail, ensure};
use std::path::Path;
use tree_sitter::{Language, Node, Parser};

#[derive(Debug, Clone)]
pub struct Symbol {
    pub name: String,
    pub name_offset: usize,
    pub bytes: std::ops::Range<usize>,
    pub attached_start: usize,
    pub kind: &'static str,
    pub depth: usize,
    pub span: Lines,
    pub signature: String,
    pub import: bool,
}
pub struct Outline {
    pub entries: Vec<Symbol>,
    pub damaged: bool,
}

#[derive(clap::Args, Default, PartialEq)]
pub struct SymbolFilter {
    #[arg(long, help = "Maximum nesting level, 0 for top level")]
    depth: Option<usize>,
    #[arg(
        long,
        value_delimiter = ',',
        help = "Include kinds such as function, method, class, struct, impl, import"
    )]
    kind: Vec<String>,
    #[arg(long, value_delimiter = ',', help = "Omit these declaration kinds")]
    exclude_kind: Vec<String>,
}

impl SymbolFilter {
    pub fn accepts(&self, sym: &Symbol) -> bool {
        self.includes(sym.depth, sym.kind)
    }

    pub fn includes(&self, depth: usize, kind: &str) -> bool {
        self.depth.is_none_or(|limit| depth <= limit)
            && (self.kind.is_empty() || self.kind.iter().any(|k| k == kind))
            && !self.exclude_kind.iter().any(|k| k == kind)
    }
}

fn kind(node: Node<'_>, import: bool, parent: Option<&Symbol>) -> &'static str {
    if import {
        return "import";
    }
    match node.kind() {
        "method_definition"
        | "class_method_definition"
        | "method_signature"
        | "abstract_method_signature" => "method",
        "variable_declarator"
            if node
                .child_by_field_name("value")
                .is_some_and(|v| v.kind() == "class") =>
        {
            "class"
        }
        "function_definition"
        | "function_declaration"
        | "function_statement"
        | "function_item"
        | "function_signature_item"
        | "function_signature"
        | "generator_function_declaration"
        | "variable_declarator"
        | "assignment_statement" => {
            if parent.is_some_and(|p| matches!(p.kind, "impl" | "trait" | "class" | "interface")) {
                "method"
            } else {
                "function"
            }
        }
        "class_definition"
        | "class_statement"
        | "class_declaration"
        | "abstract_class_declaration" => "class",
        "enum_declaration" | "enum_item" | "enum_statement" => "enum",
        "interface_declaration" => "interface",
        "type_definition" | "type_alias_statement" | "type_alias_declaration" => "type",
        "macro_definition" => "macro",
        "struct_item" => "struct",
        "impl_item" => "impl",
        "trait_item" => "trait",
        "mod_item" => "mod",
        "union_item" => "union",
        "type_item" => "type",
        "const_item" => "const",
        "static_item" => "static",
        _ => "other",
    }
}
pub fn language(p: &Path) -> Option<Language> {
    let ext = p.extension()?.to_str()?;
    if ext.bytes().any(|b| b.is_ascii_uppercase()) {
        language_for(&ext.to_ascii_lowercase())
    } else {
        language_for(ext)
    }
}

pub(crate) fn language_for(ext: &str) -> Option<Language> {
    Some(
        match ext {
            "luau" | "lua" => tree_sitter_luau::LANGUAGE,
            "ps1" | "psm1" | "psd1" => tree_sitter_powershell::LANGUAGE,
            "ts" | "mts" | "cts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            "tsx" => tree_sitter_typescript::LANGUAGE_TSX,
            "js" | "jsx" | "mjs" | "cjs" => tree_sitter_javascript::LANGUAGE,
            "py" | "pyi" => tree_sitter_python::LANGUAGE,
            "rs" => tree_sitter_rust::LANGUAGE,
            _ => return None,
        }
        .into(),
    )
}
fn name_of<'a>(n: Node<'_>, src: &'a str) -> Option<&'a str> {
    let field = match n.kind() {
        "impl_item" => "type",
        "type_alias_statement" => "left",
        "function_statement" | "class_statement" | "class_method_definition" | "enum_statement" => {
            let mut cursor = n.walk();
            return n
                .named_children(&mut cursor)
                .find(|c| {
                    matches!(
                        c.kind(),
                        "function_name"
                            | "simple_name"
                            | "identifier"
                            | "type_identifier"
                            | "class_name"
                            | "method_name"
                    )
                })
                .map(|c| &src[c.byte_range()]);
        }
        "variable_declarator"
            if n.child_by_field_name("value").is_some_and(|v| {
                matches!(
                    v.kind(),
                    "arrow_function" | "function_expression" | "generator_function" | "class"
                )
            }) =>
        {
            "name"
        }
        "assignment_statement"
            if src[n.byte_range()]
                .split_once('=')
                .is_some_and(|(_, val)| val.trim_start().starts_with("function")) =>
        {
            return Some(src[n.byte_range()].split_once('=')?.0.trim());
        }
        "function_declaration"
        | "function_definition"
        | "generator_function_declaration"
        | "class_definition"
        | "class_declaration"
        | "abstract_class_declaration"
        | "method_definition"
        | "function_signature"
        | "method_signature"
        | "abstract_method_signature"
        | "interface_declaration"
        | "type_alias_declaration"
        | "enum_declaration"
        | "type_definition"
        | "function_item"
        | "function_signature_item"
        | "struct_item"
        | "enum_item"
        | "trait_item"
        | "mod_item"
        | "union_item"
        | "type_item"
        | "const_item"
        | "static_item"
        | "macro_definition" => "name",
        _ => return None,
    };
    n.child_by_field_name(field).map(|x| &src[x.byte_range()])
}
fn import_node(n: Node<'_>, s: &str) -> bool {
    match n.kind() {
        "import_statement"
        | "import_from_statement"
        | "future_import_statement"
        | "use_declaration"
        | "extern_crate_declaration"
        | "using_statement" => true,
        "variable_declaration" | "lexical_declaration" | "local_declaration" => {
            s.lines().next().is_some_and(|l| l.contains("require("))
        }
        "command" => {
            s.get(..13)
                .is_some_and(|x| x.eq_ignore_ascii_case("import-module"))
                || s.get(..6).is_some_and(|x| x.eq_ignore_ascii_case("using "))
        }
        _ => false,
    }
}
fn declaration<'a>(mut n: Node<'a>) -> Node<'a> {
    while let Some(p) = n.parent() {
        match p.kind() {
            "decorated_definition" | "export_statement" | "ambient_declaration" => n = p,
            "lexical_declaration" | "variable_declaration" if p.named_child_count() == 1 => n = p,
            _ => break,
        }
    }
    n
}

fn attached_start(mut node: Node<'_>, src: &str) -> usize {
    while let Some(previous) = node.prev_named_sibling() {
        let text = &src[previous.byte_range()];
        if !(previous.kind() == "attribute_item"
            || text.starts_with("///")
            || text.starts_with("/**"))
            || !src[previous.end_byte()..node.start_byte()]
                .trim()
                .is_empty()
        {
            break;
        }
        node = previous;
    }
    node.start_byte()
}
fn signature(n: Node<'_>, outer: Node<'_>, src: &str) -> String {
    let mut body = n.child_by_field_name("body");
    if let Some(val) = n.child_by_field_name("value")
        && n.kind() == "variable_declarator"
    {
        body = val.child_by_field_name("body");
    }
    if n.kind() == "assignment_statement" {
        body = n
            .named_child(1)
            .and_then(|list| list.named_child(0))
            .and_then(|f| f.child_by_field_name("body"));
    }
    let end = body.map(|b| b.start_byte()).unwrap_or(n.end_byte());
    let head = &src[outer.start_byte()..end];
    let head = if matches!(
        n.kind(),
        "function_statement" | "class_statement" | "class_method_definition" | "enum_statement"
    ) {
        head.split('{').next().unwrap_or(head)
    } else {
        head
    };
    let mut sig = head.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((at, _)) = sig.char_indices().nth(200) {
        sig.truncate(at);
        sig.push('…');
    }
    sig
}

pub fn parse(path: &Path, src: &str) -> Result<Outline> {
    scan(path, src, true)
}

/// Locate syntax nodes without allocating a display signature for each one.
pub fn definitions(path: &Path, src: &str) -> Result<Outline> {
    scan(path, src, false)
}

fn scan(path: &Path, src: &str, outline: bool) -> Result<Outline> {
    let lang = language(path).context("unsupported extension")?;
    let mut parser = Parser::new();
    parser.set_language(&lang)?;
    let tree = parser.parse(src, None).context("parser stopped")?;
    let mut out = Outline {
        entries: vec![],
        damaged: tree.root_node().has_error(),
    };
    let mut cursor = tree.walk();
    let mut scopes: Vec<(usize, usize, Option<String>)> = Vec::new();
    loop {
        let n = cursor.node();
        // All supported declarations have a child (name or body). Identifiers,
        // literals and punctuation make up most nodes in a large source file.
        let branch = n.child_count() != 0;
        if branch && n.is_named() {
            let import = outline && import_node(n, &src[n.byte_range()]);
            let name = name_of(n, src);
            if name.is_some() || import {
                while scopes
                    .last()
                    .is_some_and(|(end, ..)| *end <= n.start_byte())
                {
                    scopes.pop();
                }
                // name_of always returns a slice of src, even for decorated declarations.
                let name_offset = name.map_or(n.start_byte(), |s| {
                    s.as_ptr() as usize - src.as_ptr() as usize
                        + s.rfind(['.', ':']).map_or(0, |pos| pos + 1)
                });
                let outer = declaration(n);
                let mut name = match name {
                    Some(s) if s.contains(':') => s.replace(':', ".").replace("..", "."),
                    Some(s) => s.to_owned(),
                    None => String::new(),
                };
                if !name.is_empty()
                    && !name.contains('.')
                    && let Some((_, parent, alias)) = scopes.last()
                {
                    name = format!(
                        "{}.{name}",
                        alias.as_ref().unwrap_or(&out.entries[*parent].name)
                    );
                }
                let depth = scopes.len();
                let kind = kind(n, import, scopes.last().map(|(_, i, _)| &out.entries[*i]));
                let signature = if outline || kind == "impl" {
                    signature(n, outer, src)
                } else {
                    String::new()
                };
                if !name.is_empty() {
                    let alias = if kind == "impl" {
                        let label = if let Some((_, i, _)) = scopes.last() {
                            format!("{}.{signature}", out.entries[*i].name)
                        } else {
                            signature.clone()
                        };
                        Some(std::mem::replace(&mut name, label))
                    } else {
                        None
                    };
                    scopes.push((n.end_byte(), out.entries.len(), alias));
                }
                let start = outer.start_position().row + 1;
                let end = outer.end_position();
                out.entries.push(Symbol {
                    name,
                    name_offset,
                    bytes: outer.byte_range(),
                    attached_start: attached_start(outer, src),
                    kind,
                    depth,
                    span: Lines(start, (end.row + usize::from(end.column > 0)).max(start)),
                    signature,
                    import,
                });
            }
        }
        if branch && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Ok(out);
            }
        }
    }
}

fn key(path: &Path, name: &str) -> String {
    let mut key = name.replace("::", ".").replace([':', '/'], ".");
    if path
        .extension()
        .is_some_and(|e| e.to_string_lossy().to_ascii_lowercase().starts_with("ps"))
    {
        key.make_ascii_lowercase();
    }
    key
}

pub fn selector(needle: &str) -> (&str, Option<usize>) {
    if let Some((path, index)) = needle.strip_suffix(']').and_then(|s| s.rsplit_once('['))
        && let Ok(index) = index.parse()
    {
        return (path, Some(index));
    }
    (needle, None)
}

fn candidates(name: &str) -> impl Iterator<Item = &str> {
    std::iter::once(name).chain(name.match_indices('.').map(|(i, _)| &name[i + 1..]))
}

pub fn contains(path: &Path, sym: &Symbol, needle: &str) -> bool {
    !sym.import && key(path, &sym.name).contains(&key(path, needle))
}

pub fn matching<'a>(path: &Path, outline: &'a Outline, needle: &str) -> Vec<&'a Symbol> {
    let (needle, index) = selector(needle);
    let absolute = needle.starts_with('/');
    let wanted = key(path, needle.trim_start_matches('/'));
    let ps = path
        .extension()
        .is_some_and(|e| e.to_string_lossy().to_ascii_lowercase().starts_with("ps"));
    outline
        .entries
        .iter()
        .filter(|sym| {
            !sym.import
                && candidates(&sym.name)
                    .take(if absolute { 1 } else { usize::MAX })
                    .any(|n| n == wanted || (ps && n.eq_ignore_ascii_case(&wanted)))
        })
        .skip(index.unwrap_or(0))
        .take(if index.is_some() { 1 } else { usize::MAX })
        .collect()
}

fn unique<'a>(
    path: &Path,
    needle: &str,
    damaged: bool,
    matches: &[&'a Symbol],
) -> Result<&'a Symbol> {
    ensure!(
        !damaged,
        "syntax errors prevent reliable spans · use ye map or read a range"
    );
    match matches {
        [sym] => Ok(*sym),
        [] => bail!("symbol {needle} not found · try ye map {}", path.display()),
        many => bail!(
            "ambiguous {needle} · {}",
            many.iter()
                .take(10)
                .enumerate()
                .map(|(i, s)| format!("{needle}[{i}] {} {}-{}", s.name, s.span.0, s.span.1))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

pub struct Declarations {
    outline: Outline,
    by_name: std::collections::HashMap<String, Vec<usize>>,
}
impl Declarations {
    pub fn new(path: &Path, src: &str) -> Result<Self> {
        let outline = definitions(path, src)?;
        let mut by_name =
            std::collections::HashMap::<String, Vec<usize>>::with_capacity(outline.entries.len());
        for (i, sym) in outline
            .entries
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.import)
        {
            let leaf = sym.name.rsplit('.').next().unwrap();
            by_name.entry(key(path, leaf)).or_default().push(i);
        }
        Ok(Self { outline, by_name })
    }
    pub fn matches(&self, path: &Path, needle: &str) -> Vec<&Symbol> {
        if needle.contains(['/', '.', ':']) || needle.ends_with(']') {
            return matching(path, &self.outline, needle);
        }
        self.by_name
            .get(&key(path, needle))
            .into_iter()
            .flatten()
            .map(|&i| &self.outline.entries[i])
            .collect()
    }
    pub fn damaged(&self) -> bool {
        self.outline.damaged
    }
    pub fn get(&self, path: &Path, needle: &str) -> Result<&Symbol> {
        unique(path, needle, self.damaged(), &self.matches(path, needle))
    }
}

pub fn locate(path: &Path, src: &str, needle: &str) -> Result<Lines> {
    Ok(declaration_at(path, src, needle)?.span)
}

pub fn declaration_at(path: &Path, src: &str, needle: &str) -> Result<Symbol> {
    let outline = definitions(path, src)?;
    let found = matching(path, &outline, needle);
    Ok(unique(path, needle, outline.damaged, &found)?.clone())
}
