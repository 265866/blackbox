//! Interactive recorder dashboard. All terminal state stays on the input thread.

use std::cmp::Reverse;
use std::error::Error;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::thread::Builder;
use std::time::{Duration, Instant};
use std::{io, mem, thread};

use blackbox_core::doctor::DoctorReport;
use blackbox_core::incidents::{Incident, IncidentReport, Store, StoreAccess};
use blackbox_core::{Channel, TailOptions};
use blackbox_win::LocalZone;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::terminal::{self, EnterAlternateScreen};

use super::screen::Screen;
use crate::data_location::{DataLocation, DataUse};
use crate::sensor_window::{Recording, SensorWindow};
use crate::status_view::StatusView;
use crate::tray_action::{self, TrayAction};
use crate::updates::{self, Outcome, Policy};
use crate::{doctoring, incident_reading, reading};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    Overview,
    Sensors,
    Incidents,
    Doctor,
    Settings,
}

pub(super) const TABS: [Tab; 5] = [
    Tab::Overview,
    Tab::Sensors,
    Tab::Incidents,
    Tab::Doctor,
    Tab::Settings,
];

pub(super) struct Evidence {
    pub(super) id: i64,
    pub(super) report: String,
    pub(super) samples: Option<SensorWindow>,
}

pub(super) enum Page {
    List,
    Report(Evidence),
    Timeline(Evidence),
}

enum Message {
    Live(Result<Recording, String>),
    Incidents(Result<Vec<Incident>, String>),
    Evidence {
        id: i64,
        result: Result<Evidence, String>,
    },
    Doctor(Result<DoctorReport, String>),
    Startup(Result<Outcome, String>),
    Update(Result<Outcome, String>),
    Tray(Result<String, String>),
}

pub(super) struct Dashboard {
    pub(super) tab: Tab,
    pub(super) page: Page,
    pub(super) location: DataLocation,
    pub(super) zone: Option<LocalZone>,
    pub(super) live: Option<Result<Recording, String>>,
    pub(super) incidents: Option<Result<Vec<Incident>, String>>,
    pub(super) doctor: Option<Result<DoctorReport, String>>,
    pub(super) selected: usize,
    incident_row: usize,
    pub(super) cursor: Option<usize>,
    pub(super) filter: String,
    incident_filter: String,
    pub(super) expanded: bool,
    pub(super) searching: bool,
    pub(super) help: bool,
    pub(super) notice: String,
    pub(super) pending: Option<Setting>,
    pub(super) job: Option<&'static str>,
    pub(super) loading_detail: Option<i64>,
    loading: Vec<Tab>,
    events: Sender<Message>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Setting {
    Policy(Policy),
    Check,
    Install,
    Tray(TrayAction),
}

impl Dashboard {
    fn new(tab: Tab, location: DataLocation, events: Sender<Message>) -> Self {
        Self {
            tab,
            page: Page::List,
            location,
            zone: LocalZone::current(),
            live: None,
            incidents: None,
            doctor: None,
            selected: 0,
            incident_row: 0,
            cursor: None,
            filter: String::new(),
            incident_filter: String::new(),
            expanded: false,
            searching: false,
            help: false,
            notice: String::new(),
            pending: None,
            job: None,
            loading_detail: None,
            loading: Vec::new(),
            events,
        }
    }

    fn switch(&mut self, tab: Tab) {
        self.tab = tab;
        self.loading_detail = None;
        self.page = Page::List;
        self.selected = 0;
        self.reset_cursor();
        self.refresh();
    }

    fn reset_cursor(&mut self) {
        self.expanded = false;
        self.cursor = None;
        self.filter.clear();
        self.searching = false;
    }

    fn refresh(&mut self) {
        let events = self.events.clone();
        let location = self.location.clone();
        match self.tab {
            Tab::Incidents if matches!(self.page, Page::List) => {
                if self.loading.contains(&self.tab) {
                    return;
                }
                self.loading.push(self.tab);
                self.incidents = None;
                thread::spawn(move || {
                    let result = Store::open(&location.database(), StoreAccess::Read)
                        .and_then(|store| store.incidents(None))
                        .map(|mut rows| {
                            rows.reverse();
                            rows
                        })
                        .map_err(|e| e.to_string());
                    post(&events, Message::Incidents(result));
                });
            }
            Tab::Doctor => {
                if self.loading.contains(&self.tab) {
                    return;
                }
                self.loading.push(self.tab);
                self.doctor = None;
                thread::spawn(move || {
                    let result = doctoring::inputs(Some(location.dir().to_owned()))
                        .map(|inputs| {
                            let mut report = DoctorReport::of(&inputs);
                            report.checks.sort_by_key(|check| Reverse(check.verdict));
                            report
                        })
                        .map_err(|e| e.to_string());
                    post(&events, Message::Doctor(result));
                });
            }
            _ => {}
        }
    }

