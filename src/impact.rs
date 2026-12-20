use crate::{
    Report,
    cli::{Action, Cli, Mode, Query},
    storage, workflow,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, env, fs, path::Path, time::Duration};

pub(crate) const MIN_RUNS: u64 = 3;

#[derive(Default, Deserialize, Serialize)]
struct Totals {
    runs: u64,
    micros: u64,
    bytes: u64,
}

impl Totals {
    fn merge(&mut self, other: Self) {
        self.runs = self.runs.saturating_add(other.runs);
        self.micros = self.micros.saturating_add(other.micros);
        self.bytes = self.bytes.saturating_add(other.bytes);
    }

    fn add(&mut self, bytes: u64, elapsed: Duration) {
        self.runs = self.runs.saturating_add(1);
        self.micros = self.micros.saturating_add(elapsed.as_micros() as u64);
        self.bytes = self.bytes.saturating_add(bytes);
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Timing {
    runs: u64,
    before_us: u64,
    after_us: u64,
}

impl Timing {
    fn add(&mut self, before: Duration, after: Duration) {
        self.runs = self.runs.saturating_add(1);
        self.before_us = self.before_us.saturating_add(before.as_micros() as u64);
        self.after_us = self.after_us.saturating_add(after.as_micros() as u64);
    }

    fn include(&mut self, sample: &Samples) {
        let t = &sample.timing;
        if t.runs == 0
            || t.runs > sample.normal.runs
            || t.before_us == 0
            || t.before_us > t.after_us
            || t.after_us > sample.normal.micros
            || (t.runs == sample.normal.runs && t.after_us != sample.normal.micros)
        {
            return;
        }
        self.runs = self.runs.saturating_add(t.runs);
        self.before_us = self.before_us.saturating_add(t.before_us);
        self.after_us = self.after_us.saturating_add(t.after_us);
    }

    fn summary(&self) -> Option<OutputTime> {
        if self.runs < MIN_RUNS || self.before_us == 0 {
            return None;
        }
        let added_us = self.after_us.checked_sub(self.before_us)? as f64;
        let divisor = self.runs as f64 * 1000.;
        Some(OutputTime {
            runs: self.runs,
            before_ms: self.before_us as f64 / divisor,
            after_ms: self.after_us as f64 / divisor,
            added_ms: added_us / divisor,
            overhead_percent: added_us * 100. / self.before_us as f64,
        })
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Samples {
    normal: Totals,
    raw: Totals,
    compared: u64,
    input: u64,
    #[serde(default)]
    timing: Timing,
}

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Profile {
    paused: bool,
    samples: BTreeMap<String, Samples>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct OutputTime {
    pub runs: u64,
    pub before_ms: f64,
    pub after_ms: f64,
    pub added_ms: f64,
    pub overhead_percent: f64,
}

#[derive(Default)]
pub(crate) struct Summary {
    pub runs: u64,
    pub tokens: Option<i64>,
    pub saved_tokens: Option<i128>,
    pub output_time: Option<OutputTime>,
    pub avg_tokens: u64,
}

fn switch(op: &str) -> Option<&'static str> {
    Some(match op {
        "status" => "status",
        "diff" => "diff",
        "find" | "files" => "search",
        "read" | "slice" => "read",
        "logs" | "compact" => "logs",
        "map" | "locate" | "def" | "refs" => "navigation",
        "check" => "check",
        "test" => "test",
        _ => return None,
    })
}

fn read_profile(dir: &Path) -> Result<Profile> {
    let path = dir.join("switch-impact.json");
    match fs::metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() <= 128 * 1024 => {
            Ok(serde_json::from_slice(&fs::read(path)?)?)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Profile::default()),
        _ => anyhow::bail!("invalid switch profile"),
    }
}

pub(crate) fn preference() -> Result<Option<bool>> {
    let path = storage::base_dir()?.join("personal-estimates.json");
    match fs::read(path) {
        Ok(data) => Ok(Some(serde_json::from_slice(&data)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn enabled() -> Result<bool> {
    Ok(preference()?.unwrap_or(false))
}

pub(crate) fn set_enabled(on: bool) -> Result<()> {
    storage::put_json(
        &storage::base_dir()?.join("personal-estimates.json"),
        &on,
        true,
    )
}

pub(crate) fn workspace_enabled() -> Result<bool> {
    Ok(!read_profile(&storage::dir()?)?.paused)
}

fn update(change: impl FnOnce(&mut Profile) -> bool) -> Result<()> {
    let dir = storage::dir()?;
    storage::create(&dir)?;
    let lock = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("switch-impact.lock"))?;
    lock.lock()?;
    let mut profile = read_profile(&dir)?;
    if change(&mut profile) {
        storage::put_json(&dir.join("switch-impact.json"), &profile, true)?;
    }
    Ok(())
}

pub(crate) fn control(mode: Mode) -> Result<()> {
    update(|profile| {
        match mode {
            Mode::On => profile.paused = false,
            Mode::Off => profile.paused = true,
            Mode::Reset => profile.samples.clear(),
        }
        true
    })
}

pub(crate) fn record(
    cli: &Cli,
    report: &Report,
    before_render: usize,
    returned: usize,
    before_output: Duration,
    elapsed: Duration,
) {
    let op = report.route.unwrap_or_else(|| cli.action.name());
    if switch(op).is_none()
        || cli.no_store
        || cli.json
        || cli.inside_task
        || report.cancelled
        || report.capture.incomplete
        || matches!(report.capture.state, "timeout" | "cancelled")
        || (report.code != 0
            && report.capture.state != "failed"
            && !(op == "check" && report.code == 2))
        || (report.passthrough && !cli.raw)
        || !enabled().unwrap_or(false)
    {
        return;
    }
    let input = match &cli.action {
        Action::Query(Query::Read { file, .. }) | Action::Slice { file, .. } => fs::metadata(file)
            .ok()
            .filter(|m| m.is_file())
            .map_or(0, |m| m.len()),
        _ if report.captured > 0 => report.captured,
        _ => before_render as u64,
    };
    let bytes = if report.passthrough {
        input
    } else {
        returned as u64
    };
    if bytes == 0 && input == 0 {
        return;
    }
    let agent = if [
        "CLAUDECODE",
        "CLAUDE_CODE_ENTRYPOINT",
        "CLAUDE_CODE_SESSION_ID",
    ]
    .iter()
    .any(|key| env::var_os(key).is_some())
    {
        Some("claude")
    } else if ["CODEX_THREAD_ID", "CODEX_SESSION_ID", "CODEX_TOOL_CALL_ID"]
        .iter()
        .any(|key| env::var_os(key).is_some())
    {
        Some("codex")
    } else {
        None
    };
    let launcher = match &cli.action {
        Action::Route(opts) => match opts.argv.first().and_then(|s| s.to_str()) {
            Some("rtk") if op == "status" => Some("rtk"),
            Some("brief-log") if op == "compact" => Some("brief-log"),
            _ => None,
        },
        _ => None,
    };
    let _ = update(|profile| {
        if profile.paused {
            return false;
        }
        for key in std::iter::once(op.to_owned()).chain(
            agent
                .into_iter()
                .chain(launcher)
                .map(|channel| format!("{channel}/{op}")),
        ) {
            let s = profile.samples.entry(key).or_default();
            if cli.raw {
                s.raw.add(bytes, elapsed);
            } else {
                s.normal.add(bytes, elapsed);
                s.timing.add(before_output, elapsed);
                if input > 0 {
                    s.compared = s.compared.saturating_add(1);
                    s.input = s.input.saturating_add(input);
                }
            }
        }
        true
    });
}

impl Profile {
    pub fn status(&self) -> &'static str {
        if self.paused || env::var_os("YE_NO_STORE").is_some_and(|v| v == "1") {
            "paused"
        } else {
            "local"
        }
    }

    pub fn load() -> Self {
        if env::var_os("YE_NO_STORE").is_some_and(|v| v == "1") || !enabled().unwrap_or(false) {
            return Self {
                paused: true,
                ..Self::default()
            };
        }
        storage::dir()
            .and_then(|dir| read_profile(&dir))
            .unwrap_or_default()
    }

    pub fn global() -> Self {
        let current = Self::load();
        if current.status() == "paused" {
            return current;
        }
        storage::replay_root()
            .and_then(|base| storage::workspaces(&base))
            .map(Self::aggregate)
            .unwrap_or(current)
    }

    fn aggregate(dirs: Vec<std::path::PathBuf>) -> Self {
        let mut profile = Self::default();
        for dir in dirs {
            let Ok(source) = read_profile(&dir) else {
                continue;
            };
            if source.paused {
                continue;
            }
            for (key, sample) in source.samples {
                let total = profile.samples.entry(key).or_default();
                total.timing.include(&sample);
                total.normal.merge(sample.normal);
                total.raw.merge(sample.raw);
                total.compared = total.compared.saturating_add(sample.compared);
                total.input = total.input.saturating_add(sample.input);
            }
        }
        profile
    }

    pub fn summary(&self, name: &str) -> Summary {
        let mut summary = Summary::default();
        if self.paused || self.samples.is_empty() {
            return summary;
        }
        let Ok(members) = workflow::members(name) else {
            return summary;
        };
        let mut bytes = 0.;
        let mut baseline_bytes = 0.;
        let mut complete_bytes = true;
        let mut paired = Timing::default();
        for (key, s) in &self.samples {
            let part = match key.split_once('/') {
                Some(_) if name == "all" => continue,
                Some((channel, _)) => channel,
                None => match switch(key) {
                    Some(part) => part,
                    None => continue,
                },
            };
            if !members.contains(&part) || s.normal.runs == 0 {
                continue;
            }
            summary.runs = summary.runs.saturating_add(s.normal.runs);
            bytes += s.normal.bytes as f64;
            paired.include(s);
            if s.compared == s.normal.runs {
                baseline_bytes += s.input as f64;
            } else if s.raw.runs >= MIN_RUNS {
                let weight = s.normal.runs as f64 / s.raw.runs as f64;
                baseline_bytes += weight * s.raw.bytes as f64;
            } else {
                complete_bytes = false;
            }
        }
        if summary.runs >= MIN_RUNS {
            let bytes_per_token = storage::BYTES_PER_TOKEN as f64;
            summary.avg_tokens = (bytes / summary.runs as f64 / bytes_per_token).round() as u64;
            if complete_bytes && baseline_bytes > 0. {
                summary.tokens =
                    Some(((bytes - baseline_bytes) * 100. / baseline_bytes).round() as i64);
                summary.saved_tokens = Some(((baseline_bytes - bytes) / bytes_per_token) as i128);
            }
            summary.output_time = paired.summary();
        }
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_switch_runs() {
        let root = tempfile::tempdir().unwrap();
        for (id, runs, paused) in [(1, 1, false), (2, 2, false), (3, 5, true)] {
            let dir = root.path().join(format!("{id:016x}"));
            fs::create_dir(&dir).unwrap();
            let profile = Profile {
                paused,
                samples: BTreeMap::from([("diff".into(), sample(runs))]),
            };
            fs::write(
                dir.join("switch-impact.json"),
                serde_json::to_vec(&profile).unwrap(),
            )
            .unwrap();
        }
        let profile = Profile::aggregate(storage::workspaces(root.path()).unwrap());
        assert_eq!(profile.summary("diff").runs, MIN_RUNS);
        assert_eq!(profile.summary("read").runs, 0);
    }

    fn sample(runs: u64) -> Samples {
        Samples {
            normal: Totals {
                runs,
                bytes: runs * 40,
                micros: runs * 1500,
            },
            compared: runs,
            input: runs * 160,
            ..Default::default()
        }
    }

    #[test]
    fn thresholds_are_independent_and_allow_increases() {
        let mut p = Profile::default();
        p.samples.insert("compact".into(), sample(2));
        assert_eq!(p.summary("logs").tokens, None);
        assert_eq!(p.summary("logs").saved_tokens, None);
        p.samples.insert("compact".into(), sample(3));
        let s = p.summary("logs");
        assert_eq!(s.saved_tokens, Some(90));
        assert_eq!(
            (s.tokens, s.output_time, s.avg_tokens),
            (Some(-75), None, 10)
        );
        p.samples.get_mut("compact").unwrap().raw = Totals {
            runs: 3,
            bytes: 480,
            micros: 3000,
        };
        assert_eq!(p.summary("logs").output_time, None);
        p.samples.get_mut("compact").unwrap().normal.bytes = 600;
        let expanded = p.summary("logs");
        assert_eq!(
            (expanded.tokens, expanded.saved_tokens),
            (Some(25), Some(-30))
        );
        p.paused = true;
        assert_eq!(p.summary("logs").runs, 0);
    }

    #[test]
    fn timings_use_only_matched_runs_even_with_old_file_samples_and_unrelated_raw_runs() {
        let profile: Profile = serde_json::from_value(serde_json::json!({
            "paused": false,
            "samples": {"compact": {
                "normal": {"runs":21, "micros":568165, "bytes":13199},
                "raw": {"runs":4, "micros":9730, "bytes":40000},
                "input":169226, "compared":21,
                "timing":{"runs":21, "before_us":510932, "after_us":568165},
                "raw_read":{"runs":4, "before_us":9730, "after_us":124816}
            }}
        }))
        .unwrap();
        let summary = profile.summary("logs");
        assert_eq!(
            (summary.tokens, summary.saved_tokens),
            (Some(-92), Some(39006))
        );
        let time = summary.output_time.unwrap();
        assert_eq!(time.runs, 21);
        assert_eq!(time.before_ms, 510932. / 21000.);
        assert_eq!(time.after_ms, 568165. / 21000.);
        assert_eq!(time.added_ms, 57233. / 21000.);
        assert_eq!(time.overhead_percent, 57233. * 100. / 510932.);
    }

    #[test]
    fn incomplete_or_invalid_timings_never_become_comparisons() {
        let mut p = Profile::default();
        for (runs, before_us, after_us) in [
            (2, 2000, 3000),
            (3, 0, 4500),
            (3, 4800, 4500),
            (3, 3000, 4400),
            (4, 3000, 4500),
        ] {
            let mut s = sample(3);
            s.timing = Timing {
                runs,
                before_us,
                after_us,
            };
            p.samples.insert("read".into(), s);
            assert_eq!(p.summary("read").output_time, None);
            assert_eq!(p.summary("read").tokens, Some(-75));
        }
    }

    #[test]
    fn group_timings_use_the_same_runs_for_both_totals_and_the_divisor() {
        let mut p = Profile::default();
        for (key, runs, before) in [("compact", 3, 1000), ("read", 6, 1250)] {
            let mut s = sample(runs);
            for _ in 0..runs {
                s.timing
                    .add(Duration::from_micros(before), Duration::from_micros(1500));
            }
            p.samples.insert(key.into(), s);
        }
        p.samples.insert("map".into(), sample(50));
        let summary = p.summary("all");
        let time = summary.output_time.unwrap();
        assert_eq!((summary.runs, time.runs), (59, 9));
        assert_eq!(time.added_ms, 3000. / 9000.);
        assert_eq!(time.overhead_percent, 3000. * 100. / 10500.);
    }

    #[test]
    fn groups_weight_baselines_by_usage_and_count_each_command_once() {
        let mut p = Profile::default();
        for key in ["read", "codex/read"] {
            p.samples.insert(key.into(), sample(3));
        }
        let mut search = sample(6);
        search.compared = 0;
        search.raw = Totals {
            runs: 3,
            bytes: 120,
            micros: 9000,
        };
        p.samples.insert("find".into(), search);
        assert_eq!(p.summary("search").output_time, None);
        assert_eq!(p.summary("search").saved_tokens, Some(0));
        assert_eq!(p.summary("agents").runs, 3);
        assert_eq!(p.summary("all").runs, 9);
        assert_eq!(p.summary("files").tokens, Some(-50));
        assert_eq!(p.summary("all").saved_tokens, Some(90));
        assert_eq!(p.summary("all").output_time, None);
        assert_eq!(p.summary("shell").runs, 0);
    }
}
