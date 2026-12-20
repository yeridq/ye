use super::{Check, Source, config_path, is_source};
use crate::query;
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Display,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tsrs_ast::{Diagnostic, SourceFile, SourceFileParseOptions};
use tsrs_compiler::{CompilerHost, Program, ProgramOptions};
use tsrs_contentmapper as mapper;
use tsrs_core::{CompilerOptions, P, Tristate, arena::Region, tspath};
use tsrs_tsoptions::{ParseConfigHost, ParsedCommandLine};
use tsrs_vfs::{FS, bundled, osvfs};

struct ConfigHost {
    cwd: String,
    fs: Arc<dyn FS>,
}

impl ParseConfigHost for ConfigHost {
    fn get_current_directory(&self) -> &str {
        &self.cwd
    }
    fn fs(&self) -> &dyn FS {
        self.fs.as_ref()
    }
    fn is_content_mapper_package_allowed(&self, _: &str) -> bool {
        false
    }
}

pub(super) struct Inputs {
    config: P<ParsedCommandLine>,
    host: ConfigHost,
    _region: Region,
}

impl Inputs {
    pub fn new(opts: &Check) -> Result<Self> {
        let region = Region::new_scratch(65536);
        let _guard = region.enter();
        let cwd = query::name(&std::env::current_dir()?);
        let host = ConfigHost {
            cwd,
            fs: Arc::new(bundled::wrap_fs(osvfs::fs())),
        };
        let options = CompilerOptions {
            no_emit: Tristate::True,
            no_check: Tristate::False,
            skip_lib_check: if opts.skip_lib_check {
                Tristate::True
            } else {
                Tristate::Unknown
            },
            strict: if opts.strict {
                Tristate::True
            } else {
                Tristate::Unknown
            },
            checkers: Some(4),
            ..Default::default()
        };
        let file = config_path(opts.project.as_deref());
        ensure!(
            opts.files.is_empty() || opts.project.is_none(),
            "cannot combine --project and source files"
        );
        let config = if opts.files.is_empty() && (opts.project.is_some() || file.is_file()) {
            let (config, errors) = tsrs_tsoptions::get_parsed_command_line_of_config_file(
                &query::name(&file),
                Some(&options),
                None,
                &host,
                None,
            );
            if let Some(d) = errors.first() {
                bail!("{}", diagnostic(*d, &host.cwd).1)
            }
            config.context("invalid tsconfig")?
        } else {
            let files = if opts.files.is_empty() {
                query::discover(Path::new("."))?
                    .into_iter()
                    .filter(|p| is_source(p))
                    .collect()
            } else {
                opts.files.clone()
            };
            ensure!(
                files.iter().all(|path| is_source(path)),
                "expected .ts or .tsx inputs"
            );
            let paths = files
                .iter()
                .map(|f| tspath::get_normalized_absolute_path(&query::name(f), &host.cwd))
                .collect();
            tsrs_tsoptions::new_parsed_command_line(
                P::new(options),
                paths,
                Vec::new(),
                tspath::ComparePathsOptions {
                    current_directory: host.cwd.clone(),
                    use_case_sensitive_file_names: host.fs.use_case_sensitive_file_names(),
                },
            )
        };
        if let Some(d) = config.errors.first() {
            bail!("{}", diagnostic(*d, &host.cwd).1)
        }
        ensure!(!config.file_names().is_empty(), "no TypeScript files");
        Ok(Self {
            config: P::new(config),
            host,
            _region: region,
        })
    }

    pub fn files(&self) -> Vec<PathBuf> {
        self.config.file_names().iter().map(PathBuf::from).collect()
    }
    pub fn extends(&self) -> Vec<String> {
        self.config.extended_source_files()
    }
}

struct Cached {
    file: P<SourceFile>,
    _region: Region,
}

#[derive(Default, Clone)]
pub(super) struct Sources(Arc<Mutex<HashMap<SourceFileParseOptions, Cached>>>);

impl Sources {
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
    pub fn invalidate(&self, changed: &BTreeSet<String>, cwd: &str) {
        self.0
            .lock()
            .unwrap()
            .retain(|opts, _| !changed.contains(&relative(&opts.file_name, cwd)));
    }
}

struct Host {
    inner: Arc<dyn CompilerHost>,
    sources: Sources,
}

