use std::ops::Range;

use blackbox_core::doctor::Verdict;
use blackbox_core::incidents::Span as Age;
use blackbox_core::{Channel, SampleReading, SystemClock, TimeZone, WriterPresence};
use blackbox_win::Tray;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize as _};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};

use super::dashboard::{Dashboard, Page, Setting, TABS, Tab};
use crate::sensor_window::SensorWindow;
use crate::tray_action::{self, TrayAction};
use crate::updates::{self, Policy};
use crate::{reading, sensor_window, status_view};

pub(super) struct Screen {
    base: Style,
    panel: Style,
    selected: Style,
    accent: Style,
    quiet: Style,
    good: Style,
    warn: Style,
    bad: Style,
}

impl Screen {
    pub(super) fn new(color: bool) -> Self {
        let style = |r, g, b| {
            if color {
                Style::new().fg(Color::Rgb(r, g, b))
            } else {
                Style::new()
            }
        };
        let base = if color {
            style(227, 235, 245).bg(Color::Rgb(14, 20, 31))
        } else {
            Style::new()
        };
        let panel = if color {
            base.bg(Color::Rgb(23, 33, 48))
        } else {
            base
        };
        let selected = if color {
            base.bg(Color::Rgb(32, 58, 77)).bold()
        } else {
            base.reversed()
        };
        Self {
            base,
            panel,
            selected,
            accent: style(96, 213, 235).bold(),
            quiet: style(151, 170, 194),
            good: style(104, 224, 176).bold(),
            warn: style(255, 204, 122).bold(),
            bad: style(255, 134, 142).bold(),
        }
    }

