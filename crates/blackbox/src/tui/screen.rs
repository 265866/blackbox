use std::ops::Range;

use blackbox_core::incidents::Span as Age;
use blackbox_core::{Channel, SampleReading, SystemClock, TimeZone, WriterPresence};

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize as _};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};

use super::dashboard::{Dashboard, Page, Setting, TABS, Tab};
use crate::sensor_window::SensorWindow;
use crate::tray_action::TrayAction;
use crate::updates::Policy;
use crate::{reading, sensor_window, status_view};

pub(super) struct Screen {
    pub(super) ocean: Style,
    pub(super) base: Style,
    pub(super) panel: Style,
    pub(super) selected: Style,
    pub(super) accent: Style,
    pub(super) quiet: Style,
    pub(super) good: Style,
    pub(super) warn: Style,
    pub(super) bad: Style,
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
            style(219, 232, 244).bg(Color::Rgb(10, 17, 27))
        } else {
            Style::new()
        };
        let panel = if color {
            base.bg(Color::Rgb(15, 28, 43))
        } else {
            base
        };
        let selected = if color {
            base.bg(Color::Rgb(23, 52, 76)).bold()
        } else {
            base.reversed()
        };
        Self {
            base,
            panel,
            selected,

            ocean: style(96, 167, 236),
            accent: style(117, 211, 244).bold(),
            quiet: style(146, 169, 191),
            good: style(91, 208, 183).bold(),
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
        let rail = if area.width >= 60 { 15 } else { 0 };
        let [sidebar, main] =
            Layout::horizontal([Constraint::Length(rail), Constraint::Min(1)]).areas(area);
        if rail > 0 {
            self.sidebar(frame, app, sidebar);
        }
        let [_, header, _, body, notice, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(main);
        self.header(frame, app, header, rail);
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
        let hint = app.hint(main.width);
        let text = if let Some(setting) = app.pending {
            format!("{}?", setting.label())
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
            Paragraph::new(self.shortcuts(hint, main.width)).style(self.base),
            footer,
        );
    }

    fn shortcuts(&self, hint: &str, width: u16) -> Line<'static> {
        let mut spans = vec![Span::raw("  ")];
        let mut remaining = usize::from(width).saturating_sub(2);
        for pair in hint.split("   ") {
            let Some((key, label)) = pair.split_once(' ') else {
                continue;
            };
            let count = pair.chars().count();
            if count > remaining {
                continue;
            }
            spans.push(Span::styled(key.to_owned(), self.accent));
            spans.push(Span::styled(format!(" {label}   "), self.quiet));
            remaining = remaining.saturating_sub(count + 3);
        }
        Line::from(spans)
    }

    fn header(&self, frame: &mut Frame<'_>, app: &Dashboard, header: Rect, rail: u16) {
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
        let mut brand = vec![Span::raw("  ")];
        if rail == 0 {
            brand.push(Span::styled(app.tab.name(), self.accent));
        } else if let Some(Ok(live)) = &app.live {
            brand.push(Span::styled(live.session.clone(), self.quiet));
        } else {
            brand.push(Span::styled("Windows crash recorder", self.quiet));
        }
        let width = u16::try_from(state.len() + 4).unwrap_or(header.width);
        let [session, status] =
            Layout::horizontal([Constraint::Min(1), Constraint::Length(width)]).areas(header);
        frame.render_widget(Line::from(brand), session);
        frame.render_widget(
            Line::styled(format!("● {state}  "), tone).right_aligned(),
            status,
        );
    }

    fn sidebar(&self, frame: &mut Frame<'_>, app: &Dashboard, rail: Rect) {
        frame.render_widget(Block::new().style(self.panel), rail);
        frame.render_widget(Line::styled("  blackbox", self.accent), row(rail, 1));
        let top = if rail.height < 17 { 3 } else { 4 };
        for (i, tab) in (0..).zip(TABS) {
            let active = tab == app.tab;
            let style = if active { self.accent } else { self.quiet };
            let mark = if active { "▎ " } else { "  " };
            frame.render_widget(
                Line::styled(format!("{mark}{}", tab.name()), style),
                row(rail, top + i * 2),
            );
        }
        frame.render_widget(
            Line::styled(concat!("  v", env!("CARGO_PKG_VERSION")), self.quiet),
            row(rail, rail.height - 1),
        );
    }

    pub(super) fn sensors(&self, frame: &mut Frame<'_>, app: &mut Dashboard, area: Rect) {
        let Some(window) = app.window() else {
            if let Some(Err(reason)) = &app.live {
                self.empty(
                    frame,
                    area,
                    reason,
                    r"To try a short recording, run these commands in a writable folder.

blackbox run --data-dir .\capture --duration 10
blackbox tui --data-dir .\capture

To record at startup, run blackbox install as administrator.",
                );
            } else {
                self.empty(frame, area, "Opening the recording…", "");
            }
            return;
        };
        let channels = app.channels();
        let selected = app.selected.min(channels.len().saturating_sub(1));
        let Some(channel) = channels.get(selected) else {
            self.empty(
                frame,
                area,
                "No matching sensors",
                "Press / to search again or Esc to clear the filter.",
            );
            return;
        };
        let index = app
            .cursor
            .unwrap_or(usize::MAX)
            .min(window.times.len().saturating_sub(1));
        let height = if app.expanded {
            area.height
        } else if area.height < 15 {
            4
        } else {
            let desired = area
                .height
                .saturating_sub(u16::try_from(channels.len()).unwrap_or(u16::MAX))
                .saturating_sub(2);
            desired.clamp(7, area.height.saturating_sub(7).min(16))
        };
        let [detail, _, table] = Layout::vertical([
            Constraint::Length(height),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .areas(area);
        let zone = reading::local_zone(app.zone.as_ref());
        self.detail(frame, detail, window, channel, index, zone);
        if !app.expanded {
            self.table(frame, table, window, &channels, selected, app);
        }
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
        let reading = values.get(index).copied().flatten();
        let title = clean(&channel.key);
        let value = status_view::measurement(reading, channel.unit);
        let time = window.times.get(index).map_or_else(
            || "No sample yet".into(),
            |t| t.local_in(zone).time_of_day(),
        );
        frame.render_widget(Block::new().style(self.panel), detail);
        let inset = Rect::new(detail.x + 2, detail.y, detail.width - 4, detail.height);
        let spacious = detail.width >= 70 && detail.height >= 7;
        let top = u16::from(spacious);
        let [key, clock] =
            Layout::horizontal([Constraint::Min(1), Constraint::Length(14)]).areas(row(inset, top));
        let mut spans = vec![Span::raw(title).bold()];
        if spacious {
            spans.push(Span::styled(
                format!("   {}", clean(&channel.source)),
                self.quiet,
            ));
        }
        frame.render_widget(Line::from(spans), key);
        frame.render_widget(Line::styled(time, self.quiet).right_aligned(), clock);
        let [min, max] = sensor_window::range(values);
        let mut metrics = Line::from(Span::styled(value, self.accent));
        if inset.width >= 52 {
            metrics.push_span(Span::styled(
                format!(
                    "    Low {}   High {}",
                    status_view::measurement(min, channel.unit),
                    status_view::measurement(max, channel.unit)
                ),
                self.quiet,
            ));
        }
        frame.render_widget(metrics, row(inset, top + 1));
        if values.is_empty() {
            return;
        }
        let graph_top = top + 2 + u16::from(detail.height >= 9);
        let graph = Rect::new(
            inset.x,
            inset.y + graph_top,
            inset.width,
            detail.height - graph_top - 1,
        );
        self.graph(frame, graph, values);
        let span = Age(window.times[values.len() - 1].since(window.times[0]));
        let axis = row(inset, detail.height - 1);
        let start = window.times[0].local_in(zone).time_of_day();
        let end = window.times[values.len() - 1].local_in(zone).time_of_day();
        if graph.height >= 2 {
            frame.render_widget(Line::from(Span::styled(start, self.quiet)), axis);
            frame.render_widget(
                Line::from(Span::styled(span.to_string(), self.quiet)).centered(),
                axis,
            );
            frame.render_widget(
                Line::from(Span::styled(end, self.quiet)).right_aligned(),
                axis,
            );
        }
        if index + 1 < values.len() {
            let pos = ((index + 1) * usize::from(graph.width)).div_ceil(values.len()) - 1;
            let x = inset.x + u16::try_from(pos).unwrap_or(0);
            let cursor = Rect::new(x, graph.y, 1, graph.height);
            frame.render_widget(Block::new().style(self.selected.patch(self.accent)), cursor);
            if graph.height < 2 {
                frame.render_widget(Line::styled("▲", self.accent), Rect::new(x, axis.y, 1, 1));
            }
        }
    }

    fn graph(&self, frame: &mut Frame<'_>, graph: Rect, values: &[Option<SampleReading>]) {
        let points = bins(values, graph.width);
        let bars = graph_rows(&points, graph.height);
        for (y, bar) in (0..).zip(bars) {
            let shade = if self.ocean.fg.is_some() {
                let depth =
                    u8::try_from(110 * u32::from(y) / u32::from(graph.height)).unwrap_or(110);
                Style::new().fg(Color::Rgb(103 - depth / 2, 206 - depth, 246 - depth))
            } else {
                self.ocean
            };
            for (x, ch) in (graph.x..).zip(bar.chars()) {
                let cell = &mut frame.buffer_mut()[(x, graph.y + y)];
                if let ('▁'..='█', Some(Color::Rgb(r, g, b)), Some(Color::Rgb(br, bg, bb))) =
                    (ch, shade.fg, self.panel.bg)
                {
                    let coverage = u32::from(ch) - u32::from('▁') + 1;
                    let mix = |base: u8, ink: u8| {
                        u8::try_from(
                            (u32::from(ink) * coverage + u32::from(base) * (8 - coverage)) / 8,
                        )
                        .unwrap_or(ink)
                    };
                    cell.set_char(' ')
                        .set_bg(Color::Rgb(mix(br, r), mix(bg, g), mix(bb, b)));
                } else {
                    cell.set_char(ch).set_style(shade);
                }
            }
        }
    }

    fn table(
        &self,
        frame: &mut Frame<'_>,
        table: Rect,
        window: &SensorWindow,
        channels: &[&Channel],
        selected: usize,
        app: &Dashboard,
    ) {
        let index = app
            .cursor
            .unwrap_or_else(|| window.times.len().saturating_sub(1));
        let overview = app.tab == Tab::Overview;
        let title = match &app.page {
            Page::Timeline(e) => format!("Incident #{}  /  Timeline", e.id),
            _ if overview => "At a glance".to_owned(),
            _ => "All sensors".to_owned(),
        };
        let range = visible(selected, channels.len(), table.height.saturating_sub(1));
        let wide = table.width >= 70;
        let extra = if wide { 14 } else { 0 };
        let layout = Layout::horizontal([
            Constraint::Min(8),
            Constraint::Length(14),
            Constraint::Length(extra),
            Constraint::Length(extra),
        ]);
        let header = if overview {
            format!("  {title}")
        } else {
            format!("  {title}   {} / {}", selected + 1, channels.len())
        };
        let [name, now, low, high] = layout.areas(row(table, 0));
        frame.render_widget(Line::styled(header, self.quiet), name);
        for (cell, label) in [(now, "Reading"), (low, "Low"), (high, "High")] {
            frame.render_widget(Line::styled(label, self.quiet).right_aligned(), cell);
        }
        let mut group = String::new();
        for (y, number) in (1..).zip(range) {
            let sensor = channels[number];
            let values = window.values(sensor);
            let reading = values.get(index).copied().flatten();
            let band = row(table, y);
            let [name, now, low, high] = layout.areas(band);
            let active = number == selected;
            let mark = if active { "› " } else { "  " };
            if active {
                frame.render_widget(Block::new().style(self.selected), band);
            }
            let key = clean(&sensor.key);
            let label = if overview {
                let (prefix, rest) = key.split_once('.').unwrap_or(("", &key));
                let section = if prefix == group {
                    String::new()
                } else {
                    prefix.clone_into(&mut group);
                    prefix.to_uppercase()
                };
                format!("{section:<9} {}", rest.replace(['.', '_'], " "))
            } else {
                key
            };
            frame.render_widget(Line::raw(format!("{mark}{label}")), name);
            let tone = if active {
                self.accent
            } else {
                Style::new().bold()
            };
            frame.render_widget(
                Line::styled(status_view::measurement(reading, sensor.unit), tone).right_aligned(),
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
        }
    }

    pub(super) fn empty(&self, frame: &mut Frame<'_>, area: Rect, title: &str, text: &str) {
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
        let rows = [
            ("Tab / Shift", "Next / previous view"),
            ("1–5", "Jump to a view"),
            ("↑ ↓  or  k j", "Select a row or scroll"),
            ("Enter", "Open selection"),
            ("/", "Filter sensors or incidents"),
            ("← →", "Step through samples"),
            ("Shift ← →", "Step ten samples"),
            ("Space", "Pause or resume"),
            ("e", "Expand or restore chart"),
            ("r", "Refresh incidents or checks"),
            ("Esc", "Go back or clear a filter"),
            ("q", "Quit the dashboard"),
        ];
        let mut lines = vec![Line::raw("Keyboard shortcuts").bold()];
        if area.height >= 14 {
            lines.push(Line::raw(""));
        }
        for (key, hint) in rows {
            lines.push(Line::from(vec![
                Span::styled(format!("{key:<14}"), self.accent),
                Span::raw(hint),
            ]));
        }
        if area.height >= 20 {
            lines.extend([
                Line::raw(""),
                Line::raw("From the command line").bold(),
                Line::styled("blackbox sensors --channel cpu", self.quiet),
                Line::styled("blackbox incidents --filter WHEA", self.quiet),
                Line::styled("blackbox show ID --samples --all", self.quiet),
                Line::styled("blackbox doctor --all", self.quiet),
            ]);
        }
        frame.render_widget(Paragraph::new(lines), area);
    }
}

pub(super) fn row(area: Rect, y: u16) -> Rect {
    Rect::new(area.x, area.y + y, area.width, 1)
}

pub(super) fn clean(value: &str) -> String {
    value.replace(char::is_control, " ")
}

pub(super) fn visible(selected: usize, total: usize, height: u16) -> Range<usize> {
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

impl Tab {
    fn name(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Sensors => "Sensors",
            Self::Incidents => "Incidents",
            Self::Doctor => "Doctor",
            Self::Settings => "Settings",
        }
    }
}

impl Dashboard {
    fn hint(&self, width: u16) -> &'static str {
        if self.help {
            return "Esc Close help";
        }
        if self.pending.is_some() {
            return "y Confirm   Esc Cancel";
        }
        if self.searching {
            return "Enter Apply   Esc Clear";
        }
        if self.expanded {
            return "e Restore   ←→ Step   ↑↓ Sensor   ? Help   q Quit";
        }
        if width < 64 {
            return match self.page {
                Page::Timeline(_) => "←→ Step   / Filter   Esc Back   ? Help",
                Page::Report(_) => "↑↓ Scroll   Esc Back   ? Help   q Quit",
                Page::List => match self.tab {
                    Tab::Overview | Tab::Sensors => "/ Filter   Space Pause   ? Help   q Quit",
                    Tab::Incidents => "/ Filter   Enter Open   ? Help   q Quit",
                    Tab::Doctor => "↑↓ Move   r Refresh   ? Help   q Quit",
                    Tab::Settings => "↑↓ Move   Enter Choose   ? Help   q Quit",
                },
            };
        }
        match self.page {
            Page::Timeline(_) => {
                "←→ Step   ↑↓ Sensor   / Filter   e Expand   Esc Back   ? Help   q Quit"
            }
            Page::Report(ref detail) if detail.samples.is_none() => {
                "↑↓ Scroll   Esc Back   ? Help   q Quit"
            }
            Page::Report(_) => "↑↓ Scroll   Enter Timeline   Esc Back   ? Help   q Quit",
            Page::List => match self.tab {
                Tab::Overview | Tab::Sensors if self.cursor.is_some() => {
                    "Space Resume   ←→ Step   ↑↓ Sensor   e Expand   ? Help   q Quit"
                }
                Tab::Overview | Tab::Sensors => {
                    "↑↓ Select   / Filter   Space Pause   e Expand   ? Help   q Quit"
                }
                Tab::Incidents => {
                    "↑↓ Select   / Filter   Enter Evidence   r Refresh   ? Help   q Quit"
                }
                Tab::Doctor => "↑↓ Inspect   r Refresh   ? Help   q Quit",
                Tab::Settings => "↑↓ Select   Enter Choose   ? Help   q Quit",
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

    pub(super) fn command(self) -> &'static str {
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

    pub(super) fn description(self) -> &'static str {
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