impl CompilerHost for Host {
    fn fs(&self) -> &dyn FS {
        self.inner.fs()
    }
    fn default_library_path(&self) -> &str {
        self.inner.default_library_path()
    }
    fn get_current_directory(&self) -> &str {
        self.inner.get_current_directory()
    }
    fn trace(&self, _: &'static tsrs_diagnostics::Message, _: &[&dyn Display]) {}
    fn get_source_file(&self, opts: SourceFileParseOptions) -> Option<P<SourceFile>> {
        if let Some(entry) = self.sources.0.lock().unwrap().get(&opts) {
            return Some(entry.file);
        }
        let region = Region::new_in_large_slabs(16384);
        let file = {
            let _scope = region.enter();
            self.inner.get_source_file(opts.clone())?
        };
        region.trim();
        let mut cache = self.sources.0.lock().unwrap();
        Some(
            cache
                .entry(opts)
                .or_insert(Cached {
                    file,
                    _region: region,
                })
                .file,
        )
    }
    fn get_content_mapped_source_files(
        &self,
        opts: SourceFileParseOptions,
        mapper: &mapper::Mapper,
    ) -> Result<mapper::SourceFiles, mapper::Error> {
        self.inner.get_content_mapped_source_files(opts, mapper)
    }
    fn content_mapper_project(&self) -> Option<Arc<dyn mapper::Project>> {
        None
    }
    fn get_resolved_project_reference(
        &self,
        file: &str,
        path: tspath::Path,
    ) -> Option<P<ParsedCommandLine>> {
        self.inner.get_resolved_project_reference(file, path)
    }
}

struct Build(&'static Program);
impl Drop for Build {
    fn drop(&mut self) {
        unsafe { tsrs_compiler::free_unshared_program(self.0) }
    }
}

fn relative(name: &str, cwd: &str) -> String {
    let f = Path::new(name);
    query::name(f.strip_prefix(cwd).unwrap_or(f))
}

fn diagnostic(d: P<Diagnostic>, cwd: &str) -> (String, String) {
    let file = tsrs_compiler::diagnosticwriter::diagnostic_file(d);
    let name = file
        .as_ref()
        .map(|f| relative(f.file_name(), cwd))
        .or_else(|| d.file().map(|f| relative(f.file_name(), cwd)))
        .unwrap_or_default();
    let mut buf = Vec::new();
    tsrs_compiler::diagnosticwriter::write_flattened_diagnostic_message(&mut buf, d, "\n");
    let location = if name.is_empty() {
        String::new()
    } else if let Some(file) = file
        && let Some(pos) = tsrs_compiler::diagnosticwriter::diagnostic_loc(d).source_pos()
    {
        let (line, column) =
            tsrs_scanner::get_ecma_line_and_utf16_character_of_position(&file, pos);
        format!("{name}:{}:{} ", line + 1, column + 1)
    } else {
        format!("{name} ")
    };
    (
        name,
        format!("{location}TS{} {}", d.code(), String::from_utf8_lossy(&buf)),
    )
}

pub(super) struct Outcome {
    pub issues: Vec<String>,
    pub dependencies: Vec<String>,
    pub deferred: bool,
}

pub(super) fn check(
    inputs: &Inputs,
    sources: &Sources,
    files: &mut BTreeMap<String, Source>,
    dirty: &BTreeSet<String>,
) -> Result<Outcome> {
    tsrs_compiler::bind_in_file_regions();
    let cwd = &inputs.host.cwd;
    let host = Host {
        inner: tsrs_compiler::new_cached_fs_compiler_host(
            cwd,
            inputs.host.fs.clone(),
            &bundled::lib_path(),
            None,
            None,
            None,
        ),
        sources: sources.clone(),
    };
    let mut options = ProgramOptions::new(inputs.config, Arc::new(host));
    options.regions = Some(Arc::default());
    options.checker_regions = true;
    options.checker_diagnostic_regions = true;
    options.size_load_pool = true;
    let ctx = tsrs_core::Context::default();
    let build =
        Build(tsrs_compiler::new_program(&ctx, options).map_err(|e| anyhow::anyhow!("{e}"))?);
    let program = build.0;
    let mut dependencies = Vec::new();
    let mut selected = Vec::new();
    for &source in program.get_source_files() {
        let file = source.file_name();
        if file.starts_with("bundled:") {
            continue;
        }
        let name = relative(file, cwd);
        if dirty.contains(&name) {
            selected.push(source);
        }
        if let Some(root) = files.get_mut(&name) {
            if dirty.contains(&name) {
                root.imports = source
                    .imports()
                    .iter()
                    .filter(|&&spec| tsrs_ast::is_string_literal_like(spec))
                    .filter_map(|&spec| {
                        program.get_resolved_module_from_module_specifier(source, spec)
                    })
                    .filter(|module| module.is_resolved() && !module.is_external_library_import)
                    .map(|module| relative(module.resolved_file_name, cwd))
                    .collect();
            }
        } else {
            dependencies.push(file.to_owned());
        }
    }
    program.package_json_cache_entries(|path, _| {
        dependencies.push(path.as_str().to_owned());
        true
    });
    let mut issues = Vec::new();
    let mut deferred = false;
    if !dirty.is_empty() {
        let subset = if dirty.len() == files.len() {
            None
        } else {
            ensure!(
                selected.len() == dirty.len(),
                "TypeScript project changed during checking"
            );
            Some(selected.as_slice())
        };
        for name in dirty {
            files.get_mut(name).unwrap().issues.clear();
        }
        let mut incremental = None;
        let diags = tsrs_compiler::get_diagnostics_of_any_program(
            &ctx,
            program,
            subset,
            false,
            &mut |ctx, file| program.get_bind_diagnostics(ctx, file),
            &mut |ctx, file| {
                let Some(file) = file else {
                    return program.get_semantic_diagnostics(ctx, None);
                };
                let by_file = incremental.get_or_insert_with(|| {
                    program.get_semantic_diagnostics_for_incremental(ctx, &selected)
                });
                let mut diagnostics = tsrs_compiler::filter_no_emit_semantic_diagnostics(
                    by_file.remove(&file).unwrap_or_default(),
                    &program.options(),
                );
                diagnostics.extend(program.get_include_processor_diagnostics(file));
                diagnostics
            },
        );
        deferred = !diags.is_empty()
            && (!program.get_syntactic_diagnostics(&ctx, None).is_empty()
                || !program.get_program_diagnostics().is_empty());
        for d in tsrs_compiler::sort_and_deduplicate_diagnostics(&diags) {
            let (name, text) = diagnostic(d, cwd);
            if let Some(file) = files.get_mut(&name) {
                file.issues.push(text);
            } else {
                issues.push(text);
            }
        }
    }
    Ok(Outcome {
        issues,
        dependencies,
        deferred,
    })
}