    pub(super) fn render(&self, frame: &mut Frame<'_>, app: &mut Dashboard) {
        let area = frame.area();
        frame.render_widget(Block::new().style(self.base), area);
        if area.width < 46 || area.height < 14 {
            frame.render_widget(
                Paragraph::new("Blackbox needs 46 × 14 or more.  q Quit").wrap(Wrap { trim: true }),
                area,
            );
            return;
        }
        let [header, tabs, _, body, notice, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        self.header(frame, app, header, tabs);
        let body = Rect::new(body.x + 2, body.y, body.width - 4, body.height);
        if app.help {
            self.help(frame, body);
        } else {
            match app.tab {
                Tab::Overview | Tab::Sensors => self.sensors(frame, app, body),
                Tab::Incidents => self.incidents(frame, app, body),
                Tab::Doctor => self.doctor(frame, app, body),
                Tab::Settings => self.settings(frame, app, body),
            }
        }
        let hint = if app.help {
            "Any key  Close help"
        } else if app.pending.is_some() {
            "y  Confirm     Any other key  Cancel"
        } else if app.searching {
            "Enter  Apply     Esc  Clear"
        } else {
            app.hint(area.width)
        };
        let text = if let Some(setting) = app.pending {
            format!("{}?  {}", setting.label(), setting.command())
        } else if app.searching || !app.filter.is_empty() {
            format!(
                "Filter  /{}{}",
                app.filter,
                if app.searching { "▏" } else { "" }
            )
        } else if app.loading_detail.is_some() {
            "Reading evidence…".to_owned()
        } else if let Some(job) = app.job {
            format!("{job}…")
        } else if !app.notice.is_empty() {
            format!("{}   Esc dismiss", clean(&app.notice))
        } else {
            String::new()
        };
        frame.render_widget(Line::styled(format!("  {text}"), self.warn), notice);
        frame.render_widget(
            Paragraph::new(format!("  {hint}")).style(self.panel.bold()),
            footer,
        );
    }

    fn header(&self, frame: &mut Frame<'_>, app: &Dashboard, header: Rect, tabs: Rect) {
        use blackbox_core::Clock as _;
        let (state, tone) = match &app.live {
            None => ("Connecting", self.quiet),
            Some(Err(_)) => ("No recording", self.warn),
            Some(Ok(r)) if r.writer == WriterPresence::Idle => ("Stopped", self.warn),
            Some(Ok(_)) if app.cursor.is_some() && app.tab != Tab::Incidents => {
                ("Paused", self.warn)
            }
            Some(Ok(r))
                if r.window
                    .times
                    .last()
                    .is_none_or(|&t| SystemClock::start().utc().since(t).as_secs() >= 5) =>
            {
                ("Waiting for data", self.warn)
            }
            Some(Ok(_)) => ("Recording", self.good),
        };
        frame.render_widget(Block::new().style(self.panel), header);
        let version = env!("CARGO_PKG_VERSION");
        let mut brand = vec![
            Span::styled("  ▂▅▇▃  ", self.accent),
            Span::raw("blackbox  ").bold(),
            Span::styled(version, self.quiet),
        ];
        if header.width >= 84
            && let Some(Ok(live)) = &app.live
        {
            brand.push(Span::styled(format!("     {}", live.session), self.quiet));
        }
        frame.render_widget(Line::from(brand), header);
        frame.render_widget(
            Line::from(Span::styled(format!("● {state}  "), tone)).right_aligned(),
            header,
        );
        let compact = tabs.width < 69;
        let mut line = vec![Span::raw(" ")];
        for (index, tab) in TABS.iter().enumerate() {
            let title = match tab {
                Tab::Overview if compact => "Live",
                Tab::Overview => "Overview",
                Tab::Sensors if compact => "Data",
                Tab::Sensors => "Sensors",
                Tab::Incidents if compact => "Log",
                Tab::Incidents => "Incidents",
                Tab::Doctor if compact => "Check",
                Tab::Doctor => "Doctor",
                Tab::Settings if compact => "Setup",
                Tab::Settings => "Settings",
            };
            let pad = if compact { "" } else { " " };
            let style = if *tab == app.tab {
                self.selected.patch(self.accent)
            } else {
                self.quiet
            };
            line.push(Span::styled(
                format!(" {pad}{} {title} {pad}", index + 1),
                style,
            ));
        }
        frame.render_widget(Line::from(line), tabs);
    }

    fn sensors(&self, frame: &mut Frame<'_>, app: &mut Dashboard, area: Rect) {
        let Some(window) = app.window() else {
            let message = match &app.live {
                Some(Err(reason)) => reason.as_str(),
                _ => "Opening the recording…",
            };
            self.empty(frame, area, message, "Record a short session in another terminal\nblackbox run --data-dir .\\capture --duration 10\nblackbox tui --data-dir .\\capture\n\nFor recording at startup, run blackbox install as administrator.");
            return;
        };
        let channels = app.channels();
        let selected = app.selected.min(channels.len().saturating_sub(1));
        let index = app
            .cursor
            .unwrap_or(usize::MAX)
            .min(window.times.len().saturating_sub(1));
        let Some(channel) = channels.get(selected) else {
            self.empty(
                frame,
                area,
                "No matching sensors",
                "Press / to search again or Esc to clear the filter.",
            );
            return;
        };
        let [heading, table, detail] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(if area.height < 15 {
                3
            } else {
                area.height
                    .saturating_sub(4 + u16::try_from(channels.len()).unwrap_or(u16::MAX - 4))
                    .clamp(6, 14)
            }),
        ])
        .areas(area);
        let zone = reading::local_zone(app.zone.as_ref());
        let time = window.times.get(index).map_or_else(
            || "No sample yet".into(),
            |t| t.local_in(zone).time_of_day(),
        );
        let title = match &app.page {
            Page::Timeline(e) => format!("Incident #{}  /  Timeline", e.id),
            _ if app.tab == Tab::Overview => "At a glance".to_owned(),
            _ => "All sensors".to_owned(),
        };
        frame.render_widget(
            Line::from(vec![
                Span::raw(title).bold(),
                Span::styled(
                    format!("   {} / {}", selected + 1, channels.len()),
                    self.quiet,
                ),
            ]),
            heading,
        );
        frame.render_widget(
            Line::from(Span::styled(time, self.accent)).right_aligned(),
            heading,
        );
        self.table(frame, table, window, &channels, selected, index);
        self.detail(frame, detail, window, channel, index, zone);
        app.selected = selected;
    }

    fn detail(
        &self,
        frame: &mut Frame<'_>,
        detail: Rect,
        window: &SensorWindow,
        channel: &Channel,
        index: usize,
        zone: &dyn TimeZone,
    ) {
        let values = window.values(channel);
        let [min, max] = sensor_window::range(values);
        let range = format!(
            "Low {}   High {}",
            status_view::measurement(min, channel.unit),
            status_view::measurement(max, channel.unit)
        );
        let source = clean(&channel.source);
        let name = clean(&channel.key);
        let title = if detail.width >= 88 {
            format!("  {name}   /   {source}")
        } else {
            format!("  {name}")
        };
        frame.render_widget(Block::new().style(self.panel), detail);
        frame.render_widget(Line::styled(title, self.accent), row(detail, 0));
        frame.render_widget(
            Line::styled(format!("  {range}"), self.quiet),
            row(detail, 1),
        );
        let plot = detail.width - 4;
        if values.is_empty() {
            return;
        }
        let graph = Rect::new(
            detail.x + 2,
            detail.y + 2,
            plot,
            detail.height.saturating_sub(5).max(1),
        );
        let points = bins(values, plot);
        let bars = graph_rows(&points, graph.height);
        let pos = ((index + 1) * usize::from(plot)).div_ceil(values.len()) - 1;
        for (y, bar) in (0..).zip(bars) {
            frame.render_widget(Line::styled(bar, self.accent), row(graph, y));
        }
        if detail.height > 3 {
            frame.render_widget(
                Line::styled(format!("  {:pos$}▲", ""), self.good),
                row(detail, detail.height - 3),
            );
            let start = window.times[0].local_in(zone).time_of_day();
            let end = window.times[window.times.len() - 1]
                .local_in(zone)
                .time_of_day();
            frame.render_widget(
                Line::styled(format!("  {start}"), self.quiet),
                row(detail, detail.height - 2),
            );
            frame.render_widget(
                Line::styled(format!("{end}  "), self.quiet).right_aligned(),
                row(detail, detail.height - 2),
            );
        }
    }
    fn table(
        &self,
        frame: &mut Frame<'_>,
        table: Rect,
        window: &SensorWindow,
        channels: &[&Channel],
        selected: usize,
        index: usize,
    ) {
        let range = visible(selected, channels.len(), table.height - 1);
        let wide = table.width >= 86;
        let chart = match table.width {
            0..=57 => 0,
            58..=95 => 16,
            _ => 26,
        };
        let widths = [
            Constraint::Min(8),
            Constraint::Length(15),
            Constraint::Length(if wide { 14 } else { 0 }),
            Constraint::Length(if wide { 14 } else { 0 }),
            Constraint::Length(chart),
        ];
        let layout = Layout::horizontal(widths);
        let seconds = window.times.first().zip(window.times.last()).map_or_else(
            || "—".into(),
            |(start, end)| Age(end.since(*start)).to_string(),
        );
        let labels = [
            "  Sensor",
            "Reading",
            "Min",
            "Max",
            &format!("   {seconds}"),
        ];
        for (cell, label) in layout.split(row(table, 0)).iter().zip(labels) {
            let line = Line::styled(label, self.quiet);
            frame.render_widget(
                if label.starts_with(' ') {
                    line
                } else {
                    line.right_aligned()
                },
                *cell,
            );
        }
        for (y, number) in (1..).zip(range) {
            let sensor = channels[number];
            let values = window.values(sensor);
            let reading = values.get(index).copied().flatten();
            let band = row(table, y);
            let [name, now, low, high, trend] = layout.areas(band);
            let active = number == selected;
            let mark = if active { "› " } else { "  " };
            if active {
                frame.render_widget(Block::new().style(self.selected), band);
            }
            frame.render_widget(Line::raw(format!("{mark}{}", clean(&sensor.key))), name);
            let value = status_view::measurement(reading, sensor.unit);
            frame.render_widget(
                Line::styled(
                    value,
                    if active {
                        self.accent
                    } else {
                        Style::new().bold()
                    },
                )
                .right_aligned(),
                now,
            );
            if wide {
                let [min, max] = sensor_window::range(values);
                for (cell, value) in [(low, min), (high, max)] {
                    frame.render_widget(
                        Line::styled(status_view::measurement(value, sensor.unit), self.quiet)
                            .right_aligned(),
                        cell,
                    );
                }
            }
            if chart != 0 {
                let trace = status_view::sparkline(&bins(values, chart - 3));
                frame.render_widget(
                    Line::styled(trace, if active { self.accent } else { self.quiet })
                        .right_aligned(),
                    trend,
                );
            }
        }
    }
    fn incidents(&self, frame: &mut Frame<'_>, app: &mut Dashboard, area: Rect) {
        match &app.page {
            Page::Timeline(_) => self.sensors(frame, app, area),
            Page::Report(detail) => {
                let [head, text] = split(area, 1);
                let hint = if detail.samples.is_some() {
                    "Enter  Explore timeline"
                } else {
                    "No named timeline saved"
                };
                frame.render_widget(
                    Line::styled(format!("Incident #{}    {hint}", detail.id), self.accent),
                    head,
                );
                let lines: Vec<_> = detail
                    .report
                    .lines()
                    .map(|line| {
                        Line::styled(
                            clean(line),
                            if line.ends_with(':') {
                                self.accent
                            } else {
                                self.base
                            },
                        )
                    })
                    .collect();
                let report = Paragraph::new(lines).wrap(Wrap { trim: false });
                let max = report
                    .line_count(text.width)
                    .saturating_sub(usize::from(text.height));
                app.selected = app.selected.min(max);
                frame.render_widget(
                    report.scroll((u16::try_from(app.selected).unwrap_or(u16::MAX), 0)),
                    text,
                );
            }
            Page::List => {
                let rows = match &app.incidents {
                    None => return self.empty(frame, area, "Reading incidents…", ""),
                    Some(Err(error)) => {
                        return self.empty(frame, area, "Incident history unavailable", error);
                    }
                    Some(Ok(rows)) if rows.is_empty() => {
                        return self.empty(
                            frame,
                            area,
                            "No incidents recorded",
                            "Press r to check again.",
                        );
                    }
                    Some(Ok(rows)) => rows,
                };
                let [head, list] = split(area, 2);
                frame.render_widget(
                    Line::styled(
                        format!("Incident history   ·   {} newest first", rows.len()),
                        self.accent,
                    ),
                    head,
                );
                app.selected = app.selected.min(rows.len() - 1);
                let zone = reading::local_zone(app.zone.as_ref());
                for (i, n) in (0..).zip(visible(app.selected, rows.len(), list.height / 3)) {
                    let incident = &rows[n];
                    let rect = Rect::new(list.x, list.y + i * 3, list.width, 2);
                    if n == app.selected {
                        frame.render_widget(Block::new().style(self.selected), rect);
                    }
                    let when = incident.first.local_in(zone);
                    frame.render_widget(
                        Line::raw(format!("  #{}   {}   {when}", incident.id, incident.class))
                            .bold(),
                        row(rect, 0),
                    );
                    frame.render_widget(
                        Line::styled(format!("  {}", clean(&incident.summary)), self.quiet),
                        row(rect, 1),
                    );
                }
            }
        }
    }

    fn doctor(&self, frame: &mut Frame<'_>, app: &mut Dashboard, area: Rect) {
        let report = match &app.doctor {
            None => {
                return self.empty(
                    frame,
                    area,
                    "Checking crash readiness…",
                    "No settings will change.",
                );
            }
            Some(Err(error)) => return self.empty(frame, area, "Checks unavailable", error),
            Some(Ok(report)) => report,
        };
        let [head, list, detail] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(2),
            Constraint::Length((area.height / 3).clamp(4, 9)),
        ])
        .areas(area);
        let mut title = vec![Span::raw("Crash readiness  ").bold()];
        for verdict in [Verdict::Fail, Verdict::Warn, Verdict::Ok] {
            let count = report
                .checks
                .iter()
                .filter(|c| c.verdict == verdict)
                .count();
            title.push(Span::styled(
                format!("  {count} {verdict}"),
                self.verdict(verdict),
            ));
        }
        frame.render_widget(Line::from(title), head);
        let checks = &report.checks;
        app.selected = app.selected.min(checks.len().saturating_sub(1));
        for (y, n) in (0..).zip(visible(app.selected, checks.len(), list.height)) {
            let check = &checks[n];
            let line = Line::from(vec![
                Span::styled(
                    format!("  {:<6}", check.verdict),
                    self.verdict(check.verdict),
                ),
                Span::raw(format!("{:<24} ", check.name)),
                Span::styled(clean(&check.found), self.quiet),
            ]);
            self.item(frame, row(list, y), line, n == app.selected);
        }
        if let Some(check) = checks.get(app.selected) {
            let fix = check.fix.as_deref().unwrap_or("No action needed.");
            self.note(
                frame,
                detail,
                check.name,
                &format!("{}  {}", check.meaning, fix),
            );
        }
    }

    fn verdict(&self, verdict: Verdict) -> Style {
        match verdict {
            Verdict::Fail => self.bad,
            Verdict::Warn => self.warn,
            Verdict::Ok => self.good,
        }
    }

    fn settings(&self, frame: &mut Frame<'_>, app: &mut Dashboard, area: Rect) {
        let [head, list, detail] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(2),
            Constraint::Length((area.height / 3).clamp(4, 8)),
        ])
        .areas(area);
        let policy =
            updates::policy().map_or_else(|_| "unknown".to_owned(), |mode| mode.to_string());
        let status = if Tray::running() {
            "running"
        } else {
            "stopped"
        };
        let startup = match tray_action::enabled() {
            Ok(true) => "on",
            Ok(false) => "off",
            Err(_) => "unknown",
        };
        frame.render_widget(
            Line::styled(
                format!("Updates  {policy}    Tray  {status}    Sign-in  {startup}"),
                self.accent,
            ),
            head,
        );
        let settings = Setting::list();
        app.selected = app.selected.min(settings.len() - 1);
        for (y, i) in (0..).zip(visible(app.selected, settings.len(), list.height)) {
            let action = settings[i];
            let line = Line::from(vec![
                Span::raw(format!("  {:<35}", action.label())),
                Span::styled(action.command(), self.quiet),
            ]);
            self.item(frame, row(list, y), line, i == app.selected);
        }
        let setting = settings[app.selected];
        self.note(frame, detail, setting.command(), setting.description());
    }

    fn item(&self, frame: &mut Frame<'_>, area: Rect, line: Line<'_>, selected: bool) {
        let style = if selected { self.selected } else { self.base };
        frame.render_widget(Paragraph::new(line).style(style), area);
    }

    fn note(&self, frame: &mut Frame<'_>, area: Rect, title: &str, text: &str) {
        frame.render_widget(Block::new().style(self.panel), area);
        frame.render_widget(
            Line::styled(format!("  {title}"), self.accent),
            row(area, 0),
        );
        let body = Rect::new(area.x + 2, area.y + 1, area.width - 4, area.height - 1);
        frame.render_widget(Paragraph::new(clean(text)).wrap(Wrap { trim: true }), body);
    }

    fn empty(&self, frame: &mut Frame<'_>, area: Rect, title: &str, text: &str) {
        let mut lines = vec![Line::styled(clean(title), self.accent), Line::raw("")];
        for line in text.lines() {
            let style = if line.starts_with("blackbox ") {
                self.base.bold()
            } else {
                self.quiet
            };
            lines.push(Line::styled(clean(line), style));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), area);
    }

    fn help(&self, frame: &mut Frame<'_>, area: Rect) {
        self.empty(frame,area,"Keyboard shortcuts",
            "1–5    Open a tab     Tab / Shift+Tab    Next / previous\n↑ ↓    Select or scroll     PgUp PgDn    Jump ten rows\n/      Filter sensors       Esc          Go back\n← →    Step one sample      Shift+← →    Step ten\nSpace  Pause / resume       Enter        Open selection\nr      Reload checks or incidents        q  Quit\n\nCLI equivalents\nblackbox status   ·   sensors --channel cpu   ·   tail --all\nblackbox incidents   ·   show ID   ·   show ID --samples --all\nblackbox doctor --all   ·   update policy   ·   tray status");
    }
}