    pub(super) fn incident_rows(&self) -> Vec<&Incident> {
        let Some(Ok(rows)) = &self.incidents else {
            return Vec::new();
        };
        rows.iter()
            .filter(|row| self.filter.is_empty() || incident_reading::matches(row, &self.filter))
            .collect()
    }

    fn inspect(&mut self) {
        let Some(id) = self.incident_rows().get(self.selected).map(|row| row.id) else {
            return;
        };
        if self.loading_detail.is_some() {
            return;
        }
        self.loading_detail = Some(id);
        self.incident_row = self.selected;
        let path = self.location.database();
        let events = self.events.clone();
        thread::spawn(move || {
            let result = evidence(&path, id).map_err(|e| e.to_string());
            post(&events, Message::Evidence { id, result });
        });
    }

    fn receive(&mut self, message: Message) -> bool {
        match message {
            Message::Live(live) => {
                if self.cursor.is_none() || self.tab == Tab::Incidents {
                    self.live = Some(live);
                }
            }
            Message::Incidents(rows) => {
                self.loading.retain(|&tab| tab != Tab::Incidents);
                self.incidents = Some(rows);
            }
            Message::Doctor(report) => {
                self.loading.retain(|&tab| tab != Tab::Doctor);
                self.doctor = Some(report);
            }
            Message::Evidence { id, result } => {
                if self.loading_detail != Some(id) {
                    return false;
                }
                self.loading_detail = None;
                if self.tab == Tab::Incidents && matches!(self.page, Page::List) {
                    match result {
                        Ok(detail) => {
                            self.incident_filter = mem::take(&mut self.filter);
                            self.searching = false;
                            self.page = Page::Report(detail);
                            self.selected = 0;
                        }
                        Err(error) => self.notice = error,
                    }
                }
            }
            Message::Startup(result) => match result {
                Ok(Outcome::Installing(_)) => return true,
                Ok(Outcome::Message(message)) if !message.is_empty() => self.notice = message,
                Err(error) if self.notice.is_empty() => {
                    self.notice = format!("Update check: {error}");
                }
                _ => {}
            },
            Message::Update(result) => {
                self.job = None;
                self.notice = match result {
                    Ok(Outcome::Installing(_)) => return true,
                    Ok(Outcome::Message(message)) => message,
                    Err(error) => error,
                };
            }
            Message::Tray(result) => {
                self.job = None;
                self.notice = result.unwrap_or_else(|e| e);
            }
        }
        false
    }

    pub(super) fn window(&self) -> Option<&SensorWindow> {
        match &self.page {
            Page::Timeline(detail) => detail.samples.as_ref(),
            Page::List if matches!(self.tab, Tab::Overview | Tab::Sensors) => {
                self.live.as_ref()?.as_ref().ok().map(|live| &live.window)
            }
            _ => None,
        }
    }

    pub(super) fn channels(&self) -> Vec<&Channel> {
        let view = if self.tab == Tab::Overview {
            StatusView::Summary
        } else {
            StatusView::All
        };
        self.window()
            .map_or_else(Vec::new, |window| window.channels(view, &self.filter))
    }

    fn step(&mut self, amount: isize) {
        if let Some(window) = self.window() {
            let last = window.times.len().saturating_sub(1);
            self.cursor = Some(
                self.cursor
                    .unwrap_or(last)
                    .saturating_add_signed(amount)
                    .min(last),
            );
        }
    }

    fn enter(&mut self) {
        match self.tab {
            Tab::Settings => {
                let Some(setting) = Setting::list().get(self.selected).copied() else {
                    return;
                };
                if self.job.is_none() {
                    if setting == Setting::Check {
                        self.apply(setting);
                    } else {
                        self.pending = Some(setting);
                    }
                }
            }
            Tab::Incidents => match &self.page {
                Page::List => self.inspect(),
                Page::Report(detail) if detail.samples.is_some() => {
                    if let Page::Report(detail) = mem::replace(&mut self.page, Page::List) {
                        self.page = Page::Timeline(detail);
                        self.selected = 0;
                    }
                }
                _ => self.back(),
            },
            Tab::Overview => {
                let id = self.channels().get(self.selected).map(|c| c.id);
                self.tab = Tab::Sensors;
                self.selected = self
                    .channels()
                    .iter()
                    .position(|c| Some(c.id) == id)
                    .unwrap_or(0);
            }
            Tab::Sensors => self.pause(),
            Tab::Doctor => {}
        }
    }

