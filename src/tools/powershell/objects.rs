use super::{Params, Rows, Value, display, render};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, json};
use std::{cmp::Ordering, collections::BTreeMap};

pub fn filter(name: &str) -> bool {
    matches!(
        name,
        "Select-Object"
            | "Select-String"
            | "ForEach-Object"
            | "Where-Object"
            | "Out-Null"
            | "Format-Table"
            | "Sort-Object"
            | "ConvertTo-Json"
            | "Measure-Object"
            | "Out-String"
            | "ConvertFrom-Json"
            | "Group-Object"
            | "Format-List"
    )
}

fn get(row: &Value, field: &str) -> Value {
    let mut v = row.clone();
    for field in field
        .trim_start_matches("$_")
        .trim_start_matches('.')
        .split('.')
        .filter(|s| !s.is_empty())
    {
        v = if let Some(obj) = v.as_object() {
            obj.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(field))
                .map_or(Value::Null, |(_, v)| v.clone())
        } else if field.eq_ignore_ascii_case("Length") {
            Value::from(
                v.as_array()
                    .map_or_else(|| display(&v).encode_utf16().count(), Vec::len),
            )
        } else {
            Value::Null
        };
    }
    v
}

fn compare(a: &Value, b: &Value) -> Ordering {
    let a = display(a);
    let b = display(b);
    match (a.parse::<f64>(), b.parse::<f64>()) {
        (Ok(a), Ok(b)) => a.total_cmp(&b),
        _ => a.to_lowercase().cmp(&b.to_lowercase()),
    }
}

fn select(row: Value, fields: Option<&str>) -> Value {
    let Some(fields) = fields.filter(|s| *s != "*") else {
        return row;
    };
    Value::Object(
        fields
            .split(',')
            .map(str::trim)
            .map(|k| (k.to_owned(), get(&row, k)))
            .collect(),
    )
}

