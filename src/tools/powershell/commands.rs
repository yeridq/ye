use super::{Params, Rows, Value, display, items};
use crate::tools::{files, network, system};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) fn record(path: &Path) -> Result<Value> {
    file_record(path, &path.symlink_metadata()?)
}

pub(super) fn file_record(path: &Path, meta: &fs::Metadata) -> Result<Value> {
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    let modified: sad_chrono::DateTime<sad_chrono::Local> = meta.modified()?.into();
    Ok(
        json!({"Name":name,"FullName":std::path::absolute(path)?,"Length":meta.len(),"PSIsContainer":meta.is_dir(),"Extension":path.extension().map(|s|format!(".{}",s.to_string_lossy())),"LastWriteTime":modified.to_rfc3339()}),
    )
}

fn child_items(p: &Params) -> Result<Rows> {
    let mut path = PathBuf::from(p.at("path", 0).unwrap_or("."));
    let mut pattern = p
        .get("filter")
        .or_else(|| p.get("include"))
        .map(str::to_owned);
    if path
        .file_name()
        .is_some_and(|v| v.to_string_lossy().contains(['*', '?']))
    {
        pattern = path.file_name().map(|v| v.to_string_lossy().into_owned());
        path.pop();
        if path.as_os_str().is_empty() {
            path = PathBuf::from(".");
        }
    }
    let pattern = pattern
        .map(|s| {
            globset::GlobBuilder::new(&s)
                .case_insensitive(true)
                .build()
                .map(|g| g.compile_matcher())
        })
        .transpose()?;
    let mut output = Rows::new();
    for entry in files::entries(&path, p.has("recurse"), p.has("force"))? {
        if p.has("file") && !entry.is_file() || p.has("directory") && !entry.is_dir() {
            continue;
        }
        if pattern
            .as_ref()
            .is_some_and(|pattern| !pattern.is_match(entry.file_name().unwrap_or_default()))
        {
            continue;
        }
        output.push(if p.has("name") {
            entry.strip_prefix(&path)?.display().to_string().into()
        } else {
            record(&entry)?
        });
    }
    Ok(output)
}

fn content(p: &Params) -> Result<Rows> {
    let path = p.require("path")?;
    let head = p.number("totalcount")?.or(p.number("head")?);
    let tail = p.number("tail")?;
    ensure!(head.is_none() || tail.is_none(), "choose a head or a tail");
    let text = if let Some(count) = head.or(tail) {
        String::from_utf8(crate::tools::lines::portion(path, count, tail.is_some())?.out)?
    } else {
        fs::read_to_string(path)?
    };
    let text = text.trim_start_matches('\u{feff}');
    if p.has("raw") {
        return Ok(vec![text.into()]);
    }
    Ok(text.lines().map(|s| Value::String(s.into())).collect())
}

fn request(name: &str, p: &Params) -> Result<Rows> {
    let mut req = network::Request {
        url: p.require("uri")?.into(),
        method: p.get("method").unwrap_or("GET").into(),
        body: p.get("body").unwrap_or("").as_bytes().to_vec(),
        ..Default::default()
    };
    if let Some(content_type) = p.get("contenttype") {
        req.headers
            .push(("Content-Type".into(), content_type.into()));
    }
    if let Some(seconds) = p.get("timeoutsec") {
        req.seconds = seconds.parse()?;
    }
    let (status, body) = req.send()?;
    ensure!(status < 400, "HTTP {status}");
    if let Some(file) = p.get("outfile") {
        fs::write(file, body)?;
        return Ok(Vec::new());
    }
    let text = String::from_utf8_lossy(&body);
    if name == "Invoke-WebRequest" {
        return Ok(vec![json!({"StatusCode":status,"Content":text})]);
    }
    Ok(vec![
        serde_json::from_str(&text).unwrap_or_else(|_| text.into_owned().into()),
    ])
}

fn format_date(format: &str) -> Result<String> {
    let fmt = format
        .replace("yyyy", "%Y")
        .replace("fff", "%3f")
        .replace("MM", "%m")
        .replace("dd", "%d")
        .replace("HH", "%H")
        .replace("mm", "%M")
        .replace("ss", "%S");
    let items = sad_chrono::format::StrftimeItems::new(&fmt)
        .parse()
        .context("invalid date format")?;
    Ok(sad_chrono::Local::now()
        .format_with_items(items.iter())
        .to_string())
}

