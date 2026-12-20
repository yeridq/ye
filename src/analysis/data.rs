use crate::{Report, cli::Cli, insights, query::enough};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    fmt::Write,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

fn input(p: &Path) -> Result<Vec<u8>> {
    if p == Path::new("-") {
        let mut b = vec![];
        io::stdin().read_to_end(&mut b)?;
        Ok(b)
    } else {
        fs::read(p).with_context(|| p.display().to_string())
    }
}
pub fn diff(a: &Path, b: &Path, cli: &Cli) -> Result<Report> {
    ensure!(a != Path::new("-") || b != a, "stdin may only be used once");
    let mut out = String::new();
    let mut limit = cli.budget as usize;
    compare(
        "",
        Some(&serde_json::from_slice(&input(a)?)?),
        Some(&serde_json::from_slice(&input(b)?)?),
        &mut out,
        &mut limit,
        cli,
    )?;
    if out.is_empty() {
        out.push_str("No changes")
    }
    Ok(Report::ok(out))
}
fn compare(
    path: &str,
    a: Option<&Value>,
    b: Option<&Value>,
    out: &mut String,
    limit: &mut usize,
    cli: &Cli,
) -> Result<bool> {
    match (a, b) {
        (Some(Value::Object(x)), Some(Value::Object(y))) => {
            for k in x.keys().chain(y.keys()).collect::<BTreeSet<_>>() {
                let next = format!("{path}/{}", k.replace('~', "~0").replace('/', "~1"));
                if compare(&next, x.get(k), y.get(k), out, limit, cli)? {
                    return Ok(true);
                }
            }
        }
        (Some(Value::Array(x)), Some(Value::Array(y))) => {
            for i in 0..x.len().max(y.len()) {
                if compare(&format!("{path}/{i}"), x.get(i), y.get(i), out, limit, cli)? {
                    return Ok(true);
                }
            }
        }
        _ if a == b => {}
        _ => {
            let show = |v: Option<&Value>| v.map_or_else(|| "<absent>".into(), Value::to_string);
            writeln!(
                out,
                "{} {} -> {}",
                serde_json::to_string(path)?,
                show(a),
                show(b)
            )?;
            return Ok(enough(out, limit, cli));
        }
    }
    Ok(false)
}
fn xml(n: roxmltree::Node, depth: usize) -> Result<Value> {
    ensure!(depth < 100, "XML nesting too deep");
    let mut obj = serde_json::Map::new();
    for a in n.attributes() {
        obj.insert(format!("@{}", a.name()), a.value().into());
    }
    let mut text = String::new();
    for c in n.children() {
        if c.is_text() {
            text.push_str(c.text().unwrap_or_default())
        }
        if !c.is_element() {
            continue;
        }
        let key = c.tag_name().name();
        let v = xml(c, depth + 1)?;
        match obj.get_mut(key) {
            None => {
                obj.insert(key.to_string(), v);
            }
            Some(Value::Array(items)) => items.push(v),
            Some(prev) => *prev = Value::Array(vec![prev.take(), v]),
        }
    }
    if obj.is_empty() {
        return Ok(text.into());
    }
    if !text.trim().is_empty() {
        obj.insert("#text".into(), text.into());
    }
    Ok(obj.into())
}
pub fn query(code: &str, p: &Path, format: Option<&str>, raw: bool, cli: &Cli) -> Result<Report> {
    let bytes = input(p)?;
    let s = std::str::from_utf8(&bytes)?.trim_start_matches('\u{feff}');
    let ext = format
        .or_else(|| p.extension()?.to_str())
        .unwrap_or("yaml")
        .to_ascii_lowercase();
    let value = match ext.as_str() {
        "yaml" | "yml" => {
            let mut stream = vec![];
            for doc in serde_saphyr::read::<_, Value>(&mut s.as_bytes()) {
                serde_json::to_writer(&mut stream, &doc?)?;
                stream.push(b'\n')
            }
            return insights::filter_json(code, stream.as_slice(), raw, cli);
        }
        "toml" => serde_json::to_value(toml::from_str::<toml::Value>(s)?)?,
        "xml" => {
            let doc = roxmltree::Document::parse(s)?;
            let root = doc.root_element();
            json!({(root.tag_name().name()):xml(root,0)?})
        }
        "json" | "jsonl" => return insights::filter_json(code, s.as_bytes(), raw, cli),
        "csv" | "tsv" => {
            let mut reader = csv::ReaderBuilder::new()
                .delimiter(if ext == "csv" { b',' } else { b'\t' })
                .from_reader(s.as_bytes());
            let headers = reader.headers()?.clone();
            unique(&headers)?;
            let rows = reader
                .records()
                .map(|r| {
                    Ok(Value::Object(
                        headers
                            .iter()
                            .zip(r?.iter())
                            .map(|(k, v)| (k.to_owned(), v.into()))
                            .collect(),
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            Value::Array(rows)
        }
        _ => bail!("unsupported format {ext}"),
    };
    insights::filter_json(code, serde_json::to_vec(&value)?.as_slice(), raw, cli)
}
#[derive(clap::Subcommand)]
pub enum Csv {
    #[command(about = "Read CSV as JSON objects")]
    Import {
        file: PathBuf,
    },
    #[command(about = "Convert a JSON object array to CSV")]
    Export {
        file: PathBuf,
    },
    #[command(about = "Filter CSV rows by exact field value or regex")]
    Filter {
        column: String,
        value: String,
        file: PathBuf,
        #[arg(long)]
        regex: bool,
        #[arg(long)]
        invert: bool,
    },
    Select {
        #[arg(value_delimiter = ',', num_args = 1, required = true)]
        columns: Vec<String>,
        file: PathBuf,
    },
    Stats {
        file: PathBuf,
    },
    Join {
        key: String,
        left: PathBuf,
        right: PathBuf,
    },
}
fn unique(h: &csv::StringRecord) -> Result<()> {
    ensure!(
        !h.is_empty() && h.iter().collect::<BTreeSet<_>>().len() == h.len(),
        "expected unique CSV headers"
    );
    Ok(())
}
fn column(h: &csv::StringRecord, k: &str) -> Result<usize> {
    h.iter()
        .position(|v| v == k)
        .with_context(|| format!("unknown column {k}"))
}
impl Csv {
    pub fn run(&self) -> Result<Report> {
        let p = match self {
            Self::Export { file } => {
                let rows: Vec<serde_json::Map<String, Value>> =
                    serde_json::from_slice(&input(file)?)?;
                let keys = rows.iter().flat_map(|r| r.keys()).collect::<BTreeSet<_>>();
                ensure!(!keys.is_empty(), "expected a nonempty JSON object array");
                let mut w = csv::Writer::from_writer(Vec::new());
                w.write_record(&keys)?;
                for row in &rows {
                    w.write_record(keys.iter().map(|key| match row.get(*key) {
                        None | Some(Value::Null) => String::new(),
                        Some(Value::String(s)) => s.clone(),
                        Some(v) => v.to_string(),
                    }))?;
                }
                let mut output = String::from_utf8(w.into_inner()?)?;
                output.pop();
                return Ok(Report::ok(output));
            }
            Self::Import { file } | Self::Filter { file, .. } => file,
            Self::Select { file, .. } | Self::Stats { file } => file,
            Self::Join { left, .. } => left,
        };
        let mut r = csv::Reader::from_reader(io::Cursor::new(input(p)?));
        let h = r.headers()?.clone();
        unique(&h)?;
        let mut w = csv::Writer::from_writer(Vec::new());
        match self {
            Self::Export { .. } => unreachable!(),
            Self::Import { .. } => {
                let mut out = String::from("[");
                for (i, row) in r.records().enumerate() {
                    if i > 0 {
                        out.push(',')
                    }
                    let row = row?;
                    let v = h
                        .iter()
                        .zip(row.iter())
                        .collect::<std::collections::BTreeMap<_, _>>();
                    out.push_str(&serde_json::to_string(&v)?);
                }
                out.push(']');
                return Ok(Report::ok(out));
            }
            Self::Filter {
                column: key,
                value,
                regex,
                invert,
                ..
            } => {
                let index = column(&h, key)?;
                let re = regex.then(|| regex::Regex::new(value)).transpose()?;
                w.write_record(&h)?;
                for r in r.records() {
                    let row = r?;
                    let s = &row[index];
                    if re.as_ref().map_or(s == value, |r| r.is_match(s)) != *invert {
                        w.write_record(&row)?;
                    }
                }
            }
            Self::Select { columns, .. } => {
                let ids = columns
                    .iter()
                    .map(|k| column(&h, k))
                    .collect::<Result<Vec<_>>>()?;
                w.write_record(columns)?;
                for row in r.records() {
                    let row = row?;
                    w.write_record(ids.iter().map(|&i| &row[i]))?
                }
            }
            Self::Stats { .. } => {
                let mut stats =
                    vec![(0usize, 0usize, f64::INFINITY, f64::NEG_INFINITY, 0.); h.len()];
                for row in r.records() {
                    for (s, v) in stats.iter_mut().zip(row?.iter()) {
                        if v.is_empty() {
                            s.0 += 1
                        }
                        if let Ok(x) = v.parse::<f64>()
                            && x.is_finite()
                        {
                            s.1 += 1;
                            s.2 = s.2.min(x);
                            s.3 = s.3.max(x);
                            s.4 += x
                        }
                    }
                }
                w.write_record(["column", "empty", "numeric", "min", "max", "mean"])?;
                for (k, (empty, n, min, max, sum)) in h.iter().zip(stats) {
                    let show = |x: f64| if n == 0 { String::new() } else { x.to_string() };
                    w.write_record([
                        k.to_owned(),
                        empty.to_string(),
                        n.to_string(),
                        show(min),
                        show(max),
                        show(sum / n as f64),
                    ])?
                }
            }
            Self::Join { key, right, .. } => {
                ensure!(
                    right != Path::new("-") || p != right,
                    "stdin may only be used once"
                );
                let mut other = csv::Reader::from_reader(io::Cursor::new(input(right)?));
                let rh = other.headers()?.clone();
                unique(&rh)?;
                let (i, j) = (column(&h, key)?, column(&rh, key)?);
                let mut map = HashMap::<String, Vec<csv::StringRecord>>::new();
                for row in other.records() {
                    let row = row?;
                    map.entry(row[j].to_owned()).or_default().push(row)
                }
                let mut headers = h.clone();
                for (k, v) in rh.iter().enumerate() {
                    if k != j {
                        let mut name = v.to_owned();
                        while headers.iter().any(|s| s == name) {
                            name = format!("right.{name}")
                        }
                        headers.push_field(&name)
                    }
                }
                w.write_record(&headers)?;
                for row in r.records() {
                    let row = row?;
                    if let Some(matches) = map.get(&row[i]) {
                        for m in matches {
                            w.write_record(
                                row.iter().chain(
                                    m.iter()
                                        .enumerate()
                                        .filter_map(|(k, v)| (k != j).then_some(v)),
                                ),
                            )?
                        }
                    }
                }
            }
        }
        let mut text = String::from_utf8(w.into_inner()?)?;
        if text.ends_with('\n') {
            text.pop();
        }
        Ok(Report::ok(text))
    }
}
