use super::*;
use crate::refs::offset;
use std::fmt::Write;

pub(super) fn plan(
    root: &Path,
    file: &Path,
    edits: &Value,
    started: std::time::SystemTime,
    locations: bool,
) -> Result<(Vec<Change>, String)> {
    let mut files = BTreeMap::new();
    let mut add = |uri: &str, version: &Value, values: &Value| -> Result<()> {
        let uri = Url::parse(uri)?;
        ensure!(
            uri.scheme() == "file"
                && uri.host_str().is_none()
                && uri.query().is_none()
                && uri.fragment().is_none(),
            "expected a local file URI"
        );
        let path = target(root, &uri.to_file_path().ok().context("invalid file URI")?)?;
        ensure!(
            version.is_null() || (path == file && version == 1),
            "stale or unknown document version"
        );
        ensure!(
            path == file || path.metadata()?.modified()? <= started,
            "file changed during rename: {}",
            name(&path)
        );
        let items = values.as_array().context("invalid workspace edits")?;
        ensure!(
            files.insert(path, items.clone()).is_none(),
            "duplicate document edit"
        );
        Ok(())
    };
    ensure!(
        edits["changeAnnotations"].is_null(),
        "annotated edits require manual review"
    );
    if let Some(changes) = edits.get("changes") {
        ensure!(
            edits.get("documentChanges").is_none(),
            "conflicting edit formats"
        );
        for (uri, values) in changes.as_object().context("invalid workspace changes")? {
            add(uri, &Value::Null, values)?;
        }
    } else {
        for change in edits["documentChanges"]
            .as_array()
            .context("server returned no workspace edits")?
        {
            ensure!(
                change.get("kind").is_none(),
                "file creation, deletion and moves are not supported"
            );
            let doc = &change["textDocument"];
            add(
                doc["uri"].as_str().context("missing document URI")?,
                &doc["version"],
                &change["edits"],
            )?;
        }
    }
    let mut details = String::new();
    let mut changes = vec![];
    let mut total = 0;
    for (path, items) in files {
        let rel = name(path.strip_prefix(root)?);
        let old = read(&path)?;
        total += old.len();
        ensure!(total <= MAX_TOTAL, "rename exceeds 64 MiB");
        let starts = std::iter::once(0)
            .chain(old.match_indices('\n').map(|(i, _)| i + 1))
            .collect::<Vec<_>>();
        let mut spans = Vec::new();
        for item in &items {
            let range = &item["range"];
            let start = offset(&old, &starts, &range["start"])?;
            let end = offset(&old, &starts, &range["end"])?;
            ensure!(
                start <= end && item.get("annotationId").is_none(),
                "invalid or annotated edit"
            );
            let text = item["newText"]
                .as_str()
                .context("expected replacement text")?;
            spans.push((start, end, text));
        }
        spans.sort_by_key(|s| s.0);
        let mut new = String::new();
        let mut prev = 0;
        for (start, end, text) in spans {
            ensure!(start >= prev, "overlapping edits in {rel}");
            new.push_str(&old[prev..start]);
            new.push_str(text);
            let line = starts.partition_point(|&s| s <= start);
            if locations {
                let col = old[starts[line - 1]..start].encode_utf16().count() + 1;
                writeln!(details, "{rel}:{line}:{col} {}", text.escape_debug())?;
            } else {
                writeln!(
                    details,
                    "{rel}:{line} - {} + {}",
                    snippet(&old[start..end]),
                    snippet(text)
                )?;
            }
            prev = end;
        }
        new.push_str(&old[prev..]);
        if old != new {
            changes.push(Change { path, old, new });
        }
    }
    Ok((changes, details))
}