fn split(area: Rect, height: u16) -> [Rect; 2] {
    let [top, bottom] =
        Layout::vertical([Constraint::Length(height), Constraint::Min(0)]).areas(area);
    [top, bottom]
}

fn row(area: Rect, y: u16) -> Rect {
    Rect::new(area.x, area.y + y, area.width, 1)
}

fn clean(value: &str) -> String {
    value.replace(char::is_control, " ")
}

fn visible(selected: usize, total: usize, height: u16) -> Range<usize> {
    let height = usize::from(height);
    let start = selected
        .saturating_sub(height / 2)
        .min(total.saturating_sub(height));
    start..(start + height).min(total)
}

/// Keep short spikes visible when several frames share one screen column.
fn bins(values: &[Option<SampleReading>], width: u16) -> Vec<Option<f32>> {
    let width = usize::from(width);
    if values.is_empty() {
        return Vec::new();
    }
    (0..width)
        .map(|i| {
            let start = i * values.len() / width;
            let end = ((i + 1) * values.len() / width).max(start + 1);
            values[start..end]
                .iter()
                .flatten()
                .map(|r| r.value)
                .reduce(f32::max)
        })
        .collect()
}

fn graph_rows(points: &[Option<f32>], height: u16) -> Vec<String> {
    let readings = points.iter().flatten().copied();
    let low = readings.clone().fold(f32::INFINITY, f32::min);
    let high = readings.fold(f32::NEG_INFINITY, f32::max);
    let mut rows = vec![String::with_capacity(points.len()); usize::from(height)];
    let levels = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    for point in points {
        let fraction = point.map(|v| (v - low) / (high - low));
        for (y, line) in (0..height).zip(&mut rows) {
            let y = height - 1 - y;
            let ch = match fraction {
                None if y == 0 => '·',
                None => ' ',
                Some(_) if low >= high => {
                    if y == height / 2 {
                        '─'
                    } else {
                        ' '
                    }
                }
                Some(value) => {
                    let ticks = value * f32::from(height) * 8.0 - f32::from(y) * 8.0;
                    let level = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]
                        .partition_point(|&threshold| ticks > threshold);
                    levels[level.max(usize::from(y == 0))]
                }
            };
            line.push(ch);
        }
    }
    rows
}