#[cfg(windows)]
fn change_case(text: &str, upper: bool, invariant: bool) -> Result<String> {
    use windows_sys::Win32::Globalization::{
        LCMAP_LINGUISTIC_CASING, LCMAP_LOWERCASE, LCMAP_UPPERCASE, LCMapStringEx,
    };
    if text.is_empty() {
        return Ok(String::new());
    }
    let input: Vec<u16> = text.encode_utf16().collect();
    let len = i32::try_from(input.len())?;
    let mut flags = if upper {
        LCMAP_UPPERCASE
    } else {
        LCMAP_LOWERCASE
    };
    let locale = if invariant {
        std::ptr::from_ref(&0u16)
    } else {
        flags |= LCMAP_LINGUISTIC_CASING;
        std::ptr::null()
    };
    let mut result = vec![0u16; input.len()];
    let count = unsafe {
        LCMapStringEx(
            locale,
            flags,
            input.as_ptr(),
            len,
            result.as_mut_ptr(),
            len,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    if count == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(String::from_utf16(&result[..count as usize])?)
}

#[cfg(not(windows))]
fn change_case(text: &str, upper: bool, invariant: bool) -> Result<String> {
    Ok(text
        .chars()
        .map(|ch| {
            if invariant && matches!(ch, 'ı' | 'İ') {
                return ch;
            }
            if upper {
                let mut mapped = ch.to_uppercase();
                let first = mapped.next().unwrap_or(ch);
                if mapped.next().is_none() { first } else { ch }
            } else {
                ch.to_lowercase().next().unwrap_or(ch)
            }
        })
        .collect())
}

pub(super) fn members(mut value: Value, chain: &str) -> Result<Value> {
    for part in chain.split('.') {
        let part = part.trim();
        value = match part.to_ascii_lowercase().as_str() {
            method @ ("toupper()" | "toupperinvariant()" | "tolower()" | "tolowerinvariant()") => {
                change_case(
                    value.as_str().context("expected a string")?,
                    method.starts_with("toupper"),
                    method.ends_with("invariant()"),
                )?
                .into()
            }
            "trim()" => display(&value).trim().to_owned().into(),
            "trimstart()" => display(&value).trim_start().to_owned().into(),
            "trimend()" => display(&value).trim_end().to_owned().into(),
            "tostring()" => display(&value).into(),
            "length" => get(&value, "Length"),
            _ => bail!("unsupported member {part}"),
        };
    }
    Ok(value)
}

fn expression(row: &Value, expr: &str) -> Result<Value> {
    let expr = expr
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .trim();
    if let Some(s) = expr.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return Ok(Value::String(s.replace("$_", &display(row))));
    }
    let mut terms = expr.splitn(3, char::is_whitespace);
    let first = terms.next().unwrap_or_default();
    if let Some(chain) = first.strip_prefix("$_.")
        && chain.contains('(')
        && terms.clone().next().is_none()
    {
        return members(row.clone(), chain);
    }
    if first.ends_with("()") || !first.starts_with("$_") {
        let method = first
            .trim_start_matches("$_.")
            .trim_end_matches("()")
            .to_ascii_lowercase();
        return Ok(match method.as_str() {
            "toupper" => display(row).to_uppercase().into(),
            "tolower" => display(row).to_lowercase().into(),
            "trim" => display(row).trim().to_owned().into(),
            _ if !first.contains('(') => get(row, first),
            _ => bail!("unsupported member {first}"),
        });
    }
    let value = get(row, first);
    let Some(operator) = terms.next() else {
        return Ok(value);
    };
    let rhs = terms
        .next()
        .context("expected a right operand")?
        .trim()
        .trim_matches(['\'', '"']);
    let op = operator.to_ascii_lowercase();
    if matches!(op.as_str(), "%" | "*" | "+" | "-" | "/") {
        let a = display(&value).parse::<i64>()?;
        let b = rhs.parse::<i64>()?;
        let n = match op.as_str() {
            "%" => a.checked_rem(b),
            "*" => a.checked_mul(b),
            "+" => a.checked_add(b),
            "-" => a.checked_sub(b),
            _ => a.checked_div(b),
        };
        return Ok(n.context("invalid integer operation")?.into());
    }
    let order = compare(&value, &Value::String(rhs.to_owned()));
    Ok(Value::Bool(match op.trim_start_matches('-') {
        "eq" => order.is_eq(),
        "ne" => !order.is_eq(),
        "gt" => order.is_gt(),
        "lt" => order.is_lt(),
        "le" => !order.is_gt(),
        "ge" => !order.is_lt(),
        "like" => globset::GlobBuilder::new(rhs)
            .case_insensitive(true)
            .build()?
            .compile_matcher()
            .is_match(display(&value)),
        "match" => regex::RegexBuilder::new(rhs)
            .case_insensitive(true)
            .build()?
            .is_match(&display(&value)),
        _ => bail!("unsupported operator {op}"),
    }))
}

fn search(p: &Params, rows: Rows) -> Result<Rows> {
    let pattern = p.require("pattern")?;
    let pattern = if p.has("simplematch") {
        regex::escape(pattern)
    } else {
        pattern.into()
    };
    let re = regex::RegexBuilder::new(&pattern)
        .case_insensitive(!p.has("casesensitive"))
        .build()?;
    let path = p.get("path").or_else(|| {
        p.args
            .get(usize::from(!p.has("pattern")))
            .map(String::as_str)
    });
    let text = if let Some(path) = path {
        std::fs::read_to_string(path)?
    } else {
        render(&rows)
    };
    let mut result = Rows::new();
    for (n, line) in text.lines().enumerate() {
        if re.is_match(line) == p.has("notmatch") {
            continue;
        }
        if p.has("quiet") {
            return Ok(vec![true.into()]);
        }
        result.push(if path.is_some() {
            json!({"Line":line,"LineNumber":n+1,"Path":path})
        } else {
            line.into()
        });
    }
    if p.has("quiet") {
        result.push(false.into());
    }
    Ok(result)
}

pub fn run(name: &str, p: &Params, mut rows: Rows) -> Result<Rows> {
    let field = p.at("property", 0);
    let mut output = Rows::new();
    match name {
        "Out-Null" => {}
        "Select-String" => return search(p, rows),
        "ConvertFrom-Json" => {
            let source = rows.iter().map(display).collect::<Vec<_>>().join("\n");
            let v: Value = serde_json::from_str(source.trim_start_matches('\u{feff}'))?;
            match v {
                Value::Array(values) if !p.has("noenumerate") => output = values,
                _ => output.push(v),
            }
        }
        "ConvertTo-Json" => {
            let v = if rows.len() == 1 {
                rows.pop().unwrap()
            } else {
                Value::Array(rows)
            };
            output.push(Value::String(if p.has("compress") {
                serde_json::to_string(&v)?
            } else {
                serde_json::to_string_pretty(&v)?
            }));
        }
        "Select-Object" => {
            let start = p.number("skip")?.unwrap_or(0).min(rows.len());
            let end = rows
                .len()
                .saturating_sub(p.number("skiplast")?.unwrap_or(0))
                .max(start);
            let end = start + p.number("first")?.unwrap_or(end - start).min(end - start);
            let start = end - p.number("last")?.unwrap_or(end - start).min(end - start);
            for row in rows.drain(start..end) {
                let value = if let Some(key) = p.get("expandproperty") {
                    get(&row, key)
                } else {
                    select(row, field)
                };
                if !p.has("unique") || !output.contains(&value) {
                    output.push(value);
                }
            }
        }
        "ForEach-Object" | "Where-Object" => {
            let expr = if let Some((op, value)) = p.options.iter().find(|(op, _)| {
                matches!(
                    op.as_str(),
                    "gt" | "ge" | "lt" | "le" | "ne" | "eq" | "like" | "match"
                )
            }) {
                format!("$_.{} -{op} {value}", field.unwrap_or_default())
            } else {
                p.require("membername")?.to_owned()
            };
            for row in rows {
                let v = expression(&row, &expr)?;
                if name == "ForEach-Object" {
                    output.push(v);
                } else if !matches!(v, Value::Null | Value::Bool(false))
                    && v.as_i64() != Some(0)
                    && v.as_str() != Some("")
                {
                    output.push(row);
                }
            }
        }
        "Sort-Object" => {
            let key = |v: &Value| get(v, field.unwrap_or_default());
            rows.sort_by(|a, b| {
                let o = compare(&key(a), &key(b));
                if p.has("descending") { o.reverse() } else { o }
            });
            if p.has("unique") {
                rows.dedup_by(|a, b| compare(&key(a), &key(b)) == Ordering::Equal);
            }
            output = rows;
        }
        "Group-Object" => {
            let mut groups = BTreeMap::<String, Rows>::new();
            for row in rows {
                groups
                    .entry(display(&get(&row, field.unwrap_or_default())))
                    .or_default()
                    .push(row);
            }
            for (key, rows) in groups {
                let mut result = json!({"Name":key,"Count":rows.len()});
                if !p.has("noelement") {
                    result["Group"] = Value::Array(rows);
                }
                output.push(result);
            }
        }
        "Measure-Object" => {
            let mut m = Map::new();
            m.insert("Count".into(), rows.len().into());
            let values: Vec<_> = rows
                .iter()
                .map(|v| display(&get(v, field.unwrap_or_default())))
                .collect();
            if p.has("line") {
                m.insert(
                    "Lines".into(),
                    values
                        .iter()
                        .map(|s| s.lines().count().max(1))
                        .sum::<usize>()
                        .into(),
                );
            }
            if p.has("word") {
                m.insert(
                    "Words".into(),
                    values
                        .iter()
                        .map(|s| s.split_whitespace().count())
                        .sum::<usize>()
                        .into(),
                );
            }
            if p.has("character") {
                m.insert(
                    "Characters".into(),
                    values
                        .iter()
                        .map(|s| s.chars().count())
                        .sum::<usize>()
                        .into(),
                );
            }
            if ["sum", "average", "minimum", "maximum"]
                .iter()
                .any(|s| p.has(s))
            {
                let nums = values
                    .iter()
                    .map(|s| s.parse::<f64>())
                    .collect::<Result<Vec<_>, _>>()?;
                let sum = nums.iter().sum::<f64>();
                if p.has("sum") {
                    m.insert("Sum".into(), json!(sum));
                }
                if p.has("average") {
                    m.insert("Average".into(), json!(sum / nums.len() as f64));
                }
                if p.has("minimum") {
                    m.insert(
                        "Minimum".into(),
                        json!(nums.iter().copied().reduce(f64::min)),
                    );
                }
                if p.has("maximum") {
                    m.insert(
                        "Maximum".into(),
                        json!(nums.iter().copied().reduce(f64::max)),
                    );
                }
            }
            output.push(Value::Object(m));
        }
        "Format-List" => {
            for v in rows {
                let v = select(v, field);
                if let Some(obj) = v.as_object() {
                    output.extend(
                        obj.iter()
                            .map(|(k, v)| Value::String(format!("{k} : {}", display(v)))),
                    );
                } else {
                    output.push(v);
                }
            }
        }
        "Format-Table" | "Out-String" => {
            ensure!(
                p.number("width")?.unwrap_or(1) > 0,
                "expected a positive width"
            );
            let rows: Rows = rows.into_iter().map(|v| select(v, field)).collect();
            let text = render(&rows);
            if p.has("stream") {
                output.extend(text.lines().map(|s| Value::String(s.into())));
            } else if !rows.is_empty() {
                output.push(Value::String(text));
            }
        }
        _ => bail!("unknown object operation"),
    }
    Ok(output)
}
