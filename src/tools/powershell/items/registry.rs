use super::{Rows, Value, pattern};
use anyhow::{Context, Result, ensure};
use serde_json::Map;
use windows_registry::{self as registry, Key, Type};

fn decode(value: registry::Value) -> Result<Value> {
    Ok(match value.ty() {
        Type::U32 => u32::try_from(value)?.into(),
        Type::U64 => u64::try_from(value)?.into(),
        Type::String | Type::ExpandString => String::try_from(value)?.into(),
        Type::MultiString => Vec::<String>::try_from(value)?.into(),
        Type::Bytes | Type::Other(_) => value.to_vec().into(),
    })
}

fn properties(root: &Key, path: &str, names: &[&str]) -> Result<Value> {
    let key = root
        .open(path)
        .with_context(|| format!("cannot open registry key {path}"))?;
    let mut object = Map::new();
    if names.is_empty() || names.iter().any(|s| s.contains(['*', '?'])) {
        let filters = names
            .iter()
            .map(|n| pattern(n))
            .collect::<Result<Vec<_>>>()?;
        for (name, value) in key.values()? {
            let name = if name.is_empty() {
                "(default)".into()
            } else {
                name
            };
            if filters.is_empty() || filters.iter().any(|f| f.is_match(&name)) {
                object.insert(name, decode(value)?);
            }
        }
    } else {
        for &name in names {
            let raw = if name.eq_ignore_ascii_case("(default)") {
                ""
            } else {
                name
            };
            let value = key
                .get_value(raw)
                .with_context(|| format!("property {name} not found"))?;
            object.insert(name.into(), decode(value)?);
        }
    }
    if names.is_empty() {
        object.insert(
            "PSChildName".into(),
            path.rsplit('\\').next().unwrap_or_default().into(),
        );
    }
    Ok(Value::Object(object))
}

pub(super) fn read(
    path: &str,
    names: &[&str],
    literal: bool,
    silent: bool,
) -> Result<Option<Rows>> {
    let path = path
        .split_once("::")
        .filter(|(provider, _)| {
            provider
                .rsplit('\\')
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("Registry"))
        })
        .map_or(path, |(_, key)| key);
    let normal = path.replace('/', "\\");
    let (hive, subkey) = normal.split_once('\\').unwrap_or((&normal, ""));
    let root = match hive.trim_end_matches(':').to_ascii_uppercase().as_str() {
        "HKCU" | "HKEY_CURRENT_USER" => registry::CURRENT_USER,
        "HKLM" | "HKEY_LOCAL_MACHINE" => registry::LOCAL_MACHINE,
        "HKCR" | "HKEY_CLASSES_ROOT" => registry::CLASSES_ROOT,
        "HKU" | "HKEY_USERS" => registry::USERS,
        "HKCC" | "HKEY_CURRENT_CONFIG" => registry::CURRENT_CONFIG,
        _ => return Ok(None),
    };
    let subkey = subkey.trim_matches('\\');
    let (parent, leaf) = subkey.rsplit_once('\\').unwrap_or(("", subkey));
    if literal || !leaf.contains(['*', '?']) {
        return Ok(Some(vec![properties(root, subkey, names)?]));
    }
    ensure!(
        !parent.contains(['*', '?']),
        "only the final registry key can contain wildcards"
    );
    let filter = pattern(leaf)?;
    let base = root.open(parent)?;
    let mut children = base
        .keys()?
        .filter(|s| filter.is_match(s))
        .collect::<Vec<_>>();
    children.sort_unstable();
    let mut rows = Rows::new();
    for child in children {
        match properties(&base, &child, names) {
            Ok(item) => rows.push(item),
            Err(_) if silent => {}
            Err(e) => return Err(e),
        }
    }
    Ok(Some(rows))
}