impl Dashboard {
    fn hint(&self, width: u16) -> &'static str {
        if width < 77 {
            return "Tab Views  ↑↓ Move  Enter Open  ? Help  q Quit";
        }
        match self.page {
            Page::Timeline(_) => "←→ Step   ↑↓ Sensor   / Filter   Esc Back   ? Help   q Quit",
            Page::Report(_) => "↑↓ Scroll   Enter Timeline   Esc Back   ? Help   q Quit",
            Page::List => match self.tab {
                Tab::Overview | Tab::Sensors => {
                    "Tab Views   ↑↓ Move   / Filter   ←→ Step   Space Pause   ? Help   q Quit"
                }
                Tab::Incidents => "↑↓ Select   Enter Evidence   r Refresh   ? Help   q Quit",
                Tab::Doctor => "↑↓ Inspect   r Run checks again   ? Help   q Quit",
                Tab::Settings => "↑↓ Select   Enter Choose   Esc Cancel   ? Help   q Quit",
            },
        }
    }
}

impl Setting {
    pub(super) fn list() -> [Self; 9] {
        [
            Self::Check,
            Self::Install,
            Self::Policy(Policy::Off),
            Self::Policy(Policy::Notify),
            Self::Policy(Policy::Auto),
            Self::Tray(TrayAction::Start),
            Self::Tray(TrayAction::Stop),
            Self::Tray(TrayAction::Enable),
            Self::Tray(TrayAction::Disable),
        ]
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Check => "Check for updates",
            Self::Install => "Install verified update",
            Self::Policy(Policy::Off) => "Turn off startup checks",
            Self::Policy(Policy::Notify) => "Notify about new versions",
            Self::Policy(Policy::Auto) => "Install updates at startup",
            Self::Tray(TrayAction::Start) => "Show tray icon",
            Self::Tray(TrayAction::Stop) => "Hide tray icon",
            Self::Tray(TrayAction::Enable) => "Start tray at sign-in",
            Self::Tray(_) => "Disable tray at sign-in",
        }
    }

    fn command(self) -> &'static str {
        match self {
            Self::Check => "blackbox update check",
            Self::Install => "blackbox update install",
            Self::Policy(Policy::Off) => "blackbox update policy off",
            Self::Policy(Policy::Notify) => "blackbox update policy notify",
            Self::Policy(Policy::Auto) => "blackbox update policy auto",
            Self::Tray(TrayAction::Start) => "blackbox tray start",
            Self::Tray(TrayAction::Stop) => "blackbox tray stop",
            Self::Tray(TrayAction::Enable) => "blackbox tray enable",
            Self::Tray(_) => "blackbox tray disable",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Check => "Ask GitHub for the latest stable version. Nothing will be installed.",
            Self::Install => {
                "Verify the installer against the release workflow. Setup closes the dashboard and tray. Windows may ask for administrator access."
            }
            Self::Policy(Policy::Off) => {
                "Keep checks manual. You can still check or install from here."
            }
            Self::Policy(Policy::Notify) => {
                "Check GitHub at startup and tell you about new releases. You decide when to install."
            }
            Self::Policy(Policy::Auto) => {
                "On dashboard or tray startup, verify and install newer releases. Requires a setup installation and Windows approval."
            }
            Self::Tray(TrayAction::Enable) => {
                "Show the tray icon now and whenever you sign in. The recorder runs independently."
            }
            Self::Tray(TrayAction::Disable) => {
                "Hide the icon and stop launching it at sign-in. Recording continues."
            }
            Self::Tray(_) => {
                "Change the tray icon for this session. This leaves recording and sign-in settings alone."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use blackbox_core::{ChannelId, SampleReading};

    #[test]
    fn downsampling_retains_peaks_and_missing_columns() {
        let reading = |value| {
            Some(SampleReading {
                channel: ChannelId::from_raw(1),
                value,
                age_ms: 0,
            })
        };
        let samples = [reading(9.0), reading(1.0), None, None];
        let peaks = super::bins(&samples, 2);
        assert_eq!(peaks, vec![Some(9.0), None]);
        assert_eq!(super::graph_rows(&peaks, 1), vec!["─·"]);
        assert_eq!(
            super::graph_rows(&[Some(0.0), Some(1.0)], 2),
            vec![" █", "▁█"]
        );
    }
}
