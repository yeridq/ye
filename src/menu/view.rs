use super::{Entry, Output, Prompt, UpdateSetting, output::Row};
use crate::impact::{MIN_RUNS, OutputTime, Profile};
use butterfly::art::{self, Cell, Color, EMPTY, Grid, Mode, NIGHT};
use std::{
    f32::consts::{FRAC_PI_2, TAU},
    time::Duration,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const ICON_WIDTH: usize = 12;
const ICON: &[u8; ICON_WIDTH * 6 * 7] = include_bytes!("../../assets/ye-icon.brl");
pub(super) const LOGO_WIDTH: usize = 20 + 2 + ICON_WIDTH;
pub(super) const ROSE: Color = [255, 77, 152];
pub(super) const WHITE: Color = [255, 255, 255];
pub(super) const SOFT: Color = [179, 169, 191];
const MUTED: Color = [134, 128, 154];
const MINT: Color = [112, 224, 186];
const AMBER: Color = [255, 180, 90];
pub(super) const LINE: Color = [67, 56, 79];
const LABELS: [&str; 12] = [
    "status", "find", "read", "test", "diff", "map", "check", "review", "files", "tree", "verify",
    "refs",
];

fn accent(position: f32) -> Color {
    let t = position.clamp(0., 1.);
    std::array::from_fn(|i| (WHITE[i] as f32 * (1. - t) + ROSE[i] as f32 * t).round() as u8)
}

struct Canvas {
    width: usize,
    cells: Vec<Cell>,
    switch_hint: Option<String>,
}

fn change(value: i64, label: &str) -> (String, Color) {
    let (arrow, color) = match value {
        ..0 => ("↓", MINT),
        0 => ("", SOFT),
        _ => ("↑", AMBER),
    };
    (format!("{arrow}{}% {label}", value.abs()), color)
}

fn output_cost(ms: f64) -> (String, Color) {
    if ms == 0. {
        ("0 ms/run".into(), SOFT)
    } else if ms < 0.0001 {
        ("<0.1 µs/run".into(), AMBER)
    } else if ms < 0.01 {
        (format!("+{:.1} µs/run", ms * 1000.), AMBER)
    } else {
        (format!("+{ms:.2} ms/run"), AMBER)
    }
}

fn output_comparison(time: &OutputTime, runs: u64) -> String {
    let count = if time.runs == runs {
        String::new()
    } else {
        format!("{} timed · ", time.runs)
    };
    let percent = if time.overhead_percent > 0. && time.overhead_percent < 0.1 {
        "<0.1%".into()
    } else {
        format!("{:.1}%", time.overhead_percent)
    };
    let (scale, unit) = if time.before_ms < 1. {
        (1000., "µs")
    } else {
        (1., "ms")
    };
    format!(
        "{count}{:.2} → {:.2} {unit} ({percent} output overhead)",
        time.before_ms * scale,
        time.after_ms * scale
    )
}

fn switch_summary(name: &str) -> &'static str {
    match name {
        "all" => "Toggle all Ye integrations",
        "status" => "Summarize Git status",
        "diff" => "Show compact Git patches",
        "search" => "Find files and text with Ye",
        "read" => "Read selected lines from files",
        "logs" => "Highlight errors in long logs",
        "navigation" => "Find definitions and references",
        "check" => "Run quick TypeScript checks",
        "test" => "Summarize test results",
        "codex" => "Route Codex commands through Ye",
        "claude" => "Route Claude commands through Ye",
        "rtk" => "Use Ye for rtk git status",
        "brief-log" => "Run brief-log through Ye",
        "git" => "Summarize Git status and diffs",
        "files" => "Search, read and navigate code",
        "checks" => "Run type checks and summarize tests",
        "agents" => "Enable Codex and Claude hooks",
        "shell" => "Use Ye for rtk and brief-log",
        _ => unreachable!("unknown switch {name}"),
    }
}

fn large_menu(left: usize, right: usize, height: usize) -> bool {
    height >= 20 && right >= left + 22
}