    fn pause(&mut self) {
        if self.cursor.is_some() {
            self.cursor = None;
        } else {
            self.step(0);
        }
    }

    fn back(&mut self) {
        if self.expanded {
            self.expanded = false;
        } else if !self.filter.is_empty() {
            self.filter.clear();
            self.selected = 0;
        } else if self.cursor.is_some() {
            self.cursor = None;
        } else {
            match mem::replace(&mut self.page, Page::List) {
                Page::Timeline(detail) => {
                    self.page = Page::Report(detail);
                    self.selected = 0;
                }
                Page::Report(_) => {
                    self.selected = self.incident_row;
                    self.filter = mem::take(&mut self.incident_filter);
                }
                Page::List => self.notice.clear(),
            }
        }
    }

    fn apply(&mut self, setting: Setting) {
        let events = self.events.clone();
        self.notice.clear();
        self.job = Some(setting.label());
        thread::spawn(move || {
            let message = match setting {
                Setting::Policy(policy) => Message::Update(
                    updates::set_policy(policy)
                        .map(|()| Outcome::Message(format!("Startup updates: {policy}")))
                        .map_err(|e| e.to_string()),
                ),
                Setting::Check => Message::Update(updates::check().map_err(|e| e.to_string())),
                Setting::Install => Message::Update(updates::install().map_err(|e| e.to_string())),
                Setting::Tray(action) => {
                    Message::Tray(tray_action::apply(action).map_err(|e| e.to_string()))
                }
            };
            post(&events, message);
        });
    }

