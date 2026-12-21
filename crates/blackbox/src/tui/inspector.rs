use blackbox_core::TimeZone;
use blackbox_core::doctor::{DoctorCheck, Verdict};
use blackbox_core::incidents::{Incident, Span as Age};
use blackbox_win::{FileAccess, Tray};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize as _};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Padding, Paragraph, Wrap};

use super::dashboard::{Dashboard, Evidence, Page, Setting};
use super::screen::{self, Screen};
use crate::data_location::DataLocation;
use crate::tray_action::{self, TrayAction};
use crate::{reading, updates};

struct Inspector {
    list: Rect,
    detail: Rect,
    command: Rect,
}

fn hint(location: &DataLocation, action: &str, width: u16) -> String {
    if location.file_access() == FileAccess::Protected {
        return format!("blackbox {action}");
    }
    let dir = location.dir().to_str().unwrap_or_default();
    let command = format!(r#"blackbox --data-dir "{dir}" {action}"#);
    if dir.is_empty()
        || dir.ends_with('\\')
        || !dir
            .chars()
            .all(|c| c.is_alphanumeric() || r" .:\/_-'()".contains(c))
        || Line::raw(&command).width() > usize::from(width)
    {
        return format!("Use --data-dir with {action}");
    }
    command
}

impl Screen {
    fn inspector(&self, frame: &mut Frame<'_>, area: Rect) -> Inspector {
        let [list, panel] = if area.width >= 76 {
            let width = (area.width / 5 * 2).clamp(37, 52);
            Layout::horizontal([Constraint::Length(width), Constraint::Fill(1)])
                .spacing(1)
                .areas(area)
        } else {
            Layout::vertical([
                Constraint::Fill(1),
                Constraint::Length((area.height / 2).clamp(5, 16)),
            ])
            .areas(area)
        };
        let padding = if panel.height >= 14 {
            Padding::new(2, 2, 1, 1)
        } else {
            Padding::horizontal(1)
        };
        let block = Block::new().style(self.panel).padding(padding);
        let [detail, command] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
            .areas(block.inner(panel));
        frame.render_widget(block, panel);
        Inspector {
            list,
            detail,
            command,
        }
    }

    fn choice(&self, frame: &mut Frame<'_>, area: Rect, line: Line<'_>, selected: bool) {
        if selected {
            frame.render_widget(Block::new().style(self.selected), area);
            frame.render_widget(Line::styled("›", self.accent), area);
        }
        let [_, text] =
            Layout::horizontal([Constraint::Length(2), Constraint::Fill(1)]).areas(area);
        frame.render_widget(line, text);
    }

    pub(super) fn incidents(&self, frame: &mut Frame<'_>, app: &mut Dashboard, area: Rect) {
        match &app.page {
            Page::Timeline(_) => return self.sensors(frame, app, area),
            Page::Report(detail) => {
                app.selected = self.report(frame, area, detail, app.selected);
                return;
            }
            Page::List => {}
        }
        match &app.incidents {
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
            Some(Ok(_)) => {}
        }
        let rows = app.incident_rows();
        let selected = app.selected.min(rows.len().saturating_sub(1));
        let Some(incident) = rows.get(selected) else {
            return self.empty(
                frame,
                area,
                "No matching incidents",
                "Press / to search again or Esc to clear the filter.",
            );
        };
        let view = self.inspector(frame, area);
        let [head, list] = list_areas(view.list);
        frame.render_widget(Line::styled("Newest first", self.quiet), head);
        frame.render_widget(
            Line::styled(format!("{} / {}", selected + 1, rows.len()), self.quiet).right_aligned(),
            head,
        );
        let zone = reading::local_zone(app.zone.as_ref());
        let width = if list.width >= 44 { 16 } else { 10 };
        for (y, i) in (0..).zip(screen::visible(selected, rows.len(), list.height)) {
            let entry = rows[i];
            let time = entry.first.local_in(zone).to_string();
            let line = Line::from(vec![
                Span::styled(format!("{time:.width$}  "), self.quiet),
                Span::raw(entry.class.to_string()),
            ]);
            self.choice(frame, screen::row(list, y), line, i == selected);
        }
        self.preview(frame, &view, incident, zone, &app.location);
        app.selected = selected;
    }

    fn preview(
        &self,
        frame: &mut Frame<'_>,
        view: &Inspector,
        incident: &Incident,
        zone: &dyn TimeZone,
        location: &DataLocation,
    ) {
        let mut lines = vec![
            Line::from(vec![
                Span::styled(format!("#{}  ", incident.id), self.accent),
                Span::raw(incident.class.to_string()).bold(),
            ]),
            Line::styled(incident.first.local_in(zone).to_string(), self.quiet),
        ];
        if view.detail.height >= 9 {
            if let Some(gap) = incident.gap {
                lines.push(Line::styled(format!("Gap  {}", Age(gap)), self.quiet));
            } else if incident.count > 1 {
                lines.push(Line::styled(
                    format!("{} events", incident.count),
                    self.quiet,
                ));
            }
            lines.push(Line::raw(""));
        }
        lines.push(Line::raw(screen::clean(&incident.summary)));
        if !incident.reasons.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::styled("Evidence", self.accent));
            lines.extend(
                incident
                    .reasons
                    .iter()
                    .map(|reason| Line::raw(screen::clean(reason))),
            );
        }
        if !incident.fingerprint.search.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::styled("Search terms", self.accent));
            lines.push(Line::raw(screen::clean(&incident.fingerprint.search)));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), view.detail);
        frame.render_widget(
            Line::styled(
                hint(
                    location,
                    &format!("show {}", incident.id),
                    view.command.width,
                ),
                self.quiet,
            ),
            view.command,
        );
    }

    fn report(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        detail: &Evidence,
        selected: usize,
    ) -> usize {
        let [head, text] = list_areas(area);
        let lines: Vec<_> = detail
            .report
            .lines()
            .map(|line| {
                let style = if line.ends_with(':') {
                    self.accent
                } else {
                    self.base
                };
                Line::styled(screen::clean(line), style)
            })
            .collect();
        let report = Paragraph::new(lines).wrap(Wrap { trim: false });
        let total = report.line_count(text.width);
        let offset = selected.min(total.saturating_sub(usize::from(text.height)));
        let timeline = if detail.samples.is_some() {
            "Timeline saved"
        } else {
            "No saved timeline"
        };
        let heading = format!("Incident #{}   {timeline}", detail.id);
        let position = format!("{} / {total}", offset + 1);
        let show_position = total > usize::from(text.height);
        let heading = if show_position && heading.len() + position.len() >= usize::from(head.width)
        {
            timeline.to_owned()
        } else {
            heading
        };
        frame.render_widget(Line::styled(heading, self.accent), head);
        if show_position {
            frame.render_widget(Line::styled(position, self.quiet).right_aligned(), head);
        }
        frame.render_widget(
            report.scroll((u16::try_from(offset).unwrap_or(u16::MAX), 0)),
            text,
        );
        offset
    }

    pub(super) fn doctor(&self, frame: &mut Frame<'_>, app: &mut Dashboard, area: Rect) {
        let checks = match &app.doctor {
            None => {
                return self.empty(
                    frame,
                    area,
                    "Checking crash readiness…",
                    "No settings will change.",
                );
            }
            Some(Err(error)) => return self.empty(frame, area, "Checks unavailable", error),
            Some(Ok(report)) => &report.checks,
        };
        app.selected = app.selected.min(checks.len().saturating_sub(1));
        let Some(check) = checks.get(app.selected) else {
            return self.empty(frame, area, "No checks returned", "Press r to check again.");
        };
        let view = self.inspector(frame, area);
        let [head, list] = list_areas(view.list);
        let mut title = vec![Span::raw("Readiness").bold()];
        for verdict in [Verdict::Fail, Verdict::Warn, Verdict::Ok] {
            let count = checks.iter().filter(|c| c.verdict == verdict).count();
            title.push(Span::styled(
                format!("  {count} {verdict}"),
                self.verdict(verdict),
            ));
        }
        frame.render_widget(Line::from(title), head);
        for (y, i) in (0..).zip(screen::visible(app.selected, checks.len(), list.height)) {
            let item = &checks[i];
            let line = Line::from(vec![
                Span::styled(format!("{:<6}", item.verdict), self.verdict(item.verdict)),
                Span::raw(item.name),
            ]);
            self.choice(frame, screen::row(list, y), line, i == app.selected);
        }
        self.doctor_detail(frame, &view, check, &app.location);
    }

    fn verdict(&self, verdict: Verdict) -> Style {
        match verdict {
            Verdict::Fail => self.bad,
            Verdict::Warn => self.warn,
            Verdict::Ok => self.good,
        }
    }

    fn doctor_detail(
        &self,
        frame: &mut Frame<'_>,
        view: &Inspector,
        check: &DoctorCheck,
        location: &DataLocation,
    ) {
        let mut lines = Vec::new();
        if view.detail.height >= 8 {
            lines.push(Line::styled(check.name, self.accent));
        }
        lines.push(Line::raw(screen::clean(&check.found)).bold());
        if view.detail.height >= 10 {
            lines.push(Line::raw(""));
        }
        lines.push(Line::raw(screen::clean(&check.meaning)));
        let explanation = Paragraph::new(lines).wrap(Wrap { trim: true });
        let used = explanation.line_count(view.detail.width);
        frame.render_widget(explanation, view.detail);
        let command = hint(location, "doctor --all", view.command.width);
        if let Some(fix) = &check.fix {
            let fix = Paragraph::new(vec![
                Line::styled("Suggested fix", self.accent),
                Line::raw(screen::clean(fix)),
            ])
            .wrap(Wrap { trim: true });
            let height = usize::from(view.detail.height);
            if used + 1 + fix.line_count(view.detail.width) <= height {
                let [_, area] = Layout::vertical([
                    Constraint::Length(u16::try_from(used + 1).unwrap_or(u16::MAX)),
                    Constraint::Fill(1),
                ])
                .areas(view.detail);
                frame.render_widget(fix, area);
            }
        }
        frame.render_widget(Line::styled(command, self.quiet), view.command);
    }

    pub(super) fn settings(&self, frame: &mut Frame<'_>, app: &mut Dashboard, area: Rect) {
        let view = self.inspector(frame, area);
        let settings = Setting::list();
        app.selected = app.selected.min(settings.len() - 1);
        let setting = settings[app.selected];
        let grouped = view.list.height >= 13;
        let unknown = if grouped { "unknown" } else { "?" };
        let policy = updates::policy().map_or_else(|_| unknown.to_owned(), |mode| mode.to_string());
        let tray = if Tray::running() { "on" } else { "off" };
        let startup = match tray_action::enabled() {
            Ok(true) => "on",
            Ok(false) => "off",
            Err(_) => unknown,
        };
        let group = |action: Setting| match action {
            Setting::Check | Setting::Install => ("Updates", env!("CARGO_PKG_VERSION")),
            Setting::Policy(_) => ("Startup checks", policy.as_str()),
            Setting::Tray(TrayAction::Enable | TrayAction::Disable) => ("Tray at sign-in", startup),
            Setting::Tray(
                TrayAction::Start | TrayAction::Stop | TrayAction::Status | TrayAction::Host,
            ) => ("Tray icon", tray),
        };
        let mut previous = None;
        let mut y = 0;
        if !grouped {
            let state = format!("Updates {policy}  Tray {tray}  Sign-in {startup}");
            frame.render_widget(Line::styled(state, self.quiet), screen::row(view.list, y));
            y += 1;
        }
        for i in screen::visible(app.selected, settings.len(), view.list.height - 1) {
            let (name, state) = group(settings[i]);
            if grouped && previous != Some(name) {
                if y > 0 && view.list.height >= 16 {
                    y += 1;
                }
                frame.render_widget(
                    Line::from(vec![
                        Span::raw(name).bold(),
                        Span::styled(format!("   {state}"), self.quiet),
                    ]),
                    screen::row(view.list, y),
                );
                previous = Some(name);
                y += 1;
            }
            self.choice(
                frame,
                screen::row(view.list, y),
                Line::raw(settings[i].label()),
                i == app.selected,
            );
            y += 1;
        }
        let mut lines = Vec::new();
        if view.detail.height >= 7 {
            lines.push(Line::styled(setting.label(), self.accent));
            lines.push(Line::raw(""));
        }
        lines.push(Line::raw(setting.description()));
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), view.detail);
        frame.render_widget(Line::styled(setting.command(), self.quiet), view.command);
    }
}

