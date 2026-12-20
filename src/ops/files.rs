use crate::{Report, archive_limits as limits, cli::Cli};
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use sha2::{Digest, Sha256, Sha512};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Args)]
pub struct Hash {
    #[arg(required = true)]
    files: Vec<PathBuf>,
    #[arg(long,short='a',default_value="sha256",value_parser=["sha256","sha512"],ignore_case=true)]
    algorithm: String,
}

pub(crate) fn digest(mut input: impl Read, wide: bool) -> Result<String> {
    let mut buf = [0u8; 65536];
    let mut a = Sha256::new();
    let mut b = Sha512::new();
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if wide {
            b.update(&buf[..n]);
        } else {
            a.update(&buf[..n]);
        }
    }
    let bytes = if wide {
        b.finalize().to_vec()
    } else {
        a.finalize().to_vec()
    };
    Ok(bytes.iter().map(|v| format!("{v:02x}")).collect())
}

impl Hash {
    pub fn run(&self) -> Result<Report> {
        let mut text = String::new();
        let mut piped = false;
        for p in &self.files {
            let wide = self.algorithm.eq_ignore_ascii_case("sha512");
            let hex = if p == Path::new("-") {
                ensure!(!piped, "stdin may only be used once");
                piped = true;
                digest(io::stdin().lock(), wide)?
            } else {
                digest(
                    File::open(p).with_context(|| p.display().to_string())?,
                    wide,
                )?
            };
            text.push_str(&format!("{hex}  {}\n", p.display()));
        }
        text.pop();
        Ok(Report::ok(text))
    }
}

#[derive(Args)]
pub struct Append {
    file: PathBuf,
    #[arg(allow_hyphen_values = true)]
    lines: Vec<String>,
    #[arg(long, help = "Omit the last newline when appending arguments")]
    no_newline: bool,
}
impl Append {
    pub fn run(&self) -> Result<Report> {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)?;
        if self.lines.is_empty() {
            io::copy(&mut io::stdin().lock(), &mut file)?;
        } else {
            let mut data = self.lines.join("\n");
            if !self.no_newline {
                data.push('\n');
            }
            file.write_all(data.as_bytes())?;
        }
        Ok(Report::ok(""))
    }
}

#[derive(Args)]
pub struct Compare {
    left: PathBuf,
    right: PathBuf,
    #[arg(long, short = 'i')]
    ignore_case: bool,
    #[arg(long)]
    trim: bool,
}
impl Compare {
    pub fn run(&self) -> Result<Report> {
        let mut lines = BTreeMap::<String, i64>::new();
        for (path, delta) in [(&self.left, -1), (&self.right, 1)] {
            for line in
                BufReader::new(File::open(path).with_context(|| path.display().to_string())?)
                    .lines()
            {
                let mut s = line?;
                if self.trim {
                    s = s.trim().to_owned()
                }
                if self.ignore_case {
                    s = s.to_lowercase()
                }
                *lines.entry(s).or_default() += delta;
            }
        }
        let mut result = String::new();
        for (line, n) in lines {
            if n == 0 {
                continue;
            }
            result.push(if n < 0 { '-' } else { '+' });
            if n.abs() > 1 {
                result.push_str(&format!("{}×", n.abs()))
            }
            result.push(' ');
            result.push_str(&line);
            result.push('\n');
        }
        if result.is_empty() {
            result.push_str("identical")
        } else {
            result.pop();
        }
        Ok(Report::ok(result))
    }
}

#[derive(Args, Default)]
pub struct Archive {
    file: PathBuf,
    #[arg(long, short = 'g', help = "Only include paths matching this glob")]
    glob: Option<String>,
    #[arg(
        long,
        help = "Print counts and total uncompressed bytes only",
        conflicts_with = "extract"
    )]
    summary: bool,
    #[arg(
        long,
        help = "Extract into a new directory (10,000 entries, 512 MiB expanded)"
    )]
    extract: Option<PathBuf>,
    #[arg(long,help="Create a new archive from a directory",conflicts_with_all=["extract","glob","summary"])]
    create: Option<PathBuf>,
}