    fn key(&mut self, key: KeyEvent) -> bool {
        use KeyCode::{
            BackTab, Backspace, Char, Down, End, Enter, Esc, F, Home, Left, PageDown, PageUp,
            Right, Tab as NextTab, Up,
        };
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if control && key.code == Char('c') {
            return true;
        }
        if self.help {
            self.help = false;
        } else if let Some(setting) = self.pending.take() {
            if key.code == Char('y') {
                self.apply(setting);
            }
        } else if self.searching {
            match key.code {
                Esc => {
                    self.searching = false;
                    self.filter.clear();
                }
                Enter => self.searching = false,
                Backspace => {
                    self.filter.pop();
                }
                Char(c) if !c.is_control() && self.filter.len() < 128 => self.filter.push(c),
                _ => {}
            }
            self.selected = 0;
        } else {
            match key.code {
                Char('q') => return true,
                Char('?') | F(1) => self.help = true,
                Esc => self.back(),
                NextTab | BackTab => {
                    let index = TABS.iter().position(|&t| t == self.tab).unwrap_or(0);
                    let step = if key.code == BackTab {
                        TABS.len() - 1
                    } else {
                        1
                    };
                    self.switch(TABS[(index + step) % TABS.len()]);
                }
                Char(c @ '1'..='5') => self.switch(TABS[usize::from(c as u8 - b'1')]),
                Up | Char('k') => self.selected = self.selected.saturating_sub(1),
                Down | Char('j') => self.selected = self.selected.saturating_add(1),
                PageUp => self.selected = self.selected.saturating_sub(10),
                PageDown => self.selected = self.selected.saturating_add(10),
                Home => self.selected = 0,
                End => self.selected = usize::MAX,
                Left | Right => {
                    let count = if key.modifiers.contains(KeyModifiers::SHIFT) {
                        10
                    } else {
                        1
                    };
                    self.step(if key.code == Left { -count } else { count });
                }
                Char(' ') => self.pause(),
                Enter => self.enter(),
                Char('e') if self.window().is_some() => self.expanded = !self.expanded,
                Char('/')
                    if self.window().is_some()
                        || (self.tab == Tab::Incidents && matches!(self.page, Page::List)) =>
                {
                    self.expanded = false;
                    if self.tab == Tab::Overview {
                        self.tab = Tab::Sensors;
                    }
                    self.searching = true;
                    self.filter.clear();
                    self.selected = 0;
                }
                Char('r') => self.refresh(),
                _ => {}
            }
        }
        false
    }
}

fn post(events: &Sender<Message>, message: Message) {
    if events.send(message).is_err() {
        tracing::debug!("dashboard closed before the result arrived");
    }
}
fn evidence(path: &Path, id: i64) -> Result<Evidence, Box<dyn Error>> {
    let detail = Store::open(path, StoreAccess::Read)?
        .detail(id)?
        .ok_or("Incident is no longer available")?;
    let zone = LocalZone::current();
    let report = IncidentReport {
        detail: &detail,
        zone: reading::local_zone(zone.as_ref()),
        sample_options: &TailOptions::default(),
    }
    .with_width(72)
    .to_string();
    let samples = detail
        .catalog
        .filter(|_| !detail.frames.is_empty())
        .map(|catalog| SensorWindow::new(catalog, &detail.frames));
    Ok(Evidence {
        id,
        report,
        samples,
    })
}

struct Console;

impl Drop for Console {
    fn drop(&mut self) {
        ratatui::restore();
    }
}

pub(crate) fn run(data_dir: Option<PathBuf>, tab: Tab, color: bool) -> Result<(), Box<dyn Error>> {
    use ratatui::crossterm::{ExecutableCommand as _, SynchronizedUpdate as _};
    use std::io::IsTerminal as _;
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(
            "the dashboard needs an interactive terminal. Use blackbox status for plain output"
                .into(),
        );
    }
    let _lease = updates::session()?;
    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    let (events, inbox) = mpsc::channel();
    let (requests, reads) = mpsc::sync_channel(1);
    let output = events.clone();
    let source = location.clone();
    Builder::new().spawn(move || {
        let mut cache = None;
        while let Ok(()) = reads.recv() {
            let result = Recording::read(&source, &mut cache).map_err(|e| e.to_string());
            if result.is_err() {
                cache = None;
            }
            if output.send(Message::Live(result)).is_err() {
                break;
            }
        }
    })?;
    let mut app = Dashboard::new(tab, location, events.clone());
    app.refresh();
    Builder::new().spawn(move || {
        post(
            &events,
            Message::Startup(updates::startup().map_err(|e| e.to_string())),
        );
    })?;
    let screen = Screen::new(color);
    terminal::enable_raw_mode()?;
    let _console = Console;
    io::stdout().execute(EnterAlternateScreen)?;
    let output = BufWriter::with_capacity(128 * 1024, io::stdout());
    let mut terminal = Terminal::new(CrosstermBackend::new(output))?;
    let mut refresh = Instant::now();
    let mut dirty = true;
    loop {
        if Instant::now() >= refresh {
            if updates::installing() {
                break;
            }
            if (app.cursor.is_none() || app.tab == Tab::Incidents)
                && let Err(mpsc::TrySendError::Disconnected(())) = requests.try_send(())
            {
                return Err(io::Error::other("the recording reader stopped").into());
            }
            refresh = Instant::now() + Duration::from_secs(1);
        }
        for message in inbox.try_iter() {
            if app.receive(message) {
                return Ok(());
            }
            dirty = true;
        }
        if dirty {
            io::stdout().sync_update(|_| {
                terminal
                    .draw(|frame| screen.render(frame, &mut app))
                    .map(|_| ())
            })??;
            dirty = false;
        }
        if event::poll(Duration::from_millis(60))? {
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    let size = terminal.size()?;
                    if size.width < 46 || size.height < 14 {
                        if key.code == KeyCode::Char('q')
                            || (key.code == KeyCode::Char('c')
                                && key.modifiers.contains(KeyModifiers::CONTROL))
                        {
                            break;
                        }
                        continue;
                    }
                    if app.key(key) {
                        break;
                    }
                    dirty = true;
                }
                Event::Resize(_, _) => dirty = true,
                _ => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use blackbox_core::{
        Catalog, Channel, MonoNanos, Prominence, Sample, SampleFrame, SampleReading, Unit,
        UtcMicros, WriterPresence,
    };
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Cell;

    use super::*;

    fn samples() -> SensorWindow {
        let channel = Channel::new("cpu.package", Unit::Watts, "test", Prominence::Summary);
        let frames: Vec<_> = (0_u32..3)
            .map(|seq| SampleFrame {
                seq: u64::from(seq),
                session: 1,
                sample: Sample {
                    utc: UtcMicros::from_micros(i64::from(seq) * 100_000),
                    mono: MonoNanos::ZERO,
                    readings: vec![SampleReading {
                        channel: channel.id,
                        value: [1.0, 8.0, 3.0][seq as usize],
                        age_ms: 0,
                    }],
                },
            })
            .collect();
        SensorWindow::new(
            Catalog {
                channels: vec![channel],
                sources: Vec::new(),
            },
            &frames,
        )
    }

    fn app() -> Dashboard {
        let (events, _inbox) = mpsc::channel();
        let location =
            DataLocation::resolve(Some(PathBuf::from("recording")), DataUse::Read).unwrap();
        let mut app = Dashboard::new(Tab::Overview, location, events);
        app.live = Some(Ok(Recording {
            window: samples(),
            writer: WriterPresence::Writing,
            session: "Session 1".into(),
        }));
        app
    }

    fn press(app: &mut Dashboard, code: KeyCode) {
        assert!(
            !app.key(KeyEvent::new(code, KeyModifiers::NONE)),
            "unexpected quit"
        );
    }

    #[test]
    fn startup_checks_do_not_complete_a_settings_job() {
        let mut app = app();
        app.job = Some("Show tray icon");
        app.receive(Message::Startup(Ok(Outcome::Message(String::new()))));
        assert_eq!(app.job, Some("Show tray icon"));
        assert!(app.receive(Message::Startup(Ok(Outcome::Installing("Setup".into())))));
    }

    #[test]
    fn filtering_and_stepping_hold_the_display_until_resume() {
        let mut app = app();
        for c in "/CPU".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.tab, Tab::Sensors);
        assert_eq!(app.channels().len(), 1);
        press(&mut app, KeyCode::Left);
        assert_eq!(app.cursor, Some(1));
        app.receive(Message::Live(Err("reader unavailable".into())));
        assert!(app.window().is_some());
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(app.cursor, None);
        app.receive(Message::Live(Err("reader unavailable".into())));
        assert!(app.window().is_none());
    }