fn switch_rows(
    left: usize,
    right: usize,
    height: usize,
    selected: usize,
) -> impl Iterator<Item = (usize, (usize, &'static str))> {
    let top = if large_menu(left, right, height) {
        7
    } else {
        1
    };
    let first = (selected + 1).saturating_sub(height.saturating_sub(top).max(1));
    (top..height).zip(super::switches().enumerate().skip(first))
}

pub(super) fn switch_at(
    size: (u16, u16),
    selected: usize,
    column: u16,
    row: u16,
) -> Option<(usize, &'static str)> {
    let (left, right, height) = switch_layout(size);
    if !(left..right).contains(&(column as usize)) {
        return None;
    }
    switch_rows(left, right, height, selected)
        .find(|(y, _)| *y == row as usize)
        .map(|(_, switch)| switch)
}

const MIN_SETUP: (u16, u16) = (26, 10);

pub(super) fn setup_fits(size: (u16, u16)) -> bool {
    size.0 >= MIN_SETUP.0 && size.1 >= MIN_SETUP.1
}

fn setup_top(left: usize, right: usize, height: usize) -> usize {
    height.saturating_sub(22) / 2
        + if height >= 22 && right >= left + LOGO_WIDTH {
            7
        } else {
            0
        }
}

fn hook_ready(status: &str) -> bool {
    matches!(status, "trusted" | "installed")
}

fn preset_status(
    preset: crate::workflow::Preset,
    hooks: &[String; 2],
) -> (&'static str, &'static str, Color) {
    use crate::workflow::Preset;
    let status = match preset {
        Preset::Standalone => return ("○ No hooks", "○", MUTED),
        Preset::Codex => &hooks[0],
        Preset::Claude => &hooks[1],
        Preset::Both => {
            return match hooks.iter().filter(|hook| hook_ready(hook)).count() {
                2 => ("● Both ready", "● OK", MINT),
                1 => ("● 1/2 ready", "◐", AMBER),
                _ if hooks.iter().all(|hook| hook == "off") => ("○ Off", "○", MUTED),
                _ => ("● Not ready", "● !", AMBER),
            };
        }
    };
    match status.as_str() {
        "trusted" => ("● Approved", "● OK", MINT),
        "installed" => ("● Installed", "● OK", MINT),
        "off" => ("○ Off", "○", MUTED),
        s if s.starts_with("approval pending") => ("● Not approved", "● !", AMBER),
        s if s.starts_with("disabled") => ("● Disabled", "● !", AMBER),
        s if s.starts_with("disconnected") => ("● Disconnected", "● !", AMBER),
        _ => ("● Check hook", "● ?", AMBER),
    }
}

fn setup_action(top: usize, height: usize, review: bool) -> (usize, &'static str) {
    let label = if review {
        "❯  Approve Ye for Codex"
    } else {
        "❯  Continue to menu"
    };
    ((top + 11).min(height - 4), label)
}

fn setup_program(path: String, width: usize) -> String {
    if path.width() > width {
        let mut used = 1;
        for (i, ch) in path.char_indices().rev() {
            used += ch.width().unwrap_or(0);
            if used > width {
                return format!("…{}", &path[i + ch.len_utf8()..]);
            }
        }
    }
    path
}

pub(super) fn setup_action_at(size: (u16, u16), review: bool, column: u16, row: u16) -> bool {
    if !setup_fits(size) {
        return false;
    }
    let (left, right, _) = layout(size, size.0 >= 88 && !review);
    let height = size.1 as usize;
    let (y, label) = setup_action(setup_top(left, right, height), height, review);
    row as usize == y && (left..left + label.width()).contains(&(column as usize))
}

fn settings_layout(size: (u16, u16)) -> (usize, usize, usize) {
    let (pad, right, height) = layout(size, false);
    let width = size.0 as usize;
    let limit = if width >= pad + 100 && height >= 12 {
        pad + 66
    } else {
        right
    };
    (pad, limit, height)
}

fn mcp_row(height: usize, index: usize) -> usize {
    if height >= 14 {
        6 + index * 2
    } else if height >= 9 {
        3 + index * 2
    } else {
        1 + index
    }
}

fn mcp_button(left: usize, right: usize) -> usize {
    right.min(left + 54).saturating_sub(11).max(left)
}

pub(super) fn mcp_at(size: (u16, u16), column: u16, row: u16) -> Option<(usize, bool)> {
    let (left, right, height) = settings_layout(size);
    let x = column as usize;
    let button = mcp_button(left, right);
    if !(left..right.min(button + 11)).contains(&x) || row as usize >= height {
        return None;
    }
    (0..2)
        .find(|&i| mcp_row(height, i) == row as usize)
        .map(|i| (i, x >= button))
}

enum SettingLine {
    Text(String, Color),
    Toggle(usize, String),
}

fn settings_lines(
    settings: &super::Settings,
    width: usize,
    height: usize,
) -> Vec<(usize, SettingLine)> {
    use SettingLine::{Text, Toggle};
    let mut lines = Vec::new();
    let paragraph = |lines: &mut Vec<SettingLine>, text: &str, color| {
        let mut line = String::new();
        for word in text.split_whitespace() {
            if !line.is_empty() && line.width() + 1 + word.width() > width {
                lines.push(Text(std::mem::take(&mut line), color));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        lines.push(Text(line, color));
    };
    let gap = || Text(String::new(), MUTED);
    let on = settings.enabled[0];
    if matches!(settings.updates, UpdateSetting::ConfirmInstall) {
        lines.push(Text("ye  /  AUTO-UPDATE".into(), ROSE));
        lines.push(gap());
        paragraph(&mut lines, "Install Ye and enable daily updates?", WHITE);
        lines.push(gap());
        paragraph(
            &mut lines,
            r"Install in %LOCALAPPDATA%\ye\bin and add it to your user PATH.",
            SOFT,
        );
        paragraph(
            &mut lines,
            "The installed copy updates when you open the menu, at most once a day.",
            SOFT,
        );
    } else if settings.first_run {
        lines.push(Text("ye  /  SETUP".into(), ROSE));
        lines.push(gap());
        paragraph(&mut lines, "Want estimates based on your commands?", WHITE);
        paragraph(
            &mut lines,
            "Ye estimates token savings and measures the time spent filtering and formatting each command's output.",
            SOFT,
        );
        lines.push(gap());
        lines.push(Toggle(0, "Personalize my estimates".into()));
        paragraph(
            &mut lines,
            if on {
                "Ye will start measuring when you continue."
            } else {
                "Savings stay hidden until you enable estimates in Settings."
            },
            SOFT,
        );
        lines.push(gap());
        paragraph(
            &mut lines,
            "When enabled, Ye stores only project totals on this device.",
            MUTED,
        );
        paragraph(
            &mut lines,
            "No command text or file contents. No extra AI tokens.",
            MUTED,
        );
    } else {
        lines.push(Text("ye  /  SETTINGS".into(), ROSE));
        lines.push(gap());
        lines.push(Text("Token and time estimates".into(), WHITE));
        paragraph(
            &mut lines,
            "Ye measures output size and time spent processing output during each command.",
            SOFT,
        );
        lines.push(gap());
        lines.push(Toggle(0, "Enable personal estimates".into()));
        paragraph(
            &mut lines,
            if on {
                "Turn off to pause measurements in every project."
            } else {
                "Off for all projects. Turn on to use your own measurements."
            },
            SOFT,
        );
        if on {
            lines.push(gap());
            let label = if settings.repository {
                "Measure this repository"
            } else {
                "Measure this folder"
            };
            lines.push(Toggle(1, label.into()));
            let mut path = settings.project_path.as_str();
            while !path.is_empty() {
                let mut cells = 0;
                let mut end = 0;
                let mut boundary = 0;
                for (i, ch) in path.char_indices() {
                    cells += ch.width().unwrap_or(0);
                    if cells > width.saturating_sub(2) && end > 0 {
                        break;
                    }
                    end = i + ch.len_utf8();
                    if matches!(ch, '/' | '\\') {
                        boundary = end;
                    }
                }
                if end < path.len() && boundary > 0 {
                    end = boundary;
                }
                lines.push(Text(format!("  {}", &path[..end]), WHITE));
                path = &path[end..];
            }
            paragraph(
                &mut lines,
                match (settings.enabled[1], settings.repository) {
                    (true, true) => "Turn off to skip only this Git repository and its subfolders.",
                    (true, false) => "Turn off to skip just this folder. Subfolders are separate.",
                    (false, true) => "Ye skips this Git repository and its subfolders.",
                    (false, false) => "Ye skips only this folder. Other folders are unaffected.",
                },
                SOFT,
            );
        }
        lines.push(gap());
        lines.push(Toggle(2, "Save workspace statistics".into()));
        paragraph(
            &mut lines,
            "Keep command counts, runtime and output sizes across sessions.",
            SOFT,
        );
        lines.push(gap());
        lines.push(Toggle(
            super::Settings::AUTO_UPDATE,
            "Auto-update Ye".into(),
        ));
        let description = match &settings.updates {
            UpdateSetting::Current => {
                "Install available updates when you open the menu, once a day."
            }
            UpdateSetting::Portable => {
                "This copy is unmanaged. Press Enter to set up daily updates."
            }
            UpdateSetting::Installed(_) => {
                r"Applies to %LOCALAPPDATA%\ye\bin\ye.exe. Open a new terminal to use it."
            }
            UpdateSetting::Unavailable(reason) => reason,
            UpdateSetting::ConfirmInstall => unreachable!(),
        };
        paragraph(&mut lines, description, SOFT);
    }
    if lines.len() > height {
        lines.retain(|line| !matches!(line, Text(text, _) if text.is_empty()));
    }
    let active = lines
        .iter()
        .position(|l| matches!(l, Toggle(i, _) if *i == settings.selected))
        .unwrap_or(0);
    let skip = if settings.selected != 0 {
        lines.len().saturating_sub(height).min(active)
    } else {
        (active + 2).saturating_sub(height.max(2)).min(active)
    };
    let top = height.saturating_sub(lines.len()) / 2;
    (top..height).zip(lines.into_iter().skip(skip)).collect()
}

pub(super) fn setting_at(
    size: (u16, u16),
    column: u16,
    row: u16,
    settings: &super::Settings,
) -> Option<usize> {
    let (left, right, height) = settings_layout(size);
    if !(left..right).contains(&(column as usize)) || row as usize >= height {
        return None;
    }
    settings_lines(settings, right - left, height)
        .into_iter()
        .find_map(|(y, line)| match line {
            SettingLine::Toggle(i, _) if row as usize == y => Some(i),
            _ => None,
        })
}

impl Canvas {
    fn mcp(&mut self, left: usize, right: usize, height: usize, panel: &super::mcp::Panel) {
        use crate::mcp::install::{CLIENTS, Status};
        let width = right.saturating_sub(left);
        self.text(left, 0, right, "ye  /  MCP", ROSE);
        if height >= 14 {
            self.text(left, 2, right, "Connect your agents", WHITE);
            if width >= 52 {
                self.text(
                    left,
                    3,
                    right,
                    "Manage Ye settings and find ways to save tokens.",
                    SOFT,
                );
            } else {
                self.text(left, 3, right, "Tune Ye and save tokens.", SOFT);
            }
            self.text(left, 5, right, "AGENT", MUTED);
            if width >= 44 {
                self.text(left + 19, 5, right, "USER CONFIG", MUTED);
            }
        }
        let button = mcp_button(left, right);
        for (index, agent) in CLIENTS.iter().enumerate() {
            let y = mcp_row(height, index);
            let active = panel.selected == index;
            let client = &panel.clients[index];
            let (label, color) = match client {
                Ok(Status::Installed) => (Status::Installed.label(), MINT),
                Ok(Status::Custom) => (Status::Custom.label(), AMBER),
                Ok(s) => (s.label(), SOFT),
                Err(_) => ("Config error", AMBER),
            };
            let action = match client {
                Ok(Status::Installed) if active && panel.confirm => "[ Confirm ]",
                Ok(Status::Installed) => "[ Remove  ]",
                Ok(Status::Ready | Status::Missing) => "[ Install ]",
                _ => "[ Details ]",
            };
            if active {
                self.text(left, y, right, "❯", ROSE);
            }
            self.text(
                left + 2,
                y,
                button,
                agent.title(),
                if active { WHITE } else { SOFT },
            );
            if width >= 44 {
                self.text(left + 19, y, button, &format!("● {label}"), color);
            }
            self.text(button, y, right, action, if active { ROSE } else { SOFT });
        }
        let info = mcp_row(height, 1) + 2;
        if height > info {
            if panel.confirm {
                self.text(left, info, right, "Remove Ye MCP for this agent?", AMBER);
            } else if !panel.message.is_empty() {
                self.text(
                    left,
                    info,
                    right,
                    &panel.message,
                    if panel.failed { AMBER } else { MINT },
                );
            } else if width < 44 {
                let label = panel.clients[panel.selected]
                    .as_ref()
                    .map(|s| s.label())
                    .unwrap_or("Config error");
                self.text(left, info, right, label, SOFT);
            } else {
                self.text(
                    left,
                    info,
                    right,
                    "Applies to your account on this device.",
                    MUTED,
                );
            }
        }
        if height >= info + 4 {
            self.text(
                left,
                info + 2,
                right,
                if width >= 44 {
                    "Install for all detected agents"
                } else {
                    "Quick install"
                },
                WHITE,
            );
            self.text(left, info + 3, right, "› ye mcp install", MINT);
        }
        if height >= info + 8 && width >= 40 {
            self.text(left, info + 5, right, "Try asking your agent", WHITE);
            self.text(
                left,
                info + 6,
                right,
                "Turn off test summaries in Ye.",
                SOFT,
            );
            self.text(
                left,
                info + 7,
                right,
                "How can I save more tokens here?",
                SOFT,
            );
        }
    }

    fn settings(&mut self, left: usize, right: usize, height: usize, settings: &super::Settings) {
        for (y, line) in settings_lines(settings, right - left, height) {
            match line {
                SettingLine::Text(text, color) => self.text(left, y, right, &text, color),
                SettingLine::Toggle(i, label) => {
                    let selected = settings.selected == i;
                    let enabled = settings.enabled[i];
                    let (badge, color) = match (i, &settings.updates) {
                        (super::Settings::AUTO_UPDATE, UpdateSetting::Portable) => ("[ +  ]", SOFT),
                        (super::Settings::AUTO_UPDATE, UpdateSetting::Unavailable(_)) => {
                            ("[N/A ]", MUTED)
                        }
                        _ if enabled => ("[ ON ]", MINT),
                        _ => ("[OFF ]", MUTED),
                    };
                    self.text(left, y, right, if selected { "❯" } else { " " }, ROSE);
                    self.text(left + 2, y, right, badge, color);
                    self.text(
                        left + 10,
                        y,
                        right,
                        &label,
                        if selected { ROSE } else { WHITE },
                    );
                }
            }
        }
    }

    fn switch_hover(
        &mut self,
        left: usize,
        right: usize,
        row: usize,
        name: &str,
        profile: &Profile,
    ) {
        let summary = switch_summary(name);
        let detail = left + 22;
        let local = profile.summary(name);
        let footer_width = self.width - 2 * left;
        let mut metrics = Vec::with_capacity(2);
        let caption = if profile.status() == "paused" {
            metrics.push(("Estimates paused".into(), MUTED));
            "Personal estimates are off for this workspace or session.".into()
        } else if local.runs < MIN_RUNS {
            metrics.push((format!("{}/{MIN_RUNS} global runs", local.runs), MUTED));
            format!("Estimates appear after {MIN_RUNS} runs across all workspaces.")
        } else {
            if let Some(tokens) = local.tokens {
                metrics.push(change(tokens, "tokens"));
            }
            if let Some(time) = &local.output_time {
                metrics.push(output_cost(time.added_ms));
            }
            if metrics.is_empty() {
                metrics.push(("No comparison".into(), MUTED));
            }
            let runs = format!("{} global runs", local.runs);
            let tokens = match local.saved_tokens {
                Some(saved) if saved >= 0 => format!("~{saved} tokens saved"),
                Some(extra) => format!("~{} extra tokens", -extra),
                None => format!("~{} tokens/run", local.avg_tokens),
            };
            let short = format!("{runs} · {tokens}");
            let full = match &local.output_time {
                Some(time) => format!("{short} · {}", output_comparison(time, local.runs)),
                None if local.tokens.is_some() => format!("{short} · tokens vs unfiltered output"),
                None => format!("{short} · no comparable input or raw output"),
            };
            if full.width() <= footer_width {
                full
            } else if short.width() <= footer_width {
                short
            } else {
                runs
            }
        };
        let width =
            metrics.iter().map(|(text, _)| text.width()).sum::<usize>() + 3 * (metrics.len() - 1);
        let (mut x, y, limit) = if detail + summary.width() + 2 + width <= right {
            self.text(detail, row, right, summary, ROSE);
            if local.runs >= MIN_RUNS && detail + summary.width() + 7 + width <= right {
                self.text(right - width - 5, row, right, "You", SOFT);
            }
            self.switch_hint = Some(caption);
            (right - width, row, right)
        } else {
            self.switch_hint = Some(summary.into());
            let last = self.cells.len() / self.width - 1;
            if detail + width <= right {
                self.text(left, last, self.width - left, &caption, MUTED);
                (detail, row, right)
            } else {
                let runs = format!("{} runs", local.runs);
                let mut start = left;
                if local.runs >= MIN_RUNS && width + runs.width() + 2 <= footer_width {
                    self.text(left, last, self.width - left, &runs, MUTED);
                    start += runs.width() + 2;
                }
                (start, last, self.width - left)
            }
        };
        for (i, (text, color)) in metrics.iter().enumerate() {
            if i > 0 {
                self.text(x, y, limit, " · ", MUTED);
                x += 3;
            }
            self.text(x, y, limit, text, *color);
            x += text.width();
        }
    }

    fn text(&mut self, x: usize, y: usize, limit: usize, text: &str, fg: Color) {
        let start = y * self.width + x;
        let end = y * self.width + limit.min(self.width);
        let Some(mut row) = self.cells.get_mut(start..end) else {
            return;
        };
        for ch in text.chars() {
            let w = ch.width().unwrap_or(0);
            if w == 0 {
                continue;
            }
            if w > row.len() {
                break;
            }
            row[0] = Cell { ch, fg, bg: NIGHT };
            if w == 2 {
                row[1] = Cell { ch: '\0', ..EMPTY };
            }
            row = &mut row[w..];
        }
    }

    fn icon(&mut self, x: usize, y: usize) {
        for (i, &[mask, r, g, b, br, bg, bb]) in ICON.as_chunks::<7>().0.iter().enumerate() {
            let index = (y + i / ICON_WIDTH) * self.width + x + i % ICON_WIDTH;
            self.cells[index] = Cell {
                ch: char::from_u32(0x2800 + u32::from(mask)).unwrap(),
                fg: [r, g, b],
                bg: [br, bg, bb],
            };
        }
    }

    fn logo(&mut self, left: usize, right: usize, y: usize) {
        if right >= left + LOGO_WIDTH {
            self.icon(left + LOGO_WIDTH - ICON_WIDTH, y);
        }
        self.wordmark(left, right, y);
    }

    fn wordmark(&mut self, left: usize, right: usize, y: usize) {
        for (row, line) in [
            "███   ███  ▄██████▄",
            "███   ███ ███▄▄▄▄███",
            "▀████████ ███▀▀▀▀▀▀▀",
            "      ███ ▀████████▀",
            "▀██████▀",
        ]
        .into_iter()
        .enumerate()
        {
            self.text(left, y + row, right, line, accent(row as f32 / 4.));
        }
    }

    fn output(&mut self, left: usize, right: usize, output: &Output) {
        let top = output.top;
        if top > 0 {
            self.logo(left, right, top - 7);
        }
        self.text(left, top, right, &output.title, ROSE);
        if output.running() {
            let message = if output.stats {
                "Loading statistics…"
            } else {
                "Running…"
            };
            self.text(left, top + 2, right, message, SOFT);
            return;
        }
        for (i, line) in output
            .lines
            .iter()
            .enumerate()
            .skip(output.offset)
            .take(output.visible)
        {
            let y = top + 2 + i - output.offset;
            match line {
                Row::Text(text) => self.text(left, y, right, text, WHITE),
                Row::Heading(label) => self.text(left, y, right, label, ROSE),
                Row::Tracking(status) => {
                    let color = if status.starts_with("on") {
                        [112, 224, 186]
                    } else {
                        MUTED
                    };
                    self.text(left, y, right, &format!("Tracking {status}"), color);
                }
                Row::Metric(label, value) => {
                    let x = (left + 19)
                        .min(right.saturating_sub(value.width()))
                        .max(left);
                    self.text(left, y, x.saturating_sub(1), label, SOFT);
                    self.text(x, y, right, value, WHITE);
                }
            }
        }
    }

    fn setup(&mut self, left: usize, right: usize, height: usize, prompt: &Prompt, row: usize) {
        let done = row == super::CONNECTIONS;
        let review = prompt.reviewing();
        let width = right - left;
        let fit = |full: &'static str, short: &'static str| {
            if full.width() <= width { full } else { short }
        };
        let (title, keys, help) = if review {
            (
                fit("02 / 02    REVIEW CODEX HOOK", "02 / 02    CODEX HOOK"),
                fit("Enter or A approve    Esc skip", "Enter approve   Esc skip"),
                fit("Only this hook will be trusted.", "Trust this hook only."),
            )
        } else if done {
            (
                fit("02 / 02    CHECK CONNECTIONS", "02 / 02    CONNECTIONS"),
                fit("F5 refresh    Enter continue", "F5 check  Enter continue"),
                fit("5  Reopen setup from the menu", "5  Reopen setup"),
            )
        } else {
            (
                "01 / 02    SET UP YE",
                "↑↓ select   Enter apply",
                fit(
                    "Esc skip without changes   F5 refresh",
                    "Esc skip   F5 refresh",
                ),
            )
        };
        let top = setup_top(left, right, height);
        if height >= 22 && right >= left + LOGO_WIDTH {
            self.logo(left, right, top - 7);
        }
        self.text(left, top, right, title, ROSE);
        let y = top + if height >= 12 { 2 } else { 1 };
        let bottom = height - 3;
        if !done {
            let reconnect = prompt.hooks.iter().any(|s| s.starts_with("disconnected"));
            self.text(
                left,
                y,
                right,
                if reconnect {
                    "Reconnect saved hooks"
                } else {
                    "Choose a preset"
                },
                WHITE,
            );
            let choices = ["Standalone CLI", "Codex", "Claude Code", "Both agents"];
            let first = y + if height >= 13 { 2 } else { 1 };
            let step = if height >= 15 { 2 } else { 1 };
            for (i, label) in choices.iter().enumerate() {
                let active = row == i;
                let pos = first + i * step;
                let marker = if active { "❯" } else { " " };
                self.text(
                    left,
                    pos,
                    right,
                    &format!("{marker} {}  {label}", i + 1),
                    if active { ROSE } else { WHITE },
                );
                let (status, short, color) =
                    preset_status(crate::workflow::Preset::ALL[i], &prompt.hooks);
                let label = if width >= 20 + status.width() {
                    status
                } else {
                    short
                };
                self.text(left + 20, pos, right, label, color);
                if prompt.recommended == i {
                    let x = left + 22 + label.width();
                    if width >= 47 {
                        self.text(left + 36, pos, right, "Recommended", SOFT);
                    } else if x + 11 <= right {
                        self.text(x, pos, right, "Recommended", SOFT);
                    } else if x < right {
                        self.text(x, pos, right, "★", SOFT);
                    }
                }
            }
            let hint = if row == 0 {
                fit("Run commands without agent hooks.", "No agent hooks.")
            } else {
                fit("Enable Git, file and search hooks.", "Enable agent hooks.")
            };
            let last = first + (choices.len() - 1) * step;
            self.text(left, (last + 2).min(bottom - 1), right, hint, SOFT);
        } else {
            let (action, label) = setup_action(top, height, review);
            for (i, name) in ["Codex", "Claude Code"].iter().enumerate() {
                let status = &prompt.hooks[i];
                let pending = status.starts_with("approval pending");
                let ready = hook_ready(status);
                let pos = y + i * if height >= 13 { 5 } else { 4 };
                self.text(left, pos, right, name, WHITE);
                self.text(
                    left + 14,
                    pos,
                    right,
                    if pending && width >= 29 {
                        "Approval needed"
                    } else if pending {
                        "Pending"
                    } else {
                        status
                    },
                    if ready {
                        MINT
                    } else if status == "off" {
                        MUTED
                    } else {
                        AMBER
                    },
                );
                if pending {
                    self.text(
                        left,
                        pos + 1,
                        right,
                        fit("Before shell commands, Codex runs", "Before shell commands"),
                        SOFT,
                    );
                    let exe = crate::workflow::hooks::program(false)
                        .unwrap_or_else(|_| "Invalid hook path".into());
                    self.text(left, pos + 2, right, &setup_program(exe, width), SOFT);
                    self.text(
                        left,
                        pos + 3,
                        right,
                        fit(
                            "agent-hook codex · Git, reads, searches",
                            "agent-hook codex",
                        ),
                        SOFT,
                    );
                } else if ready && i == 0 {
                    self.text(
                        left,
                        pos + 1,
                        right,
                        fit("Approved. Start a new Codex session.", "Restart Codex."),
                        MINT,
                    );
                } else if ready && pos + 1 < action {
                    self.text(
                        left,
                        pos + 1,
                        right,
                        fit("Start a new Claude Code session.", "Restart Claude Code."),
                        SOFT,
                    );
                }
            }
            self.text(left, action, right, label, ROSE);
        }
        self.text(left, bottom, right, &"─".repeat(width), LINE);
        let action;
        let keys = if !done && width >= 38 {
            let selected = ["Standalone CLI", "Codex", "Claude Code", "Both agents"][row];
            action = format!("↑↓ select   Enter apply {selected}");
            &action
        } else {
            keys
        };
        self.text(left, bottom + 1, right, keys, WHITE);
        if prompt.error.is_empty() {
            self.text(left, bottom + 2, right, help, MUTED);
        } else {
            self.text(left, bottom + 2, right, &prompt.error, ROSE);
        }
    }

    fn welcome(
        &mut self,
        left: usize,
        right: usize,
        height: usize,
        dir: &str,
        entries: &[Entry],
        prompt: &Prompt,
    ) {
        let matches = prompt.matches(entries);
        if !matches.is_empty() {
            let visible = height.saturating_sub(5).max(1);
            let first = (prompt.selection + 1).saturating_sub(visible);
            self.text(
                left,
                0,
                right,
                &format!("COMMANDS   {} / {}", prompt.selection + 1, matches.len()),
                ROSE,
            );
            for (i, entry) in matches.iter().skip(first).take(visible).enumerate() {
                let active = i + first == prompt.selection;
                let marker = if active { "›" } else { " " };
                let y = i + 2;
                self.text(
                    left,
                    y,
                    right,
                    &format!("{marker} ye {}", entry.name),
                    if active { ROSE } else { WHITE },
                );
                let x = left
                    + if entry.name.starts_with("tool ") {
                        36
                    } else {
                        17
                    };
                self.text(x, y, right, &entry.help, if active { WHITE } else { MUTED });
            }
            if let Some(entry) = matches.get(prompt.selection) {
                self.text(left, height.saturating_sub(2), right, &entry.usage, ROSE);
                self.text(left, height.saturating_sub(1), right, &entry.help, SOFT);
            }
            return;
        }
        if !prompt.line.is_empty() {
            let name = prompt
                .line
                .trim_start_matches('/')
                .trim_start_matches("ye ")
                .trim_end();
            let y = height / 2;
            if let Some(entry) = entries
                .iter()
                .find(|e| name == e.name || name.starts_with(&format!("{} ", e.name)))
            {
                self.text(left, y.saturating_sub(2), right, &entry.usage, ROSE);
                self.text(left, y, right, &entry.help, WHITE);
            } else {
                self.text(
                    left,
                    y,
                    right,
                    "No matching command   ·   Esc to clear",
                    SOFT,
                );
            }
            return;
        }
        let large = large_menu(left, right, height);
        let mut y = 0;
        if !prompt.in_switches {
            let wide = right >= left + 42;
            let rows = super::HOME.len();
            let header = if large {
                8
            } else if height >= rows + 2 {
                2
            } else {
                0
            };
            let stride = if height >= header + rows * 2 - 1 {
                2
            } else {
                1
            };
            y = height.saturating_sub(header + (rows - 1) * stride + 1) / 2;
            if large {
                self.wordmark(left, right, y);
                if right >= left + 32 {
                    self.text(left + 25, y, right, "█", WHITE);
                    self.text(left + 22, y + 1, right, "▄▄███▄▄", accent(0.25));
                    self.text(left + 24, y + 2, right, "▀█▀", accent(0.5));
                    self.text(left + 25, y + 3, right, "▀", accent(0.75));
                    self.text(left + 30, y + 3, right, "✦", ROSE);
                }
                y += 6;
            }
            if header > 0 {
                let version = concat!("v", env!("CARGO_PKG_VERSION"));
                self.text(left, y, right, version, accent(0.6));
                self.text(left + version.len(), y, right, "  │  ", LINE);
                self.text(left + version.len() + 5, y, right, dir, SOFT);
                y += 2;
            }
            let visible = height.saturating_sub(y).div_ceil(stride).max(1);
            let first = (prompt.home + 1).saturating_sub(visible);
            for (i, (title, desc, _)) in super::HOME.iter().enumerate().skip(first).take(visible) {
                let active = i == prompt.home;
                let marker = if active { "❯" } else { " " };
                self.text(
                    left,
                    y,
                    right,
                    &format!("{marker} {}  {title}", i + 1),
                    if active { ROSE } else { WHITE },
                );
                let hovered = prompt.home_pointer.is_some_and(|(x, row)| {
                    row as usize == y && (left..right).contains(&(x as usize))
                });
                if wide && (hovered || active && prompt.home_keyboard) {
                    self.text(left + 17, y, right, desc, SOFT);
                }
                y += stride;
            }
            return;
        }
        if large {
            self.logo(left, right, y);
            y += 6;
        }
        let count = crate::workflow::PARTS
            .iter()
            .filter(|p| prompt.state.enabled(p))
            .count();
        self.text(
            left,
            y,
            right,
            &format!("SWITCHES    {count}/{} on", crate::workflow::PARTS.len()),
            WHITE,
        );
        if right >= left + 42 {
            self.text(left + 23, y, right, dir, MUTED);
        }
        let detail_x = left + 22;
        for (y, (i, name)) in switch_rows(left, right, height, prompt.switch) {
            let active = i == prompt.switch;
            let preview = prompt
                .hovered_switch
                .map_or(active, |hovered| hovered == name);
            let state = super::status(&prompt.state, name);
            let agent = matches!(name, "codex" | "claude");
            let detail = &prompt.hooks[usize::from(name == "claude")];
            let ready = hook_ready(detail);
            let marker = if state == Some(false) {
                MUTED
            } else if ready {
                MINT
            } else {
                AMBER
            };
            let (badge, color) = match state {
                Some(true) if agent && !ready => ("[WAIT]", AMBER),
                Some(true) => ("[ ON ]", MINT),
                Some(false) => ("[OFF ]", MUTED),
                None => ("[MIX ]", [255, 190, 109]),
            };
            self.text(left, y, right, if active { "❯" } else { " " }, ROSE);
            self.text(left + 2, y, right, badge, color);
            self.text(
                left + 10,
                y,
                right,
                name,
                if active || preview { ROSE } else { WHITE },
            );
            if agent {
                self.text(left + 11 + name.len(), y, right, "●", marker);
            }
            if preview {
                self.switch_hover(left, right, y, name, &prompt.profile);
                continue;
            }
            if agent && state == Some(true) {
                let message = if detail.starts_with("approval pending") {
                    "Trust in Codex /hooks"
                } else if detail.starts_with("run ye on") {
                    "Press → to install"
                } else {
                    detail
                };
                self.text(detail_x, y, right, message, marker);
                continue;
            }
            let action = if state == Some(true) { "off" } else { "on" };
            let command = format!("ye {action} {name}");
            if detail_x + command.len() <= right {
                self.text(
                    detail_x,
                    y,
                    right,
                    &command,
                    if active { ROSE } else { MUTED },
                );
            }
        }
    }

    fn orbit(
        &mut self,
        start: usize,
        height: usize,
        aspect: f32,
        time: Duration,
        animation: &mut Animation<'_>,
    ) {
        let space = self.width - start;
        let cx = start + space / 2;
        let cy = height / 2;
        let ry = ((height - 3) as f32 / 2.).min((space - 13) as f32 / (2. * aspect));
        let rx = ry * aspect;
        let art = Grid::fit((rx * 1.56) as u16, (ry * 1.68) as u16, aspect);
        let cells = animation.frame(&art, time);
        for (i, row) in cells.chunks(art.width).enumerate() {
            let pos = (cy - art.height / 2 + i) * self.width + cx - art.width / 2;
            self.cells[pos..pos + art.width].copy_from_slice(row);
        }
        let count = if ry >= 14. {
            12
        } else if ry >= 10. {
            10
        } else if ry >= 7. {
            8
        } else {
            6
        };
        let count = count.min((TAU * rx / 10.) as usize);
        let point = |angle: f32| {
            let (s, c) = angle.sin_cos();
            (
                (cx as f32 + rx * c).round() as usize,
                (cy as f32 + ry * s).round() as usize,
            )
        };
        for i in 0..count * 6 {
            let (x, y) = point(i as f32 * TAU / (count * 6) as f32);
            self.text(x, y, self.width, "·", LINE);
        }
        for (i, cmd) in LABELS.iter().take(count).enumerate() {
            let (x, y) = point(angle(time, i, count));
            let label = format!(" /{cmd} ");
            self.text(
                x - label.len() / 2,
                y,
                self.width,
                &label,
                accent(0.5 + (y as f32 - cy as f32) / (2. * ry)),
            );
        }
    }

    fn input(&mut self, pad: usize, height: usize, prompt: &Prompt) {
        let y = height.saturating_sub(3);
        let right = self.width - pad;
        let rule = "─".repeat(right - pad);
        if y > 0 {
            self.text(pad, y - 1, right, &rule, LINE);
        }
        if let Some(panel) = &prompt.mcp {
            let keys = if panel.confirm {
                "Enter confirm   Esc cancel"
            } else if right - pad >= 49 {
                "↑↓ select   Enter choose   F5 refresh   Esc home"
            } else {
                "↑↓ select  Enter choose  Esc back"
            };
            self.text(pad, y, right, keys, SOFT);
            let hint = if panel.failed {
                panel.message.as_str()
            } else if !panel.message.is_empty() {
                "Restart the agent to reload MCP servers."
            } else if right - pad < 46 {
                "ye mcp install"
            } else {
                "Local server   ·   No API key required"
            };
            self.text(
                pad,
                y + 1,
                right,
                hint,
                if panel.failed { AMBER } else { MUTED },
            );
            return;
        }
        if let Some(output) = &prompt.output {
            if output.running() {
                self.text(pad, y, right, "Esc cancel", SOFT);
                return;
            }
            let scroll = output.lines.len() > output.visible;
            let keys = if output.stats && output.all {
                "Esc back   H estimate history   A this workspace   ↑↓ scroll   Tab commands"
            } else if output.stats {
                "Esc back   H estimate history   A all workspaces   ↑↓ scroll   Tab commands"
            } else if scroll {
                "Esc back    ↑↓ scroll    PgUp/PgDn page    Tab commands    q quit Ye"
            } else {
                "Esc / Enter back    Tab commands    q quit Ye"
            };
            self.text(pad, y, right, keys, SOFT);
            let mut x = pad;
            if scroll {
                let range = format!(
                    "{}–{} of {}",
                    output.offset + 1,
                    output.offset + output.visible,
                    output.lines.len()
                );
                self.text(x, y + 1, right, &range, MUTED);
                x += range.width() + 3;
            }
            if output.stats && !output.failed {
                self.text(
                    x,
                    y + 1,
                    right,
                    &format!(
                        "{} bytes/token · Codex reuse includes cached input",
                        crate::storage::BYTES_PER_TOKEN
                    ),
                    MUTED,
                );
            }
            return;
        }
        if let Some(settings) = &prompt.settings {
            if matches!(settings.updates, UpdateSetting::ConfirmInstall) {
                self.text(pad, y, right, "I install   Esc cancel", WHITE);
                self.text(pad, y + 1, right, "This copy stays unchanged.", SOFT);
                return;
            }
            if settings.first_run {
                self.text(pad, y, right, "Space toggle    Enter continue", SOFT);
                let hint = if !prompt.error.is_empty() {
                    prompt.error.as_str()
                } else if settings.enabled[0] {
                    "Continue with tracking on"
                } else {
                    "Continue with tracking off"
                };
                self.text(
                    pad,
                    y + 1,
                    right,
                    hint,
                    if prompt.error.is_empty() { ROSE } else { AMBER },
                );
                return;
            }
            let portable = settings.selected == super::Settings::AUTO_UPDATE
                && matches!(settings.updates, UpdateSetting::Portable);
            self.text(
                pad,
                y,
                right,
                if portable {
                    "↑↓ select   Enter setup   Esc home"
                } else {
                    "↑↓ select   Space toggle   ← off   → on   Esc home"
                },
                SOFT,
            );
            let hint = if !prompt.error.is_empty() {
                &prompt.error
            } else if portable {
                "Review the installation before making changes."
            } else if settings.selected == super::Settings::AUTO_UPDATE {
                "Updates apply to the managed copy across all projects."
            } else if settings.enabled[0] && settings.enabled[1] {
                "Estimates appear after 3 global runs per switch."
            } else {
                "Estimates paused. Saved totals are kept."
            };
            self.text(
                pad,
                y + 1,
                right,
                hint,
                if prompt.error.is_empty() {
                    MUTED
                } else {
                    AMBER
                },
            );
            return;
        }
        if prompt.line.is_empty() && !prompt.in_switches {
            self.text(
                pad,
                y,
                right,
                "↑↓ select    Enter open    Tab commands    Esc exit",
                SOFT,
            );
            let keys = "1–7 open menu item    F5 refresh hooks";
            if prompt.notice.failed {
                self.text(
                    pad,
                    y + 1,
                    right,
                    if right - pad >= 38 {
                        "Update failed · run ye doctor --online"
                    } else {
                        "Update failed · ye update"
                    },
                    ROSE,
                );
            } else if let Some(version) = &prompt.notice.latest {
                let (label, hint, compact) = if prompt.notice.installed {
                    (format!("Ye {version} installed"), "Restart Ye", "Updated")
                } else {
                    (format!("Ye {version} available"), "ye update", "Update")
                };
                let width = right - pad;
                let mut x = pad;
                if width >= keys.width() + label.len() + hint.len() + 10 {
                    self.text(x, y + 1, right, keys, MUTED);
                    x = right - label.len() - hint.len() - 3;
                }
                let title = if width < label.len() + hint.len() + 3 {
                    compact
                } else {
                    &label
                };
                self.text(x, y + 1, right, title, MINT);
                self.text(x + title.len() + 3, y + 1, right, hint, WHITE);
            } else {
                self.text(pad, y + 1, right, keys, MUTED);
            }
            return;
        }
        if prompt.line.is_empty() {
            self.text(
                pad,
                y,
                right,
                "↑↓ select   Space toggle   ← off   → on   Tab commands   Esc home",
                SOFT,
            );
            let name = super::switches().nth(prompt.switch).unwrap();
            let hint = if let Some(hint) = self.switch_hint.take() {
                hint
            } else if matches!(name, "codex" | "claude") && prompt.state.enabled(name) {
                format!(
                    "F5 refresh   {}",
                    prompt.hooks[usize::from(name == "claude")]
                )
            } else {
                format!("F5 refresh   ·   ye on {name}   ·   ye off {name}")
            };
            self.text(
                pad,
                y + 1,
                right,
                if prompt.error.is_empty() {
                    &hint
                } else {
                    &prompt.error
                },
                ROSE,
            );
            return;
        }
        self.text(pad, y, right, "❯", ROSE);
        let x = pad + 2;
        let mut prefix = &prompt.line[..prompt.cursor];
        while prefix.width() >= right.saturating_sub(x) && !prefix.is_empty() {
            prefix = &prefix[prefix.chars().next().unwrap().len_utf8()..];
        }
        let start = prompt.cursor - prefix.len();
        self.text(x, y, right, &prompt.line[start..], WHITE);
        let cursor = x + prefix.width();
        if cursor < right {
            let cell = &mut self.cells[y * self.width + cursor];
            cell.bg = ROSE;
            cell.fg = NIGHT;
        }
        self.text(pad, y + 1, right, &rule, LINE);
        if !prompt.error.is_empty() {
            self.text(pad, y + 2, right, &prompt.error, ROSE);
        } else {
            let keys = if prompt.in_switches {
                "tab  complete    ↑↓ select    esc  switches"
            } else {
                "tab  complete    ↑↓ select    esc  home"
            };
            self.text(pad, y + 2, right, keys, MUTED);
            if right - pad > 57 {
                self.text(right - 12, y + 2, right, "enter  run ↵", SOFT);
            }
        }
    }
}

fn angle(time: Duration, i: usize, count: usize) -> f32 {
    TAU * (time.as_secs_f32() / 42. + i as f32 / count as f32) - FRAC_PI_2
}

pub(super) fn layout(size: (u16, u16), art: bool) -> (usize, usize, usize) {
    let width = size.0.max(1) as usize;
    let pad = (width / 22).min(8);
    let body = (size.1 as usize).saturating_sub(4);
    let split = (width / 2).max(pad + LOGO_WIDTH + 4);
    let show_art = art && width >= split + 34 && body >= 12;
    (pad, if show_art { split } else { width - pad }, body)
}

fn switch_layout(size: (u16, u16)) -> (usize, usize, usize) {
    let (pad, right, body) = layout(size, true);
    let width = size.0.max(1) as usize;
    let panel = (pad + 84).min(width.saturating_sub(34));
    (pad, right.max(panel), body)
}

pub(super) fn gray([r, g, b]: Color) -> Color {
    [(r as u32 * 30 + g as u32 * 59 + b as u32 * 11).div_ceil(100) as u8; 3]
}

pub(super) struct Animation<'a> {
    data: &'a [u8],
    key: Option<(usize, usize, usize)>,
    cells: Vec<Cell>,
    pub(super) visible: bool,
}

impl<'a> Animation<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            key: None,
            cells: Vec::new(),
            visible: false,
        }
    }

    fn frame(&mut self, grid: &Grid, time: Duration) -> &[Cell] {
        let frame = art::playback_frame(super::tick(time) as usize);
        let key = (grid.width, grid.height, frame);
        if self.key != Some(key) {
            self.cells = grid.render(self.data, frame, Mode::Dots);
            self.key = Some(key);
        }
        &self.cells
    }
}