fn list_areas(area: Rect) -> [Rect; 2] {
    Layout::vertical([
        Constraint::Length(if area.height >= 14 { 2 } else { 1 }),
        Constraint::Fill(1),
    ])
    .areas(area)
}

#[cfg(test)]
mod tests {
    use blackbox_core::doctor::{DoctorCheck, Verdict};
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Cell;
    use ratatui::{Frame, Terminal};

    use super::{Evidence, Screen};
    use crate::data_location::{DataLocation, DataUse};

    #[test]
    fn recording_hints_preserve_explicit_paths_and_never_offer_a_truncated_command() {
        let location =
            DataLocation::resolve(Some(r".\user's capture".into()), DataUse::Read).unwrap();
        assert_eq!(
            super::hint(&location, "show 7", 80),
            r#"blackbox --data-dir ".\user's capture" show 7"#
        );
        assert_eq!(
            super::hint(&location, "show 7", 32),
            "Use --data-dir with show 7"
        );
        for path in [r".\$HOME", r"%TEMP%", r".\capture\", r".\a`b"] {
            let dir = DataLocation::resolve(Some(path.into()), DataUse::Read).unwrap();
            assert_eq!(
                super::hint(&dir, "show 7", 80),
                "Use --data-dir with show 7"
            );
        }
    }

    fn draw([width, height]: [u16; 2], render: impl FnOnce(&Screen, &mut Frame<'_>)) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let color = false;
        terminal
            .draw(|frame| render(&Screen::new(color), frame))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(Cell::symbol)
            .collect()
    }

    #[test]
    fn end_of_report_stays_reachable_when_lines_wrap() {
        let detail = Evidence {
            id: 7,
            report: format!("Start\n{}\nFinal\x1bevent", "observation ".repeat(40)),
            samples: None,
        };
        let page = draw([42, 9], |screen, frame| {
            let area = frame.area();
            screen.report(frame, area, &detail, usize::MAX);
        });
        assert!(page.contains("No saved timeline"), "{page}");
        assert!(page.contains("Final event"), "{page}");
        assert!(!page.contains("Start"), "{page}");
    }

    #[test]
    fn doctor_only_shows_a_fix_that_fits_in_full() {
        let check = DoctorCheck {
            name: "Recorder",
            verdict: Verdict::Warn,
            found: "service\tstopped".into(),
            meaning: "No new samples.".into(),
            fix: Some("Start the service and confirm that the recorder saves new readings.".into()),
            changes: Vec::new(),
        };
        let render = |screen: &Screen, frame: &mut Frame<'_>| {
            let area = frame.area();
            let view = screen.inspector(frame, area);
            let location = DataLocation::resolve(None, DataUse::Read).unwrap();
            screen.doctor_detail(frame, &view, &check, &location);
        };
        let wide = draw([110, 24], render);
        assert!(wide.contains("service stopped"), "{wide}");
        assert!(wide.contains("Start the service"), "{wide}");
        assert!(wide.contains("readings."), "{wide}");
        let narrow = draw([42, 9], render);
        assert!(narrow.contains("No new samples."), "{narrow}");
        assert!(!narrow.contains("Start the service"), "{narrow}");
        assert!(narrow.contains("blackbox doctor --all"), "{narrow}");
    }
}