    #[test]
    fn an_incident_timeline_is_independent_of_the_live_ring() {
        let mut app = app();
        app.live = None;
        app.tab = Tab::Incidents;
        app.page = Page::Report(Evidence {
            id: 7,
            report: "incident".into(),
            samples: Some(samples()),
        });
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Left);
        assert_eq!(app.cursor, Some(1));
        assert_eq!(app.window().unwrap().times.len(), 3);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.page, Page::Report(_)));
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.page, Page::List));
    }

    #[test]
    fn incident_filters_survive_a_round_trip_through_the_report() {
        let mut app = app();
        app.tab = Tab::Incidents;
        for c in "/WHEA".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.filter, "WHEA");
        app.loading_detail = Some(7);
        app.receive(Message::Evidence {
            id: 7,
            result: Ok(Evidence {
                id: 7,
                report: "Hardware error".into(),
                samples: None,
            }),
        });
        assert_eq!(app.filter, "");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.filter, "WHEA");
    }

    #[test]
    fn an_expanded_chart_keeps_selection_and_returns_to_the_table() {
        let mut app = app();
        press(&mut app, KeyCode::Char('e'));
        press(&mut app, KeyCode::Left);
        assert!(app.expanded);
        press(&mut app, KeyCode::Esc);
        assert!(!app.expanded);
        assert_eq!(app.cursor, Some(1));
    }

    #[test]
    fn sidebar_uses_names_and_supports_hidden_shortcuts_and_tab_traversal() {
        let mut app = app();
        let color = false;
        let screen = Screen::new(color);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        for (key, active) in [
            (KeyCode::Tab, "Sensors"),
            (KeyCode::BackTab, "Overview"),
            (KeyCode::Char('2'), "Sensors"),
        ] {
            press(&mut app, key);
            terminal
                .draw(|frame| screen.render(frame, &mut app))
                .unwrap();
            let rail: String = terminal
                .backend()
                .buffer()
                .content()
                .as_chunks::<80>()
                .0
                .iter()
                .flat_map(|row| row[..15].iter().map(Cell::symbol))
                .collect();
            assert!(rail.contains(&format!("▎ {active}")), "{rail}");
            assert!(
                rail.contains("Settings") && !rail.contains("1 Overview"),
                "{rail}"
            );
        }
    }

    #[test]
    fn resizing_keeps_the_selection_visible_and_settings_require_confirmation() {
        let mut app = app();
        let color = true;
        let screen = Screen::new(color);
        for [width, height] in [[105, 30], [46, 14], [35, 8]] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| screen.render(frame, &mut app))
                .unwrap();
            let page: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(Cell::symbol)
                .collect();
            assert!(
                page.contains(if width < 46 {
                    "Blackbox needs"
                } else {
                    "cpu.package"
                }),
                "{page}"
            );
        }
        press(&mut app, KeyCode::Char('5'));
        app.selected = 4;
        press(&mut app, KeyCode::Enter);
        assert!(app.pending == Some(Setting::Policy(Policy::Auto)));
        press(&mut app, KeyCode::Esc);
        assert!(app.pending.is_none() && app.job.is_none());
    }
}