pub(super) fn render(
    size: (u16, u16),
    aspect: f32,
    time: Duration,
    animation: &mut Animation<'_>,
    dir: &str,
    entries: &[Entry],
    prompt: &Prompt,
) -> (Grid, Vec<Cell>) {
    let (width, height) = (size.0.max(1) as usize, size.1.max(1) as usize);
    let mut canvas = Canvas {
        width,
        cells: vec![EMPTY; width * height],
        switch_hint: None,
    };
    let art = (prompt.setup.is_none() || width >= 88 && !prompt.reviewing())
        && prompt.line.is_empty()
        && prompt.output.as_ref().is_none_or(|out| out.show_art);
    let (pad, right, body) = if prompt.settings.is_some() || prompt.mcp.is_some() {
        settings_layout(size)
    } else if prompt.setup.is_some_and(|row| row != super::CONNECTIONS) && art {
        let (pad, right, body) = layout(size, true);
        (pad, right.max(pad + 47), body)
    } else if prompt.in_switches
        && prompt.setup.is_none()
        && prompt.line.is_empty()
        && prompt.output.is_none()
    {
        switch_layout(size)
    } else {
        layout(size, art)
    };
    animation.visible = right < width - pad;
    if animation.visible {
        canvas.orbit(right, body, aspect, time, animation);
    }
    if let Some(panel) = &prompt.mcp {
        canvas.mcp(pad, right, body, panel);
    } else if let Some(settings) = &prompt.settings {
        canvas.settings(pad, right, body, settings);
    } else if let Some(row) = prompt.setup {
        if setup_fits(size) {
            canvas.setup(pad, right, height, prompt, row);
        } else {
            let message = format!("Resize to {}×{}", MIN_SETUP.0, MIN_SETUP.1);
            canvas.text(pad, 0, right, &message, ROSE);
            canvas.text(pad, 1, right, "Esc skip setup", SOFT);
        }
    } else if let Some(output) = &prompt.output {
        canvas.output(pad, right, output);
    } else {
        canvas.welcome(pad, right, body, dir, entries, prompt);
    }
    if prompt.setup.is_none() || prompt.settings.is_some() {
        canvas.input(pad, height, prompt);
    }
    if prompt.settings.is_none()
        && prompt.mcp.is_none()
        && prompt.setup.is_none()
        && !prompt.state.fresh
        && super::status(&prompt.state, "all") == Some(false)
    {
        for cell in &mut canvas.cells {
            cell.fg = gray(cell.fg);
            cell.bg = gray(cell.bg);
        }
    }
    (
        Grid {
            width,
            height,
            left: 0,
            top: 0,
        },
        canvas.cells,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(
        size: (u16, u16),
        aspect: f32,
        time: Duration,
        data: &[u8],
        dir: &str,
        entries: &[Entry],
        prompt: &Prompt,
    ) -> (Grid, Vec<Cell>) {
        super::render(
            size,
            aspect,
            time,
            &mut Animation::new(data),
            dir,
            entries,
            prompt,
        )
    }

    #[test]
    fn mcp_controls_match_their_click_targets_and_fit_small_terminals() {
        use crate::mcp::install::Status;
        use crossterm::event::KeyCode;
        let data = art::decode().unwrap();
        let mut prompt = Prompt {
            mcp: Some(super::super::mcp::Panel {
                selected: 0,
                clients: [Ok(Status::Ready), Ok(Status::Installed)],
                confirm: false,
                message: String::new(),
                failed: false,
            }),
            ..Prompt::default()
        };
        for size in [(1, 1), (38, 17), (80, 24), (120, 32)] {
            let (left, right, height) = settings_layout(size);
            let (_, cells) = render(size, 2., Duration::ZERO, &data, "ye", &[], &prompt);
            let text: String = cells.iter().map(|c| c.ch).collect();
            if size.0 < 38 {
                continue;
            }
            assert!(
                text.contains("ye  /  MCP")
                    && text.contains("[ Install ]")
                    && text.contains("[ Remove  ]"),
                "{size:?}"
            );
            assert!(text.contains("ye mcp install"));
            for index in 0..2 {
                let y = mcp_row(height, index) as u16;
                assert_eq!(mcp_at(size, left as u16, y), Some((index, false)));
                assert_eq!(
                    mcp_at(size, mcp_button(left, right) as u16, y),
                    Some((index, true))
                );
                assert_eq!(mcp_at(size, right as u16, y), None);
            }
        }
        let panel = prompt.mcp.as_mut().unwrap();
        assert!(!panel.key(KeyCode::Down));
        assert!(!panel.key(KeyCode::Enter));
        assert!(panel.confirm);
        assert!(!panel.key(KeyCode::Esc));
        assert!(!panel.confirm);
        assert!(panel.key(KeyCode::Esc));
    }

    #[test]
    fn settings_rows_match_click_targets_and_show_the_effective_state() {
        let data = art::decode().unwrap();
        for size in [(38, 17), (96, 24), (128, 32)] {
            let (left, right, height) = settings_layout(size);
            let settings = super::super::Settings {
                enabled: [true, true, false, false],
                ..Default::default()
            };
            for (y, line) in settings_lines(&settings, right - left, height) {
                if let SettingLine::Toggle(row, _) = line {
                    assert_eq!(
                        setting_at(size, left as u16, y as u16, &settings),
                        Some(row)
                    );
                    assert_eq!(setting_at(size, right as u16, y as u16, &settings), None);
                }
            }
            let prompt = Prompt {
                settings: Some(super::super::Settings {
                    enabled: [false, true, false, true],
                    ..Default::default()
                }),
                ..Default::default()
            };
            let (_, cells) = render(size, 2., Duration::ZERO, &data, "ye", &[], &prompt);
            let text: String = cells.iter().map(|cell| cell.ch).collect();
            assert!(text.contains("Off for all projects"));
            assert!(text.contains("[OFF ]  Enable personal estimates"));
            if size.0 >= 96 {
                assert!(text.contains("[ ON ]  Auto-update Ye"));
            }
            assert!(!text.contains("Measure this"));
        }
    }

    #[test]
    fn statistics_toggle_is_independent_of_estimates() {
        let mut settings = super::super::Settings::default();
        settings.navigate(false);
        assert_eq!(settings.selected, 2);
        assert!(
            settings_lines(&settings, 40, 9)
                .iter()
                .any(|(_, line)| matches!(line, SettingLine::Toggle(2, _)))
        );
        settings.navigate(true);
        assert_eq!(settings.selected, 0);
        settings.enabled[0] = true;
        settings.navigate(true);
        assert_eq!(settings.selected, super::super::Settings::AUTO_UPDATE);
        settings.navigate(true);
        assert_eq!(settings.selected, 2);
        settings.navigate(true);
        assert_eq!(settings.selected, 1);
    }

    #[test]
    fn settings_show_the_folder_used_for_measurements() {
        let mut settings = super::super::Settings {
            enabled: [true, true, false, false],
            repository: true,
            project_path: r"C:\Users\dev\Projects\Garden".into(),
            ..Default::default()
        };
        let copy = |settings: &super::super::Settings| {
            settings_lines(settings, 66, 24)
                .into_iter()
                .map(|(_, line)| match line {
                    SettingLine::Toggle(_, label) | SettingLine::Text(label, _) => label,
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        let text = copy(&settings);
        assert!(text.contains("every project"));
        assert!(text.contains("Measure this repository"));
        assert!(text.contains(&settings.project_path));
        assert!(text.contains("this Git repository and its subfolders"));
        settings.repository = false;
        assert!(copy(&settings).contains("Measure this folder"));
        assert!(copy(&settings).contains("just this folder"));
        settings.enabled[1] = false;
        assert!(copy(&settings).contains(&settings.project_path));
        assert!(copy(&settings).contains("Other folders are unaffected"));
        settings.enabled[0] = false;
        assert!(!copy(&settings).contains("Garden"));
    }

    #[test]
    fn narrow_settings_keep_the_complete_path() {
        let settings = super::super::Settings {
            selected: 1,
            enabled: [true, true, false, false],
            project_path: r"C:\Users\dev\My  Projects\LongFolderNameWithoutSpacesOrSeparators\花園"
                .into(),
            ..Default::default()
        };
        let mut path = String::new();
        for (_, line) in settings_lines(&settings, 32, 13) {
            if let SettingLine::Text(text, _) = line
                && let Some(part) = text.strip_prefix("  ")
            {
                assert!(text.width() <= 32);
                path.push_str(part);
            }
        }
        assert_eq!(path, settings.project_path);
    }

    #[test]
    fn switch_hover_tracks_visible_rows_only() {
        let size = (120, 32);
        let (left, right, _) = switch_layout(size);
        for (i, name) in super::super::switches().enumerate() {
            assert!(!switch_summary(name).is_empty());
            assert_eq!(
                switch_at(size, 0, left as u16, 7 + i as u16),
                Some((i, name))
            );
        }
        assert_eq!(switch_at(size, 0, 10, 6), None);
        assert_eq!(switch_at(size, 0, 10, 25), None);
        assert_eq!(switch_at(size, 0, right as u16, 7), None);
        assert_eq!(switch_at((38, 9), 6, 10, 1), Some((3, "search")));
        assert_eq!(switch_at((38, 9), 6, 10, 4), Some((6, "navigation")));
        assert_eq!(switch_at((38, 9), 6, 10, 5), None);
    }

    fn navigation_profile(runs: u64, compared: u64, raw: u64, timed: u64) -> Profile {
        serde_json::from_value(serde_json::json!({
            "paused": false,
            "samples": {"map": {
                "normal": {"runs": runs, "bytes": 40 * runs, "micros": 1500 * runs},
                "raw": {"runs": raw, "bytes": 160 * raw, "micros": 1000 * raw},
                "input": 160 * compared, "compared": compared,
                "timing": {"runs": timed, "before_us": 1000 * timed, "after_us": 1500 * timed}
            }}
        }))
        .unwrap()
    }

    #[test]
    fn switches_show_only_available_workspace_measurements() {
        let data = art::decode().unwrap();
        let paused = serde_json::from_value(serde_json::json!({
            "paused": true, "samples": {}
        }))
        .unwrap();
        for (profile, expected) in [
            (paused, "Estimates paused"),
            (Profile::default(), "0/3 global runs"),
            (navigation_profile(2, 2, 0, 2), "2/3 global runs"),
            (navigation_profile(3, 0, 0, 0), "No comparison"),
            (navigation_profile(3, 3, 3, 0), "↓75% tokens"),
            (navigation_profile(3, 0, 0, 3), "+0.50 ms/run"),
        ] {
            let prompt = Prompt {
                in_switches: true,
                switch: 6,
                profile,
                ..Prompt::default()
            };
            for size in [(120, 32), (96, 24), (38, 18)] {
                let (_, cells) = render(size, 2., Duration::ZERO, &data, "ye", &[], &prompt);
                let text: String = cells.iter().map(|cell| cell.ch).collect();
                assert!(text.contains(expected), "{size:?} {expected}: {text}");
                assert_eq!(text.contains("% tokens"), expected.contains("% tokens"));
                assert_eq!(text.contains("ms/run"), expected.contains("ms/run"));
                assert!(!text.contains("% time"));
                assert!(!text.to_lowercase().contains("bench"));
            }
        }
    }

    #[test]
    fn switch_hover_replaces_commands_and_falls_back_to_the_hint_line() {
        let data = art::decode().unwrap();
        let draw = |size, switch, hovered_switch| {
            let prompt = Prompt {
                in_switches: true,
                switch,
                hovered_switch,
                profile: navigation_profile(3, 3, 3, 3),
                ..Prompt::default()
            };
            let (_, cells) = render(size, 2., Duration::ZERO, &data, "ye", &[], &prompt);
            cells.iter().map(|cell| cell.ch).collect::<String>()
        };
        let wide = (120, 32);
        let summary = switch_summary("navigation");
        let text = draw(wide, 0, Some("navigation"));
        assert!(text.contains(summary));
        let metrics = "↓75% tokens · +0.50 ms/run";
        assert!(
            text.chars()
                .skip(120 * 13)
                .take(120)
                .collect::<String>()
                .contains(metrics)
        );
        assert!(text.contains("3 global runs · ~90 tokens saved"));
        assert!(text.contains("1.00 → 1.50 ms (50.0% output overhead)"));
        assert!(!text.contains("ye on navigation"));
        assert!(text.contains("ye on search"));
        let normal = draw(wide, 0, None);
        assert!(normal.contains(switch_summary("all")));
        assert!(normal.contains("ye on navigation"));
        assert!(normal.contains(metrics));
        let selected = draw(wide, 6, None);
        assert!(selected.contains(metrics) && selected.contains(summary));
        let mouse = draw(wide, 6, Some("search"));
        assert!(mouse.contains(switch_summary("search")));
        assert!(mouse.contains("ye on navigation") && !mouse.contains(summary));
        let medium = draw((96, 24), 0, Some("navigation"));
        assert!(medium.contains(metrics) && medium.contains(summary));
        let narrow = draw((38, 18), 6, None);
        assert!(!narrow.contains("ye on navig"));
        let hint: String = narrow.chars().skip(38 * 16).take(38).collect();
        assert_eq!(hint.trim(), summary);
        assert!(narrow.contains(metrics));
        assert_eq!(change(-40, "tokens"), ("↓40% tokens".into(), MINT));
        assert_eq!(change(10, "tokens"), ("↑10% tokens".into(), AMBER));
        assert_eq!(output_cost(0.), ("0 ms/run".into(), SOFT));
        assert_eq!(output_cost(0.0012).0, "+1.2 µs/run");
        assert_eq!(output_cost(57233. / 21000.).0, "+2.73 ms/run");
    }

    #[test]
    fn butterfly_cache_tracks_frame_size_and_visibility() {
        let data = art::decode().unwrap();
        let mut animation = Animation::new(&data);
        let mut prompt = Prompt::default();
        let mut draw = |size, ms, prompt: &Prompt| {
            let time = Duration::from_millis(ms);
            let (_, cells) = super::render(size, 2., time, &mut animation, "ye", &[], prompt);
            let (_, expected) = render(size, 2., time, &data, "ye", &[], prompt);
            assert!(cells == expected);
            (animation.visible, animation.key)
        };
        let first = draw((120, 40), 0, &prompt);
        assert!(first.0);
        prompt.home = 1;
        assert_eq!(draw((120, 40), 10, &prompt), first);
        let resized = draw((160, 60), 15, &prompt);
        assert_ne!(resized.1, first.1);
        assert_ne!(draw((160, 60), 50, &prompt).1, resized.1);
        assert!(!draw((60, 40), 60, &prompt).0);
        prompt.set("/".into());
        assert!(!draw((160, 60), 70, &prompt).0);
    }

    #[test]
    fn home_header_and_switches_icon_fit_beside_wordmark() {
        let entries = super::super::commands();
        let data = art::decode().unwrap();
        for width in [68u16, 80, 120] {
            let (_, cells) = render(
                (width, 24),
                2.,
                Duration::ZERO,
                &data,
                "ye",
                &entries,
                &Prompt::default(),
            );
            let text: String = cells.iter().map(|c| c.ch).collect();
            assert!(text.contains("Switches") && !text.contains("ye off all"));
            let start = cells.iter().position(|c| c.ch == '█').unwrap();
            assert_eq!(cells[start].fg, WHITE);
            assert_eq!(cells[start + 4 * width as usize].fg, ROSE);
            assert!(text.contains(concat!("v", env!("CARGO_PKG_VERSION"), "  │  ye")));
            assert!(text.contains("▄▄███▄▄") && text.contains("7  MCP"));
            assert!(!text.contains("Demo"));
            let (_, cells) = render(
                (width, 24),
                2.,
                Duration::ZERO,
                &data,
                "ye",
                &entries,
                &Prompt {
                    in_switches: true,
                    ..Prompt::default()
                },
            );
            let start = cells.iter().position(|c| c.ch == '█').unwrap();
            let icon = start + LOGO_WIDTH - ICON_WIDTH;
            assert!(cells[start + 20..icon] == [EMPTY; 2]);
            for row in 0..6 {
                let x = icon + row * width as usize;
                assert!(
                    cells[x..x + ICON_WIDTH]
                        .iter()
                        .all(|cell| ('\u{2800}'..='\u{28ff}').contains(&cell.ch))
                );
            }
        }
    }

    #[test]
    fn clockwise_from_top_to_right() {
        assert!(angle(Duration::ZERO, 0, 8).sin() < -0.99);
        assert!(angle(Duration::from_millis(10500), 0, 8).cos() > 0.99);
    }

    #[test]
    fn statistics_scrolls_and_keeps_the_menu_art() {
        use crossterm::event::KeyCode;
        let data = art::decode().unwrap();
        let mut prompt = Prompt {
            output: Some(Output::statistics(Ok(crate::storage::Statistics {
                status: "on · this session",
                tokens_saved: 1234,
                tokens_reused: 54321,
                matched: 3,
                changed: 7,
                projection: Some(crate::storage::Projection {
                    total: 155555,
                    extra: 100000,
                    changes: 4,
                    calls: 55,
                    workspaces: 1,
                }),
                ..Default::default()
            }))),
            ..Prompt::default()
        };
        for size in [(1, 1), (26, 9), (80, 24), (116, 31)] {
            let out = prompt.output.as_mut().unwrap();
            out.update(size);
            out.key(KeyCode::End);
            let (_, cells) = render(size, 2., Duration::ZERO, &data, "C:/ye", &[], &prompt);
            let text: String = cells.iter().map(|cell| cell.ch).collect();
            if size.0 >= 26 {
                assert!(text.contains("Rendered bytes"));
                assert!(text.contains("Esc"));
            }
            if size.0 >= 80 {
                prompt.output.as_mut().unwrap().key(KeyCode::Home);
                let (_, cells) = render(size, 2., Duration::ZERO, &data, "C:/ye", &[], &prompt);
                let text: String = cells.iter().map(|cell| cell.ch).collect();
                assert!(text.contains("STATISTICS"));
                assert!(text.contains("Tracking on"));
                assert!(text.contains("Direct savings") && text.contains("~1,234"));
                assert!(text.contains("Reuse savings") && text.contains("~54,321"));
                assert!(text.contains("Cumulative saved") && text.contains("~55,555"));
                assert!(text.contains("3 / 7"));
                assert!(text.contains("HISTORY PROJECTION"));
                assert!(text.contains("Projected total") && text.contains("~155,555"));
                assert!(text.contains("/status"));
            }
        }
    }

    #[test]
    fn update_notice_fits_the_home_footer() {
        let data = art::decode().unwrap();
        let mut prompt = Prompt::default();
        prompt.notice.latest = Some("0.20.0".into());
        for width in [26, 48, 80, 116] {
            let (_, cells) = render(
                (width, 24),
                2.,
                Duration::ZERO,
                &data,
                "C:/ye",
                &[],
                &prompt,
            );
            let text: String = cells.iter().map(|cell| cell.ch).collect();
            assert!(text.contains("ye update"));
            if width >= 48 {
                assert!(text.contains("Ye 0.20.0 available"));
            }
            if width >= 116 {
                assert!(text.contains("F5 refresh hooks"));
            }
        }
        prompt.notice.installed = true;
        let (_, cells) = render((80, 24), 2., Duration::ZERO, &data, "C:/ye", &[], &prompt);
        let text: String = cells.iter().map(|cell| cell.ch).collect();
        assert!(text.contains("Ye 0.20.0 installed") && text.contains("Restart Ye"));
    }

    #[test]
    fn setup_distinguishes_approval_from_recommendation() {
        let data = art::decode().unwrap();
        for (status, label, color, both) in [
            ("trusted", "● Approved", MINT, "● Both ready"),
            (
                "approval pending, review",
                "● Not approved",
                AMBER,
                "● 1/2 ready",
            ),
            ("disconnected", "● Disconnected", AMBER, "● 1/2 ready"),
            (
                "disabled in Codex /hooks",
                "● Disabled",
                AMBER,
                "● 1/2 ready",
            ),
            ("off", "○ Off", MUTED, "● 1/2 ready"),
        ] {
            let prompt = Prompt {
                setup: Some(1),
                recommended: 3,
                hooks: [status.into(), "installed".into()],
                ..Prompt::default()
            };
            for width in [54, 80, 88, 100, 140] {
                let (_, cells) = render((width, 24), 2., Duration::ZERO, &data, "ye", &[], &prompt);
                let row = |name: &str| {
                    cells
                        .chunks(width as usize)
                        .find(|line| {
                            line.iter()
                                .map(|cell| cell.ch)
                                .collect::<String>()
                                .contains(name)
                        })
                        .unwrap()
                };
                let check = |name, text: &str, expected| {
                    let line = row(name);
                    let shown: String = line.iter().map(|cell| cell.ch).collect();
                    let (before, _) = shown
                        .split_once(text)
                        .unwrap_or_else(|| panic!("{width} {shown}"));
                    assert_eq!(line[before.chars().count()].fg, expected);
                };
                check("Standalone CLI", "○ No hooks", MUTED);
                check("Codex", label, color);
                check("Claude Code", "● Installed", MINT);
                check(
                    "Both agents",
                    both,
                    if status == "trusted" { MINT } else { AMBER },
                );
                check("Both agents", "Recommended", SOFT);
            }
        }
    }

    #[test]
    fn portable_update_prompt_describes_the_installation_before_confirmation() {
        let data = art::decode().unwrap();
        let mut prompt = Prompt {
            settings: Some(super::super::Settings {
                selected: super::super::Settings::AUTO_UPDATE,
                updates: UpdateSetting::Portable,
                ..Default::default()
            }),
            ..Prompt::default()
        };
        let draw = |prompt: &Prompt| {
            let (_, cells) = render((96, 24), 2., Duration::ZERO, &data, "ye", &[], prompt);
            cells.iter().map(|cell| cell.ch).collect::<String>()
        };
        let initial = draw(&prompt);
        assert!(initial.contains("Auto-update Ye") && initial.contains("unmanaged"));
        assert!(!initial.contains("[N/A ]"));
        prompt.settings.as_mut().unwrap().updates = UpdateSetting::ConfirmInstall;
        let confirm = draw(&prompt);
        for phrase in [
            "daily updates",
            r"%LOCALAPPDATA%\ye\bin",
            "user PATH",
            "I install",
            "Esc cancel",
        ] {
            assert!(confirm.contains(phrase), "{phrase}");
        }
    }

    #[test]
    fn setup_keeps_every_preset_and_the_selection_above_the_footer() {
        let data = art::decode().unwrap();
        let labels = ["Standalone CLI", "Codex", "Claude Code", "Both agents"];
        for width in [26, 38, 80, 100] {
            for height in 10..=24 {
                let size = (width, height);
                for selected in 0..labels.len() {
                    let prompt = Prompt {
                        setup: Some(selected),
                        recommended: selected,
                        ..Prompt::default()
                    };
                    let (_, cells) = render(size, 2., Duration::ZERO, &data, "ye", &[], &prompt);
                    let rows: Vec<String> = cells
                        .chunks(width as usize)
                        .map(|row| row.iter().map(|cell| cell.ch).collect())
                        .collect();
                    let body = &rows[..rows.len() - 3];
                    for (i, label) in labels.iter().enumerate() {
                        let marker = if i == selected { "❯" } else { " " };
                        let choice = format!("{marker} {}  {label}", i + 1);
                        assert!(
                            body.iter().any(|row| row.contains(&choice)),
                            "{size:?} {choice}"
                        );
                    }
                    assert!(rows[rows.len() - 2].contains("Enter apply"));
                    assert!(rows.last().unwrap().contains("Esc skip"));
                }
            }
        }
    }

    #[test]
    fn narrow_hook_reviews_keep_the_executable_name() {
        let path = "C:/Users/開発者/AppData/Local/ye/bin/ye.exe";
        assert_eq!(setup_program(path.into(), path.width()), path);
        for width in 24..path.width() {
            let shown = setup_program(path.into(), width);
            assert!(shown.width() <= width);
            assert!(shown.starts_with('…') && shown.ends_with("/ye/bin/ye.exe"));
        }
    }

    #[test]
    fn setup_clicks_match_the_visible_connection_action_after_resizing() {
        let data = art::decode().unwrap();
        for review in [false, true] {
            let codex = if review {
                "approval pending"
            } else {
                "trusted"
            };
            let prompt = Prompt {
                setup: Some(super::super::CONNECTIONS),
                hooks: [codex.into(), "installed".into()],
                ..Prompt::default()
            };
            let action = if review {
                "❯  Approve Ye for Codex"
            } else {
                "❯  Continue to menu"
            };
            for size in [
                (25, 24),
                (80, 9),
                (26, 10),
                (38, 11),
                (80, 12),
                (80, 14),
                (80, 15),
                (100, 26),
            ] {
                let (_, cells) = render(size, 2., Duration::ZERO, &data, "ye", &[], &prompt);
                let rows: Vec<String> = cells
                    .chunks(size.0 as usize)
                    .map(|row| row.iter().map(|cell| cell.ch).collect())
                    .collect();
                let visible = rows.iter().position(|line| line.contains(action));
                if size.0 < 26 || size.1 < 10 {
                    assert!(rows[0].contains("Resize"));
                    assert!(visible.is_none());
                } else {
                    assert!(visible.is_some_and(|y| y < rows.len() - 3), "{size:?}");
                    assert!(
                        rows.iter()
                            .any(|line| line.contains("Claude Code   installed"))
                    );
                }
                for (y, line) in rows.iter().enumerate() {
                    let start = line.find(action);
                    for x in 0..size.0 {
                        let hit = start
                            .is_some_and(|x0| (x0..x0 + action.width()).contains(&(x as usize)));
                        assert_eq!(
                            setup_action_at(size, review, x, y as u16),
                            hit,
                            "{size:?} {x} {y}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn home_descriptions_follow_hover_and_navigation() {
        let data = art::decode().unwrap();
        let draw = |prompt: &Prompt| {
            let (_, cells) = render((120, 30), 2., Duration::ZERO, &data, "ye", &[], prompt);
            cells.iter().map(|cell| cell.ch).collect::<String>()
        };
        let mut prompt = Prompt::default();
        let initial = draw(&prompt);
        assert!(
            super::super::HOME
                .iter()
                .all(|item| !initial.contains(item.1))
        );
        let row = initial
            .chars()
            .collect::<Vec<_>>()
            .chunks(120)
            .position(|line| line.iter().collect::<String>().contains("Doctor"))
            .unwrap();
        prompt.home_pointer = Some((10, row as u16));
        let hovered = draw(&prompt);
        assert!(hovered.contains(super::super::HOME[3].1));
        assert!(!hovered.contains(super::super::HOME[0].1));
        prompt.home_pointer = Some((0, 0));
        assert_eq!(draw(&prompt), initial);
        prompt.home_pointer = None;
        prompt.home_keyboard = true;
        assert!(draw(&prompt).contains(super::super::HOME[0].1));
    }

    #[test]
    fn menu_fits_tiny_and_normal_terminals() {
        let data = art::decode().unwrap();
        let entries = super::super::commands();
        assert!(
            LABELS
                .iter()
                .all(|&cmd| entries.iter().any(|e| e.name == cmd))
        );
        for size in [(1, 1), (26, 9), (38, 18), (68, 18), (80, 24), (120, 36)] {
            for aspect in [1., 2., 3.] {
                let mut prompt = Prompt::default();
                for line in ["", "/", "read ä日"] {
                    prompt.set(line.into());
                    let (_, cells) = render(
                        size,
                        aspect,
                        Duration::from_secs(2),
                        &data,
                        "C:/ye",
                        &entries,
                        &prompt,
                    );
                    assert_eq!(cells.len(), size.0 as usize * size.1 as usize);
                    if size.0 >= 80 && line.is_empty() {
                        let text: String = cells.iter().map(|c| c.ch).collect();
                        assert!(text.contains("/status"), "{size:?} {aspect} {line}");
                        assert!(text.chars().any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)));
                    }
                }
            }
        }
    }
}