enum Kind {
    Zip,
    Tar,
    Gzip,
}

trait ZipSource: Read + io::Seek {}
impl<T: Read + io::Seek> ZipSource for T {}

fn zip_source(file: File) -> io::Result<Box<dyn ZipSource>> {
    const LIMIT: u64 = 256 * 1024;
    let size = file.metadata()?.len();
    if size > LIMIT {
        return Ok(Box::new(BufReader::with_capacity(65536, file)));
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::Error::other("ZIP grew during read"));
    }
    Ok(Box::new(io::Cursor::new(bytes)))
}

impl Archive {
    pub(crate) fn parse(args: Vec<std::ffi::OsString>) -> Option<Self> {
        if let [file] = args.as_slice()
            && !file.is_empty()
            && !file.as_encoded_bytes().starts_with(b"-")
        {
            return Some(Self {
                file: file.into(),
                ..Self::default()
            });
        }
        crate::cli::parse_args(args)
    }

    pub fn run(&self, cli: &Cli) -> Result<Report> {
        let name = self.file.to_string_lossy().to_ascii_lowercase();
        let kind = if name.ends_with(".zip") || name.ends_with(".jar") {
            Kind::Zip
        } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            Kind::Gzip
        } else if name.ends_with(".tar") {
            Kind::Tar
        } else {
            bail!("expected .zip, .jar, .tar, .tgz or .tar.gz")
        };
        if let Some(source) = &self.create {
            return self.pack(source, kind);
        }
        let file = File::open(&self.file)?;
        let matcher = self
            .glob
            .as_ref()
            .map(|g| globset::Glob::new(g).map(|g| g.compile_matcher()))
            .transpose()?;
        let mut total = 0u64;
        let mut count = 0usize;
        let mut text = String::new();
        let stage = if let Some(dest) = &self.extract {
            ensure!(!dest.try_exists()?, "destination already exists");
            Some(tempfile::tempdir_in(parent(dest))?)
        } else {
            None
        };
        let mut left = limits::DISK;
        let mut visit = |path: &Path, size: u64, dir: bool, reader: &mut dyn Read| -> Result<()> {
            if matcher.as_ref().is_some_and(|m| !m.is_match(path)) {
                return Ok(());
            }
            if let Some(stage) = &stage {
                limits::charge(&mut left, size)?;
                ensure!(
                    path.components().all(|c| matches!(
                        c,
                        std::path::Component::Normal(_) | std::path::Component::CurDir
                    )) && !path.to_string_lossy().contains(':'),
                    "unsafe archive entry"
                );
                let out = stage.path().join(path);
                if dir {
                    std::fs::create_dir_all(out)?;
                } else {
                    std::fs::create_dir_all(parent(&out))?;
                    let mut dst = File::create_new(out)?;
                    limits::copy(reader, &mut dst, size)?;
                }
            }
            if !dir {
                total = total.checked_add(size).context("archive size overflow")?;
                count += 1;
            }
            if !self.summary && stage.is_none() {
                ensure!(
                    text.len() + path.to_string_lossy().len() < limits::NAMES,
                    "archive names exceed 16 MiB"
                );
                text.push_str(&format!("{}\n", path.display()));
            }
            Ok(())
        };
        match kind {
            Kind::Zip => {
                let mut zip = limits::zip(zip_source(file)?)?;
                if stage.is_none() && cli.raw && !self.summary && matcher.is_none() {
                    let mut names = String::new();
                    for name in zip.file_names() {
                        names.push_str(&name?);
                        names.push('\n');
                    }
                    names.pop();
                    return Ok(Report::ok(names));
                }
                for i in 0..zip.len() {
                    let mut e = if stage.is_some() {
                        zip.by_index(i)?
                    } else {
                        zip.by_index_raw(i)?
                    };
                    let path = PathBuf::from(e.name()?.as_ref());
                    if stage.is_some() {
                        ensure!(
                            !e.is_symlink() && e.enclosed_name().is_some(),
                            "unsafe ZIP entry"
                        )
                    }
                    visit(&path, e.size(), e.is_dir(), &mut e)?;
                }
            }
            _ => {
                let r: Box<dyn Read> = if matches!(kind, Kind::Gzip) {
                    Box::new(flate2::read::GzDecoder::new(file))
                } else {
                    Box::new(file)
                };
                let mut bounded = r.take(limits::DISK + limits::NAMES as u64 + 1);
                for (index, entry) in tar::Archive::new(&mut bounded).entries()?.enumerate() {
                    ensure!(
                        index < limits::ENTRIES,
                        "archive exceeds {} entries",
                        limits::ENTRIES
                    );
                    let mut e = entry?;
                    let ty = e.header().entry_type();
                    if stage.is_some() {
                        ensure!(
                            ty.is_file() || ty.is_dir(),
                            "cannot extract links or special files"
                        )
                    }
                    let path = e.path()?.into_owned();
                    visit(&path, e.size(), ty.is_dir(), &mut e)?;
                }
                ensure!(bounded.limit() > 0, "expanded TAR exceeds byte limit");
            }
        }
        if let (Some(stage), Some(dest)) = (stage, &self.extract) {
            std::fs::rename(stage.path(), dest)?;
        }
        if self.summary || self.extract.is_some() || !cli.raw {
            let unit = if count == 1 { "file" } else { "files" };
            text.insert_str(0, &format!("{count} {unit} · {total} bytes\n"));
        }
        text.pop();
        Ok(Report::ok(text))
    }
    fn pack(&self, source: &Path, kind: Kind) -> Result<Report> {
        ensure!(source.is_dir(), "expected input directory");
        ensure!(!self.file.try_exists()?, "archive already exists");
        let dir = parent(&self.file);
        ensure!(
            !dir.canonicalize()?.starts_with(source.canonicalize()?),
            "create the archive outside the input directory"
        );
        let mut out = tempfile::NamedTempFile::new_in(dir)?;
        let mut entries = vec![];
        for e in ignore::WalkBuilder::new(source)
            .standard_filters(false)
            .build()
        {
            let e = e?;
            if e.depth() == 0 {
                continue;
            }
            let ty = e.file_type().context("unknown file type")?;
            ensure!(
                ty.is_dir() || ty.is_file(),
                "cannot pack links or special files"
            );
            entries.push((e.path().strip_prefix(source)?.to_owned(), ty.is_dir()));
        }
        entries.sort();
        match kind {
            Kind::Zip => {
                let mut w = zip::ZipWriter::new(&mut out);
                for (p, dir) in &entries {
                    let name = p.to_str().context("invalid UTF-8 path")?.replace('\\', "/");
                    let options = zip::write::SimpleFileOptions::default();
                    if *dir {
                        w.add_directory(name, options)?;
                    } else {
                        w.start_file(name, options)?;
                        io::copy(&mut File::open(source.join(p))?, &mut w)?;
                    }
                }
                w.finish()?;
            }
            _ => {
                let write = |sink: &mut dyn Write| -> Result<()> {
                    let mut tar = tar::Builder::new(sink);
                    for (p, _) in &entries {
                        tar.append_path_with_name(source.join(p), p)?;
                    }
                    tar.finish()?;
                    Ok(())
                };
                if matches!(kind, Kind::Gzip) {
                    let mut encoder =
                        flate2::write::GzEncoder::new(&mut out, flate2::Compression::fast());
                    write(&mut encoder)?;
                    encoder.finish()?;
                } else {
                    write(&mut out)?;
                }
            }
        }
        out.persist_noclobber(&self.file)?;
        Ok(Report::ok(format!(
            "{} entries · {}",
            entries.len(),
            self.file.display()
        )))
    }
}
fn parent(p: &Path) -> &Path {
    p.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
