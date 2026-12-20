use anyhow::{Context, Result, ensure};
use grep_regex::RegexMatcher;
use grep_searcher::{Searcher, Sink};
use std::{
    fs,
    io::{self, Read},
    path::Path,
};
pub trait DocumentSearch {
    fn scan_file<S: Sink<Error = io::Error>>(
        &mut self,
        documents: bool,
        re: &RegexMatcher,
        p: &Path,
        sink: S,
    ) -> Result<()>;
}
impl DocumentSearch for Searcher {
    fn scan_file<S: Sink<Error = io::Error>>(
        &mut self,
        documents: bool,
        re: &RegexMatcher,
        p: &Path,
        sink: S,
    ) -> Result<()> {
        if documents {
            let ext = p
                .extension()
                .and_then(|v| v.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(ext.as_str(), "pdf" | "zip" | "docx" | "pptx" | "xlsx") {
                ensure!(
                    p.metadata()?.len() <= 64 * 1024 * 1024,
                    "document exceeds 64 MiB"
                );
                let text = if ext == "pdf" {
                    std::panic::catch_unwind(|| {
                        let document = lopdf::Document::load(p)?;
                        let pages = document.get_pages().into_keys().collect::<Vec<_>>();
                        document.extract_text_with_limit(&pages, 64 * 1024 * 1024)
                    })
                    .map_err(|_| anyhow::anyhow!("PDF extraction failed"))??
                } else {
                    unpack(p, &ext)?
                };
                self.search_slice(re, text.as_bytes(), sink)?;
                return Ok(());
            }
        }
        self.search_path(re, p, sink)?;
        Ok(())
    }
}
fn unpack(p: &Path, ext: &str) -> Result<String> {
    let mut archive = crate::archive_limits::zip(fs::File::open(p)?)?;
    let mut remaining = 32 * 1024 * 1024u64;
    let mut out = String::new();
    for i in 0..archive.len() {
        let f = archive.by_index(i)?;
        let name = f.name()?.into_owned();
        if f.is_dir()
            || !match ext {
                "docx" => {
                    name == "word/document.xml"
                        || name.starts_with("word/header")
                        || name.starts_with("word/footer")
                }
                "pptx" => name.starts_with("ppt/slides/slide") && name.ends_with(".xml"),
                "xlsx" => {
                    name == "xl/sharedStrings.xml"
                        || name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml")
                }
                _ => true,
            }
        {
            continue;
        }
        ensure!(f.size() <= remaining, "archive exceeds 32 MiB expanded");
        let mut bytes = vec![];
        f.take(remaining + 1).read_to_end(&mut bytes)?;
        remaining = remaining
            .checked_sub(bytes.len() as u64)
            .context("archive exceeds 32 MiB expanded")?;
        if ext == "zip" {
            if bytes.contains(&0) {
                continue;
            }
            if let Ok(s) = std::str::from_utf8(&bytes) {
                for line in s.lines() {
                    ensure!(
                        out.len() + name.len() + line.len() + 3 <= 64 * 1024 * 1024,
                        "archive text exceeds 64 MiB"
                    );
                    out.push_str(&name);
                    out.push_str(": ");
                    out.push_str(line);
                    out.push('\n');
                }
            }
        } else {
            let doc = roxmltree::Document::parse(std::str::from_utf8(&bytes)?)?;
            for node in doc
                .descendants()
                .filter(|n| n.is_element() && matches!(n.tag_name().name(), "p" | "si" | "c"))
            {
                for t in node
                    .descendants()
                    .filter(|n| n.is_element() && matches!(n.tag_name().name(), "t" | "v"))
                {
                    if let Some(text) = t.text() {
                        out.push_str(text)
                    }
                }
                out.push('\n');
                ensure!(out.len() <= 64 * 1024 * 1024, "too much document text");
            }
        }
    }
    Ok(out)
}