pub(super) fn run(name: &str, p: &Params, rows: Rows) -> Result<Rows> {
    let mut out = Rows::new();
    match name {
        "Get-Content" => return content(p),
        "Get-ChildItem" => return child_items(p),
        "Get-Item" => out.push(record(Path::new(p.require("path")?))?),
        "Get-ItemProperty" => return items::properties(p, rows),
        "Rename-Item" => return items::rename(p, rows),
        "Resolve-Path" => out.push(
            fs::canonicalize(p.require("path")?)?
                .display()
                .to_string()
                .trim_start_matches(r"\\?\")
                .to_owned()
                .into(),
        ),
        "Test-Path" => {
            let path = Path::new(p.require("path")?);
            out.push(
                match p
                    .get("pathtype")
                    .unwrap_or("Any")
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "leaf" => path.is_file(),
                    "container" => path.is_dir(),
                    "any" => path.exists(),
                    _ => bail!("unknown path type"),
                }
                .into(),
            );
        }
        "Join-Path" => {
            let child = p
                .at("childpath", usize::from(!p.has("path")))
                .context("missing child path")?;
            out.push(
                Path::new(p.require("path")?)
                    .join(child)
                    .display()
                    .to_string()
                    .into(),
            );
        }
        "Split-Path" => {
            let path = Path::new(p.require("path")?);
            if p.has("isabsolute") {
                out.push(path.is_absolute().into());
            } else if p.has("leaf") {
                out.push(
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                        .into(),
                );
            } else {
                out.push(
                    path.parent()
                        .unwrap_or(Path::new(""))
                        .display()
                        .to_string()
                        .into(),
                );
            }
        }
        "Get-Location" => out.push(json!({"Path":std::env::current_dir()?})),
        "Set-Location" => {
            std::env::set_current_dir(p.require("path")?)?;
            if p.has("passthru") {
                out.push(json!({"Path":std::env::current_dir()?}));
            }
        }
        "Get-FileHash" => {
            let alg = p.get("algorithm").unwrap_or("SHA256").to_ascii_uppercase();
            ensure!(
                matches!(alg.as_str(), "SHA256" | "SHA512"),
                "expected SHA256 or SHA512"
            );
            let paths = if p.has("path") || !p.args.is_empty() {
                p.get("path")
                    .map(str::to_owned)
                    .into_iter()
                    .chain(p.args.iter().cloned())
                    .collect::<Vec<_>>()
            } else {
                rows.iter()
                    .map(|r| display(r.get("FullName").unwrap_or(r)))
                    .collect()
            };
            ensure!(!paths.is_empty(), "missing path");
            for path in paths {
                let hash = crate::ops::files::digest(fs::File::open(&path)?, alg == "SHA512")?;
                out.push(json!({"Algorithm":alg,"Hash":hash.to_ascii_uppercase(),"Path":std::path::absolute(path)?}));
            }
        }
        "New-Item" => {
            let path = Path::new(p.require("path")?);
            ensure!(
                p.get("itemtype")
                    .or(p.get("type"))
                    .is_some_and(|s| s.eq_ignore_ascii_case("directory")),
                "only Directory is supported"
            );
            if !p.has("whatif") {
                if p.has("force") {
                    fs::create_dir_all(path)?
                } else {
                    fs::create_dir(path)?
                }
                out.push(record(path)?);
            }
        }
        "Move-Item" => {
            let source = p.require("path")?;
            let dest = p
                .at("destination", usize::from(!p.has("path")))
                .context("expected destination")?;
            if !p.has("whatif") {
                let target = if Path::new(dest).is_dir() {
                    Path::new(dest).join(
                        Path::new(source)
                            .file_name()
                            .context("missing source name")?,
                    )
                } else {
                    PathBuf::from(dest)
                };
                let mut args = vec![
                    "-LiteralPath".into(),
                    source.to_owned(),
                    "-Destination".into(),
                    dest.to_owned(),
                ];
                if p.has("force") {
                    args.push("-Force".into())
                }
                files::run("mv", &args)?;
                if p.has("passthru") {
                    out.push(record(&target)?)
                }
            }
        }
        "Import-Csv" => {
            let mut r = csv::Reader::from_path(p.require("path")?)?;
            for row in r.deserialize::<std::collections::BTreeMap<String, String>>() {
                out.push(serde_json::to_value(row?)?);
            }
        }
        "Export-Csv" => {
            let path = p.require("path")?;
            let keys = rows
                .first()
                .and_then(Value::as_object)
                .context("expected objects")?
                .keys()
                .collect::<Vec<_>>();
            let mut writer = csv::Writer::from_writer(Vec::new());
            if !p.has("append") || !Path::new(path).exists() {
                writer.write_record(&keys)?;
            }
            for row in &rows {
                writer.write_record(keys.iter().map(|k| display(&row[*k])))?;
            }
            if !p.has("whatif") {
                use std::io::Write;
                fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .create_new(p.has("noclobber"))
                    .truncate(!p.has("append"))
                    .append(p.has("append"))
                    .open(path)?
                    .write_all(&writer.into_inner()?)?;
            }
        }
        "Set-Content" | "Add-Content" | "Out-File" | "Tee-Object" => {
            let path = p
                .get("filepath")
                .map(Ok)
                .unwrap_or_else(|| p.require("path"))?;
            let mut text = if let Some(value) = p.at("value", usize::from(!p.has("path"))) {
                value.into()
            } else {
                rows.iter()
                    .map(display)
                    .collect::<Vec<_>>()
                    .join(if p.has("nonewline") { "" } else { "\n" })
            };
            if !p.has("nonewline") {
                text.push('\n');
            }
            ensure!(
                matches!(
                    p.get("encoding")
                        .unwrap_or("utf8")
                        .to_ascii_lowercase()
                        .as_str(),
                    "utf8" | "utf8nobom" | "ascii"
                ),
                "unsupported encoding"
            );
            if !p.has("whatif") {
                use std::io::Write;
                let append = name == "Add-Content" || p.has("append");
                fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .create_new(p.has("noclobber"))
                    .truncate(!append)
                    .append(append)
                    .open(path)?
                    .write_all(text.as_bytes())?;
            }
            if name == "Tee-Object" {
                out = rows;
            }
        }
        "Remove-Item" => {
            ensure!(
                p.args.len() <= usize::from(!p.has("path")),
                "expected one path"
            );
            let path = Path::new(p.require("path")?);
            if !p.has("whatif") {
                files::remove(path, p.has("recurse"), p.has("force"))?;
            }
        }
        "Copy-Item" => {
            let path = Path::new(p.require("path")?);
            let mut dest = PathBuf::from(
                p.at("destination", usize::from(!p.has("path")))
                    .context("missing destination")?,
            );
            if dest.is_dir() {
                dest.push(path.file_name().context("invalid source")?);
            }
            if !p.has("whatif") {
                files::copy(path, &dest, p.has("recurse"))?;
            }
        }
        "Get-Date" => out.push(format_date(p.get("format").unwrap_or("%F %T"))?.into()),
        "Get-PSDrive" => {
            out = system::disks();
            if let Some(id) = p.at("name", 0) {
                out.retain(|d| display(&d["Name"]).eq_ignore_ascii_case(id));
            }
        }
        "Get-Command" => {
            let name = p.require("name")?;
            if super::super::lookup(name).is_ok() {
                out.push(json!({"Name":name,"Source":"ye"}));
            } else {
                out.push(json!({"Name":name,"Source":which::which(name)?}));
            }
        }
        "Start-Sleep" => {
            let seconds = if let Some(ms) = p.number("milliseconds")? {
                std::time::Duration::from_millis(ms as u64)
            } else {
                system::duration(p.require("seconds")?)?
            };
            std::thread::sleep(seconds);
        }
        "Get-Process" => {
            out = system::processes(
                p.get("id").map(str::parse).transpose()?,
                p.at("name", 0),
                false,
            )?;
            ensure!(!out.is_empty(), "no matching process");
        }
        "Start-Process" => {
            let program = p.require("filepath")?;
            let argv = if let Some(s) = p.get("argumentlist") {
                shell_words::split(s)?
            } else {
                p.args[usize::from(!p.has("filepath"))..].to_vec()
            };
            if !p.has("whatif") {
                let row = system::start(
                    program,
                    &argv,
                    p.has("wait"),
                    p.get("workingdirectory"),
                    p.get("redirectstandardoutput"),
                    p.get("redirectstandarderror"),
                    false,
                )?;
                if p.has("passthru") {
                    out.push(row);
                }
            }
        }
        "Stop-Process" => {
            let ids = if let Some(id) = p.at("id", 0) {
                vec![id.parse()?]
            } else if let Some(name) = p.get("name") {
                ensure!(
                    !name.is_empty() && !name.contains(['*', '?', '[']),
                    "specify an exact process name"
                );
                system::processes(None, Some(name), false)?
                    .iter()
                    .filter_map(|v| v["Id"].as_u64().map(|n| n as u32))
                    .collect()
            } else {
                rows.iter()
                    .filter_map(|v| v["Id"].as_u64().map(|n| n as u32))
                    .collect()
            };
            let result = system::stop(&ids, p.has("whatif"), false)?;
            if !result.out.is_empty() {
                out.push(String::from_utf8(result.out)?.trim_end().to_string().into());
            }
        }
        "Get-NetTCPConnection" => {
            out = network::tcp()?;
            for key in [
                "LocalPort",
                "RemotePort",
                "OwningProcess",
                "State",
                "LocalAddress",
                "RemoteAddress",
            ] {
                if let Some(arg) = p.get(&key.to_lowercase()) {
                    out.retain(|v| display(&v[key]).eq_ignore_ascii_case(arg));
                }
            }
        }
        "Get-CimInstance" => {
            ensure!(!p.has("query"), "use -ClassName and -Filter");
            out = system::cim(
                p.require("classname")?,
                p.get("property").unwrap_or("*"),
                p.get("filter"),
            )?;
        }
        "Invoke-RestMethod" | "Invoke-WebRequest" => return request(name, p),
        "New-Object" => {
            let value = p.get("argumentlist").unwrap_or_default();
            out.push(match p.require("typename")?.to_ascii_lowercase().as_str() {
                "system.text.stringbuilder" | "text.stringbuilder" => {
                    let length = value.encode_utf16().count();
                    json!({"Length":length,"Capacity":length.max(16),"Value":value})
                }
                "system.collections.arraylist" | "collections.arraylist" => json!([]),
                "psobject" | "pscustomobject" | "system.collections.hashtable" => json!({}),
                "system.io.fileinfo" => record(Path::new(value))?,
                _ => bail!(
                    "supported objects: StringBuilder, ArrayList, FileInfo, PSObject and Hashtable"
                ),
            });
        }
        _ => bail!("unsupported cmdlet {name}"),
    }
    Ok(out)
}
