use std::path::PathBuf;
use std::time::Duration;

use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use futures::StreamExt;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};
use ratatui::{DefaultTerminal, Frame};

use crate::config::{Config, default_config_path};
use crate::cycle::Phase;
use crate::instance::{InstanceClient, StartRequest, StatusSnapshot, phase_label};
use crate::ipc::default_instance_path;

const REFRESH_INTERVAL: Duration = Duration::from_millis(250);
const MIN_WIDTH: u16 = 40;
const MIN_HEIGHT: u16 = 10;

pub trait TuiBackend {
    fn status(&mut self) -> Result<StatusSnapshot, String>;
    fn start(&mut self) -> Result<(), String>;
    fn pause(&mut self) -> Result<(), String>;
    fn resume(&mut self) -> Result<(), String>;
    fn cancel(&mut self) -> Result<(), String>;
    fn edit_task(&mut self, task: Option<&str>) -> Result<(), String>;
    fn detach(&mut self);
}

pub struct InstanceBackend {
    client: InstanceClient,
}

impl InstanceBackend {
    pub fn connect_or_spawn(
        instance_path: &std::path::Path,
        executable: &std::path::Path,
    ) -> Result<Self, String> {
        let mut client = InstanceClient::connect_or_spawn(instance_path, executable)
            .map_err(|error| error.to_string())?;
        client.attach().map_err(|error| error.to_string())?;
        Ok(Self { client })
    }
}

impl TuiBackend for InstanceBackend {
    fn status(&mut self) -> Result<StatusSnapshot, String> {
        self.client.status().map_err(|error| error.to_string())
    }

    fn start(&mut self) -> Result<(), String> {
        self.client
            .start(&StartRequest::default())
            .map_err(|error| error.to_string())
    }

    fn pause(&mut self) -> Result<(), String> {
        self.client.pause().map_err(|error| error.to_string())
    }

    fn resume(&mut self) -> Result<(), String> {
        self.client.resume().map_err(|error| error.to_string())
    }

    fn cancel(&mut self) -> Result<(), String> {
        self.client.cancel().map_err(|error| error.to_string())
    }

    fn edit_task(&mut self, task: Option<&str>) -> Result<(), String> {
        self.client
            .edit_task(task)
            .map_err(|error| error.to_string())
    }

    fn detach(&mut self) {
        let _ = self.client.detach();
    }
}

const SETTINGS_FIELDS: [SettingsField; 6] = [
    SettingsField::Work,
    SettingsField::Break,
    SettingsField::LongBreak,
    SettingsField::LongBreakEvery,
    SettingsField::Sound,
    SettingsField::SpToken,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsField {
    Work,
    Break,
    LongBreak,
    LongBreakEvery,
    Sound,
    SpToken,
}

impl SettingsField {
    fn key(self) -> &'static str {
        match self {
            Self::Work => "work",
            Self::Break => "break",
            Self::LongBreak => "long_break",
            Self::LongBreakEvery => "long_break_every",
            Self::Sound => "sound",
            Self::SpToken => "sp_token",
        }
    }

    fn raw_value(self, config: &Config) -> String {
        match self {
            Self::Work => config.work_minutes.to_string(),
            Self::Break => config.break_minutes.to_string(),
            Self::LongBreak => config.long_break_minutes.to_string(),
            Self::LongBreakEvery => config.long_break_every.to_string(),
            Self::Sound => config.sound.to_string(),
            Self::SpToken => config.sp_token.clone().unwrap_or_default(),
        }
    }

    fn display_value(self, config: &Config) -> String {
        if self == Self::SpToken {
            let value = self.raw_value(config);
            if value.is_empty() {
                "(vazio)".to_string()
            } else {
                mask_secret(&value)
            }
        } else {
            self.raw_value(config)
        }
    }

    fn is_secret(self) -> bool {
        self == Self::SpToken
    }
}

struct SettingsState {
    config: Config,
    selected: usize,
    editing: Option<String>,
    message: Option<String>,
}

pub struct TuiApp<B: TuiBackend> {
    backend: B,
    status: Option<StatusSnapshot>,
    config: Config,
    config_path: Option<PathBuf>,
    connection_error: Option<String>,
    message: Option<String>,
    editing_task: Option<String>,
    settings: Option<SettingsState>,
    last_sound_failures: Option<u64>,
    pending_bells: u32,
    running: bool,
}

impl<B: TuiBackend> TuiApp<B> {
    pub fn new(backend: B, config: Config) -> Self {
        Self {
            backend,
            status: None,
            config,
            config_path: None,
            connection_error: None,
            message: None,
            editing_task: None,
            settings: None,
            last_sound_failures: None,
            pending_bells: 0,
            running: true,
        }
    }

    pub fn with_config_path(mut self, path: PathBuf) -> Self {
        self.config_path = Some(path);
        self
    }

    pub fn refresh(&mut self) {
        match self.backend.status() {
            Ok(snapshot) => {
                if let Some(previous) = self.last_sound_failures
                    && snapshot.sound_failures > previous
                {
                    let delta = (snapshot.sound_failures - previous).min(u64::from(u32::MAX));
                    self.pending_bells = self.pending_bells.saturating_add(delta as u32);
                }
                self.last_sound_failures = Some(snapshot.sound_failures);
                self.status = Some(snapshot);
                self.connection_error = None;
            }
            Err(error) => {
                self.status = None;
                self.connection_error = Some(error);
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if matches!(
            (key.modifiers, key.code),
            (
                KeyModifiers::CONTROL,
                KeyCode::Char('c') | KeyCode::Char('C')
            )
        ) {
            self.running = false;
            return;
        }
        if self.settings.is_some() {
            self.handle_settings_key(key);
            return;
        }
        if self.editing_task.is_some() {
            self.handle_task_edit_key(key);
            return;
        }
        if !matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT) {
            return;
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Char('Q') => self.running = false,
            KeyCode::Char(' ') => self.handle_space(),
            KeyCode::Char('e') | KeyCode::Char('E') => self.begin_task_edit(),
            KeyCode::Char('r') | KeyCode::Char('R') => self.cancel_session(),
            KeyCode::Char('s') | KeyCode::Char('S') => self.open_settings(),
            _ => {}
        }
    }

    fn open_settings(&mut self) {
        let Some(path) = &self.config_path else {
            self.message = Some("caminho de configuração indisponível".to_string());
            return;
        };
        match Config::load(path) {
            Ok(config) => {
                self.settings = Some(SettingsState {
                    config,
                    selected: 0,
                    editing: None,
                    message: None,
                });
                self.message = None;
            }
            Err(error) => self.message = Some(error.to_string()),
        }
    }

    fn handle_settings_key(&mut self, key: KeyEvent) {
        let Some(settings) = self.settings.as_mut() else {
            return;
        };
        if settings.editing.is_some() {
            match key.code {
                KeyCode::Enter => self.commit_settings_edit(),
                KeyCode::Esc => {
                    settings.editing = None;
                    settings.message = None;
                }
                KeyCode::Backspace => {
                    if let Some(input) = &mut settings.editing {
                        input.pop();
                    }
                }
                KeyCode::Char(character)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    if let Some(input) = &mut settings.editing {
                        input.push(character);
                    }
                }
                _ => {}
            }
            return;
        }
        if !matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT) {
            return;
        }
        match key.code {
            KeyCode::Up => settings.selected = settings.selected.saturating_sub(1),
            KeyCode::Down => {
                settings.selected = (settings.selected + 1).min(SETTINGS_FIELDS.len() - 1);
            }
            KeyCode::Enter => {
                let field = SETTINGS_FIELDS[settings.selected];
                settings.editing = Some(field.raw_value(&settings.config));
                settings.message = None;
            }
            KeyCode::Esc | KeyCode::Char('s') | KeyCode::Char('S') => {
                self.settings = None;
            }
            KeyCode::Char('q') | KeyCode::Char('Q') => self.running = false,
            _ => {}
        }
    }

    fn commit_settings_edit(&mut self) {
        let path = self.config_path.clone();
        let Some(settings) = self.settings.as_mut() else {
            return;
        };
        let Some(input) = settings.editing.clone() else {
            return;
        };
        let field = SETTINGS_FIELDS[settings.selected];
        let mut candidate = settings.config.clone();
        if let Err(error) = candidate.set(field.key(), &input) {
            settings.message = Some(error.to_string());
            return;
        }
        let Some(path) = path else {
            settings.message = Some("caminho de configuração indisponível".to_string());
            return;
        };
        match candidate.save(&path) {
            Ok(()) => {
                settings.config = candidate;
                settings.editing = None;
                settings.message =
                    Some("configuração salva; vale para a próxima sessão".to_string());
            }
            Err(error) => settings.message = Some(error.to_string()),
        }
    }

    fn handle_space(&mut self) {
        let Some(status) = &self.status else {
            self.message = Some("sem estado da instância".to_string());
            return;
        };
        let result = match status.phase {
            Phase::Idle | Phase::BreakCompleted(_) => self.backend.start(),
            Phase::Working => self.backend.pause(),
            Phase::Paused => self.backend.resume(),
            Phase::Break(_) => {
                self.message = Some("pausa em andamento".to_string());
                return;
            }
        };
        self.apply_action(result);
    }

    fn begin_task_edit(&mut self) {
        let Some(status) = &self.status else {
            self.message = Some("sem estado da instância".to_string());
            return;
        };
        if !task_editable(status.phase) {
            self.message = Some("tarefa não pode ser editada neste estado".to_string());
            return;
        }
        self.editing_task = Some(status.task.clone().unwrap_or_default());
        self.message = None;
    }

    fn handle_task_edit_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Enter => self.commit_task_edit(),
            KeyCode::Esc => {
                self.editing_task = None;
                self.message = None;
            }
            KeyCode::Backspace => {
                if let Some(input) = &mut self.editing_task {
                    input.pop();
                }
            }
            KeyCode::Char(character)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                if let Some(input) = &mut self.editing_task {
                    input.push(character);
                }
            }
            _ => {}
        }
    }

    fn commit_task_edit(&mut self) {
        let Some(input) = self.editing_task.take() else {
            return;
        };
        let task = if input.is_empty() { None } else { Some(input) };
        let result = self.backend.edit_task(task.as_deref());
        self.apply_action(result);
    }

    fn cancel_session(&mut self) {
        if self.status.is_none() {
            self.message = Some("sem estado da instância".to_string());
            return;
        }
        let result = self.backend.cancel();
        self.apply_action(result);
    }

    fn apply_action(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => self.message = None,
            Err(error) => self.message = Some(error),
        }
    }

    pub fn drain_bells(&mut self) -> u32 {
        let pending = self.pending_bells;
        self.pending_bells = 0;
        pending
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn disconnect(&mut self) {
        self.backend.detach();
    }

    pub fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
            let text = format!("terminal muito pequeno (mínimo {MIN_WIDTH}x{MIN_HEIGHT})\nQ sair");
            frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), area);
            return;
        }
        if self.settings.is_some() {
            self.draw_settings(frame, area);
            return;
        }

        let block = Block::bordered().title(" blackoutty ");
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [body_area, footer_area] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(2)]).areas(inner);

        let mut lines = Vec::new();
        if let Some(error) = &self.connection_error {
            lines.push(Line::from(Span::styled(
                format!("erro: {}", display_text(error)),
                Style::default().fg(Color::Red),
            )));
        }
        if let Some(snapshot) = &self.status {
            lines.push(Line::from(vec![
                Span::styled("fase: ", Style::default().add_modifier(Modifier::BOLD)),
                Span::raw(phase_label(snapshot.phase)),
            ]));
            lines.push(Line::from(vec![
                Span::styled("tempo: ", Style::default().add_modifier(Modifier::BOLD)),
                Span::raw(format_remaining(snapshot.remaining_secs)),
            ]));
            lines.push(Line::from(vec![
                Span::styled("tarefa: ", Style::default().add_modifier(Modifier::BOLD)),
                Span::raw(
                    snapshot
                        .task
                        .as_deref()
                        .map(display_text)
                        .unwrap_or_else(|| "nenhuma".to_string()),
                ),
            ]));
            lines.push(Line::from(vec![
                Span::styled("ciclo: ", Style::default().add_modifier(Modifier::BOLD)),
                Span::raw(cycle_dots(
                    snapshot.works_in_cycle,
                    self.config.long_break_every,
                )),
            ]));
            lines.push(Line::from(format!(
                "suspensão: {}",
                if snapshot.suspend {
                    "ligada"
                } else {
                    "desligada"
                }
            )));
            if snapshot.woke_early {
                lines.push(Line::from(Span::styled(
                    "despertar antecipado (tempo restante continua)",
                    Style::default().fg(Color::Yellow),
                )));
            }
            if let Some(error) = &snapshot.suspend_error {
                lines.push(Line::from(Span::styled(
                    format!("erro de suspensão: {}", display_text(error)),
                    Style::default().fg(Color::Red),
                )));
            }
            if matches!(snapshot.phase, crate::cycle::Phase::BreakCompleted(_)) {
                lines.push(Line::from(Span::styled(
                    "pausa concluída — aguardando novo início",
                    Style::default().fg(Color::Green),
                )));
            }
        }
        if let Some(input) = &self.editing_task {
            lines.push(Line::from(Span::styled(
                format!("tarefa (editando): {}_", display_text(input)),
                Style::default().fg(Color::Cyan),
            )));
        }
        if let Some(message) = &self.message {
            lines.push(Line::from(Span::styled(
                format!("aviso: {}", display_text(message)),
                Style::default().fg(Color::Yellow),
            )));
        }
        if self.connection_error.is_none() && self.status.is_none() {
            lines.push(Line::from("conectando à instância..."));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body_area);

        let footer_lines = if self.editing_task.is_some() {
            vec![
                Line::from("Enter: salvar  Esc: cancelar"),
                Line::from("Q/Ctrl+C: sair"),
            ]
        } else {
            let first = match self.status.as_ref().map(|status| status.phase) {
                Some(Phase::Idle | Phase::BreakCompleted(_)) => {
                    "Space: iniciar  E: tarefa  R: cancelar  S: settings"
                }
                Some(Phase::Working) => "Space: pausar  R: cancelar  S: settings",
                Some(Phase::Paused) => "Space: retomar  E: tarefa  R: cancelar  S: settings",
                Some(Phase::Break(_)) => "R: cancelar  S: settings",
                None => "S: settings",
            };
            vec![Line::from(first), Line::from("Q/Ctrl+C: sair")]
        };
        frame.render_widget(Paragraph::new(footer_lines), footer_area);
    }

    fn draw_settings(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let Some(settings) = &self.settings else {
            return;
        };
        let block = Block::bordered().title(" blackoutty — settings ");
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [body_area, footer_area] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(2)]).areas(inner);

        let extra_lines =
            usize::from(settings.editing.is_some()) + usize::from(settings.message.is_some());
        let available = body_area.height as usize;
        let visible_fields = available
            .saturating_sub(extra_lines)
            .clamp(1, SETTINGS_FIELDS.len());
        let start = if settings.selected >= visible_fields {
            settings.selected + 1 - visible_fields
        } else {
            0
        };
        let end = (start + visible_fields).min(SETTINGS_FIELDS.len());

        let mut lines = Vec::new();
        for (index, field) in SETTINGS_FIELDS.iter().enumerate().take(end).skip(start) {
            let selected = index == settings.selected;
            let style = if selected {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let marker = if selected { "> " } else { "  " };
            lines.push(Line::from(vec![
                Span::styled(format!("{marker}{}: ", field.key()), style),
                Span::styled(field.display_value(&settings.config), style),
            ]));
        }
        if let Some(input) = &settings.editing {
            let field = SETTINGS_FIELDS[settings.selected];
            let shown = if field.is_secret() {
                mask_secret(input)
            } else {
                display_text(input)
            };
            lines.push(Line::from(Span::styled(
                format!("editando {}: {shown}_", field.key()),
                Style::default().fg(Color::Cyan),
            )));
        }
        if let Some(message) = &settings.message {
            lines.push(Line::from(Span::styled(
                format!("aviso: {}", display_text(message)),
                Style::default().fg(Color::Yellow),
            )));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body_area);

        let footer_lines = if settings.editing.is_some() {
            vec![
                Line::from("Enter: salvar  Esc: cancelar"),
                Line::from("Q/Ctrl+C: sair"),
            ]
        } else {
            vec![
                Line::from("Up/Down: selecionar  Enter: editar"),
                Line::from("Esc/S: voltar  Q/Ctrl+C: sair"),
            ]
        };
        frame.render_widget(Paragraph::new(footer_lines), footer_area);
    }
}

fn task_editable(phase: Phase) -> bool {
    matches!(
        phase,
        Phase::Idle | Phase::Paused | Phase::BreakCompleted(_)
    )
}

pub async fn run_tui() -> color_eyre::Result<()> {
    let instance_path =
        default_instance_path().map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
    let executable = std::env::current_exe()?;
    let backend = InstanceBackend::connect_or_spawn(&instance_path, &executable)
        .map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
    let config_path = default_config_path().map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
    let config = Config::load(&config_path).map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
    let mut app = TuiApp::new(backend, config).with_config_path(config_path);
    app.refresh();

    let mut terminal = ratatui::init();
    let result = run_loop(&mut terminal, &mut app).await;
    app.disconnect();
    ratatui::restore();
    result
}

async fn run_loop<B: TuiBackend>(
    terminal: &mut DefaultTerminal,
    app: &mut TuiApp<B>,
) -> color_eyre::Result<()> {
    let mut events = EventStream::new();
    let mut ticker = tokio::time::interval(REFRESH_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    while app.is_running() {
        terminal.draw(|frame| app.draw(frame))?;
        tokio::select! {
            event = events.next() => match event {
                Some(Ok(Event::Key(key))) if key.kind == KeyEventKind::Press => {
                    app.handle_key(key);
                }
                Some(Ok(_)) => {}
                Some(Err(error)) => return Err(error.into()),
                None => break,
            },
            _ = ticker.tick() => {}
        }
        if app.is_running() {
            app.refresh();
        }
        for _ in 0..app.drain_bells() {
            let _ = crate::sound::terminal_bell();
        }
    }
    Ok(())
}

fn format_remaining(remaining_secs: Option<u64>) -> String {
    match remaining_secs {
        Some(secs) => format!("{:02}:{:02}", secs / 60, secs % 60),
        None => "--:--".to_string(),
    }
}

fn cycle_dots(works_in_cycle: u32, long_break_every: u32) -> String {
    let total = long_break_every.max(1);
    if total > 20 {
        return format!("{works_in_cycle}/{total}");
    }
    let filled = works_in_cycle.min(total);
    let dots: String = (0..total)
        .map(|index| if index < filled { '●' } else { '○' })
        .collect();
    format!("{dots} ({works_in_cycle}/{total})")
}

fn display_text(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

fn mask_secret(value: &str) -> String {
    "*".repeat(value.chars().count())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cycle::{BreakKind, Phase};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    struct FakeBackend {
        response: Result<StatusSnapshot, String>,
        action_result: Result<(), String>,
        calls: Vec<String>,
    }

    impl FakeBackend {
        fn new(response: Result<StatusSnapshot, String>) -> Self {
            Self {
                response,
                action_result: Ok(()),
                calls: Vec::new(),
            }
        }

        fn failing_action(mut self, message: &str) -> Self {
            self.action_result = Err(message.to_string());
            self
        }
    }

    impl TuiBackend for FakeBackend {
        fn status(&mut self) -> Result<StatusSnapshot, String> {
            self.response.clone()
        }

        fn start(&mut self) -> Result<(), String> {
            self.calls.push("start".to_string());
            self.action_result.clone()
        }

        fn pause(&mut self) -> Result<(), String> {
            self.calls.push("pause".to_string());
            self.action_result.clone()
        }

        fn resume(&mut self) -> Result<(), String> {
            self.calls.push("resume".to_string());
            self.action_result.clone()
        }

        fn cancel(&mut self) -> Result<(), String> {
            self.calls.push("cancel".to_string());
            self.action_result.clone()
        }

        fn edit_task(&mut self, task: Option<&str>) -> Result<(), String> {
            self.calls.push(format!("edit_task:{}", task.unwrap_or("")));
            self.action_result.clone()
        }

        fn detach(&mut self) {
            self.calls.push("detach".to_string());
        }
    }

    fn snapshot(phase: Phase) -> StatusSnapshot {
        StatusSnapshot {
            phase,
            remaining_secs: Some(65),
            task: Some("escrever testes".to_string()),
            works_in_cycle: 2,
            daily: 1,
            total: 4,
            suspend: true,
            suspend_error: None,
            woke_early: false,
            sound_failures: 0,
        }
    }

    fn config() -> Config {
        Config {
            work_minutes: 25,
            break_minutes: 5,
            long_break_minutes: 15,
            long_break_every: 4,
            sound: true,
            sp_token: None,
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn render<B: TuiBackend>(app: &TuiApp<B>, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        buffer
            .content()
            .chunks(width as usize)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn main_screen_shows_phase_timer_task_cycle_and_suspension() {
        let mut app = TuiApp::new(FakeBackend::new(Ok(snapshot(Phase::Working))), config());
        app.refresh();
        let screen = render(&app, 80, 20);
        assert!(screen.contains("blackoutty"), "tela:\n{screen}");
        assert!(screen.contains("fase: trabalhando"), "tela:\n{screen}");
        assert!(screen.contains("tempo: 01:05"), "tela:\n{screen}");
        assert!(
            screen.contains("tarefa: escrever testes"),
            "tela:\n{screen}"
        );
        assert!(screen.contains("●●○○ (2/4)"), "tela:\n{screen}");
        assert!(screen.contains("suspensão: ligada"), "tela:\n{screen}");
        assert!(screen.contains("Q/Ctrl+C: sair"), "tela:\n{screen}");
        assert!(
            screen.contains("Space: pausar  R: cancelar"),
            "tela:\n{screen}"
        );
    }

    #[test]
    fn main_screen_reports_break_completed_early_wake_and_errors() {
        let mut state = snapshot(Phase::Break(BreakKind::Short));
        state.remaining_secs = Some(40);
        state.suspend_error = Some("permissão insuficiente".to_string());
        state.woke_early = true;
        let mut app = TuiApp::new(FakeBackend::new(Ok(state)), config());
        app.refresh();
        let screen = render(&app, 80, 20);
        assert!(screen.contains("fase: pausa curta"), "tela:\n{screen}");
        assert!(screen.contains("despertar antecipado"), "tela:\n{screen}");
        assert!(
            screen.contains("erro de suspensão: permissão insuficiente"),
            "tela:\n{screen}"
        );

        let mut state = snapshot(Phase::BreakCompleted(BreakKind::Long));
        state.remaining_secs = None;
        let mut app = TuiApp::new(FakeBackend::new(Ok(state)), config());
        app.refresh();
        let screen = render(&app, 80, 20);
        assert!(screen.contains("pausa concluída"), "tela:\n{screen}");
        assert!(screen.contains("tempo: --:--"), "tela:\n{screen}");
    }

    #[test]
    fn refresh_updates_live_state_and_shows_connection_error() {
        struct Sequence {
            responses: std::collections::VecDeque<Result<StatusSnapshot, String>>,
        }
        impl TuiBackend for Sequence {
            fn status(&mut self) -> Result<StatusSnapshot, String> {
                self.responses
                    .pop_front()
                    .unwrap_or_else(|| Err("fim".into()))
            }
            fn start(&mut self) -> Result<(), String> {
                Ok(())
            }
            fn pause(&mut self) -> Result<(), String> {
                Ok(())
            }
            fn resume(&mut self) -> Result<(), String> {
                Ok(())
            }
            fn cancel(&mut self) -> Result<(), String> {
                Ok(())
            }
            fn edit_task(&mut self, _task: Option<&str>) -> Result<(), String> {
                Ok(())
            }
            fn detach(&mut self) {}
        }
        let mut first = snapshot(Phase::Working);
        first.remaining_secs = Some(60);
        let mut second = snapshot(Phase::Paused);
        second.remaining_secs = Some(45);
        let mut app = TuiApp::new(
            Sequence {
                responses: [Ok(first), Ok(second), Err("conexão encerrada".to_string())].into(),
            },
            config(),
        );
        app.refresh();
        assert!(render(&app, 80, 20).contains("tempo: 01:00"));
        app.refresh();
        let screen = render(&app, 80, 20);
        assert!(screen.contains("fase: pausado"), "tela:\n{screen}");
        assert!(screen.contains("tempo: 00:45"), "tela:\n{screen}");
        app.refresh();
        let screen = render(&app, 80, 20);
        assert!(
            screen.contains("erro: conexão encerrada"),
            "tela:\n{screen}"
        );
        assert!(!screen.contains("fase:"), "tela:\n{screen}");
    }

    #[test]
    fn quitting_detaches_and_ctrl_c_also_quits() {
        let mut app = TuiApp::new(FakeBackend::new(Ok(snapshot(Phase::Idle))), config());
        app.refresh();
        app.handle_key(key(KeyCode::Char('q')));
        assert!(!app.is_running());
        app.disconnect();
        assert!(!app.backend.calls.contains(&"cancel".to_string()));
        assert_eq!(app.backend.calls, vec!["detach"]);

        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let mut app = TuiApp::new(FakeBackend::new(Ok(snapshot(Phase::Idle))), config());
        app.handle_key(ctrl_c);
        assert!(!app.is_running());
        assert!(app.backend.calls.is_empty());
    }

    #[test]
    fn space_maps_phase_to_cycle_command() {
        let cases = [
            (Phase::Idle, "start"),
            (Phase::Working, "pause"),
            (Phase::Paused, "resume"),
            (Phase::Break(BreakKind::Short), ""),
            (Phase::BreakCompleted(BreakKind::Long), "start"),
        ];
        for (phase, expected) in cases {
            let mut app = TuiApp::new(FakeBackend::new(Ok(snapshot(phase))), config());
            app.refresh();
            app.handle_key(key(KeyCode::Char(' ')));
            let calls = app.backend.calls.clone();
            if expected.is_empty() {
                assert!(calls.is_empty(), "fase {phase:?}: {calls:?}");
                assert!(app.message.is_some());
            } else {
                assert_eq!(calls, vec![expected], "fase {phase:?}");
                assert!(app.message.is_none());
            }
        }
    }

    #[test]
    fn space_without_status_or_with_error_reports_message() {
        let mut app = TuiApp::new(FakeBackend::new(Err("sem conexão".to_string())), config());
        app.refresh();
        app.handle_key(key(KeyCode::Char(' ')));
        assert!(app.backend.calls.is_empty());
        assert_eq!(app.message.as_deref(), Some("sem estado da instância"));

        let mut app = TuiApp::new(
            FakeBackend::new(Ok(snapshot(Phase::Working))).failing_action("já existe"),
            config(),
        );
        app.refresh();
        app.handle_key(key(KeyCode::Char(' ')));
        assert_eq!(app.message.as_deref(), Some("já existe"));
        let screen = render(&app, 80, 20);
        assert!(screen.contains("aviso: já existe"), "tela:\n{screen}");
    }

    #[test]
    fn edit_task_only_opens_when_allowed_and_handles_text_input() {
        for phase in [Phase::Working, Phase::Break(BreakKind::Short)] {
            let mut app = TuiApp::new(FakeBackend::new(Ok(snapshot(phase))), config());
            app.refresh();
            app.handle_key(key(KeyCode::Char('e')));
            assert!(app.editing_task.is_none(), "fase {phase:?}");
            assert!(app.backend.calls.is_empty());
            assert!(
                app.message
                    .as_deref()
                    .unwrap()
                    .contains("não pode ser editada")
            );
        }

        for phase in [
            Phase::Idle,
            Phase::Paused,
            Phase::BreakCompleted(BreakKind::Short),
        ] {
            let mut app = TuiApp::new(FakeBackend::new(Ok(snapshot(phase))), config());
            app.refresh();
            app.handle_key(key(KeyCode::Char('E')));
            assert_eq!(app.editing_task.as_deref(), Some("escrever testes"));
            app.handle_key(key(KeyCode::Char('q')));
            app.handle_key(key(KeyCode::Char('r')));
            assert!(app.is_running());
            assert_eq!(app.editing_task.as_deref(), Some("escrever testesqr"));
            app.handle_key(key(KeyCode::Esc));
            assert!(app.editing_task.is_none());
            assert!(app.backend.calls.is_empty());
        }
    }

    #[test]
    fn task_editor_saves_clears_and_cancels_without_global_shortcuts() {
        let mut app = TuiApp::new(FakeBackend::new(Ok(snapshot(Phase::Paused))), config());
        app.refresh();
        app.handle_key(key(KeyCode::Char('e')));
        for _ in 0.."escrever testes".len() {
            app.handle_key(key(KeyCode::Backspace));
        }
        for character in "novo foco q r".chars() {
            app.handle_key(key(KeyCode::Char(character)));
        }
        assert!(app.is_running());
        let screen = render(&app, 80, 20);
        assert!(
            screen.contains("tarefa (editando): novo foco q r_"),
            "tela:\n{screen}"
        );
        assert!(screen.contains("Enter: salvar  Esc: cancelar"));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.backend.calls, vec!["edit_task:novo foco q r"]);

        app.handle_key(key(KeyCode::Char('e')));
        for _ in 0.."escrever testes".len() {
            app.handle_key(key(KeyCode::Backspace));
        }
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            app.backend.calls.last().map(String::as_str),
            Some("edit_task:")
        );

        app.handle_key(key(KeyCode::Char('e')));
        app.handle_key(key(KeyCode::Char('x')));
        app.handle_key(key(KeyCode::Esc));
        assert!(app.editing_task.is_none());
        assert_eq!(app.backend.calls.len(), 2);
    }

    #[test]
    fn modified_shortcut_keys_do_not_trigger_actions() {
        let mut app = TuiApp::new(FakeBackend::new(Ok(snapshot(Phase::Working))), config());
        app.refresh();
        for (modifiers, character) in [
            (KeyModifiers::CONTROL, 'r'),
            (KeyModifiers::CONTROL, 'q'),
            (KeyModifiers::CONTROL, ' '),
            (KeyModifiers::ALT, 'e'),
        ] {
            let modified = KeyEvent::new(KeyCode::Char(character), modifiers);
            app.handle_key(modified);
            assert!(app.is_running());
            assert!(app.editing_task.is_none());
            assert!(app.backend.calls.is_empty());
        }
    }

    #[test]
    fn cancel_command_runs_and_reports_errors() {
        let mut app = TuiApp::new(FakeBackend::new(Ok(snapshot(Phase::Working))), config());
        app.refresh();
        app.handle_key(key(KeyCode::Char('R')));
        assert_eq!(app.backend.calls, vec!["cancel"]);
        assert!(app.message.is_none());

        let mut app = TuiApp::new(
            FakeBackend::new(Ok(snapshot(Phase::Idle))).failing_action("não há sessão ativa"),
            config(),
        );
        app.refresh();
        app.handle_key(key(KeyCode::Char('r')));
        assert_eq!(app.message.as_deref(), Some("não há sessão ativa"));
    }

    #[test]
    fn sound_failures_ring_bell_only_for_new_failures() {
        let mut app = TuiApp::new(FakeBackend::new(Ok(snapshot(Phase::Working))), config());
        app.refresh();
        assert_eq!(app.drain_bells(), 0);

        let mut failed = snapshot(Phase::Working);
        failed.sound_failures = 2;
        app.backend.response = Ok(failed.clone());
        app.refresh();
        assert_eq!(app.drain_bells(), 2);
        assert_eq!(app.drain_bells(), 0);

        app.refresh();
        assert_eq!(app.drain_bells(), 0);

        failed.sound_failures = 3;
        app.backend.response = Ok(failed);
        app.refresh();
        assert_eq!(app.drain_bells(), 1);
    }

    #[test]
    fn first_snapshot_with_historical_failures_does_not_ring() {
        let mut history = snapshot(Phase::Idle);
        history.sound_failures = 5;
        let mut app = TuiApp::new(FakeBackend::new(Ok(history)), config());
        app.refresh();
        assert_eq!(app.drain_bells(), 0);
    }

    #[test]
    fn small_terminal_keeps_quit_hint() {
        let mut app = TuiApp::new(FakeBackend::new(Ok(snapshot(Phase::Working))), config());
        app.refresh();
        let screen = render(&app, 30, 6);
        assert!(screen.contains("terminal muito pequeno"), "tela:\n{screen}");
        assert!(screen.contains("Q sair"), "tela:\n{screen}");
        app.handle_key(key(KeyCode::Char('Q')));
        assert!(!app.is_running());
    }

    #[test]
    fn control_characters_in_task_and_error_are_neutralized() {
        let mut state = snapshot(Phase::Working);
        state.task = Some("a\x1b[31mb\nc".to_string());
        state.suspend_error = Some("erro\x07aqui".to_string());
        let mut app = TuiApp::new(FakeBackend::new(Ok(state)), config());
        app.refresh();
        let screen = render(&app, 80, 20);
        assert!(screen.contains("tarefa: a [31mb c"), "tela:\n{screen}");
        assert!(
            screen.contains("erro de suspensão: erro aqui"),
            "tela:\n{screen}"
        );
        assert!(!screen.contains('\x1b'));
        assert!(!screen.contains('\x07'));
    }

    #[test]
    fn cycle_dots_handle_large_and_zero_ranges() {
        assert_eq!(cycle_dots(0, 0), "○ (0/1)");
        assert_eq!(cycle_dots(3, 4), "●●●○ (3/4)");
        assert_eq!(cycle_dots(5, 25), "5/25");
    }

    fn temp_config(label: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "blackoutty-tui-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config")
    }

    fn cleanup_config(path: &std::path::Path) {
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    fn settings_app(path: &std::path::Path, active: Config) -> TuiApp<FakeBackend> {
        TuiApp::new(FakeBackend::new(Ok(snapshot(Phase::Idle))), active)
            .with_config_path(path.to_path_buf())
    }

    fn clear_and_type(app: &mut TuiApp<FakeBackend>, len: usize, text: &str) {
        for _ in 0..len {
            app.handle_key(key(KeyCode::Backspace));
        }
        for character in text.chars() {
            app.handle_key(key(KeyCode::Char(character)));
        }
    }

    #[test]
    fn settings_screen_lists_fields_and_masks_existing_token() {
        let path = temp_config("mask");
        let secret = "segredo-super-secreto";
        std::fs::write(
            &path,
            format!(
                "work = 25\nbreak = 5\nlong_break = 10\nlong_break_every = 4\nsound = true\nsp_token = {secret}\n"
            ),
        )
        .unwrap();
        let mut app = settings_app(&path, config());
        app.handle_key(key(KeyCode::Char('s')));
        assert!(app.settings.is_some());
        let screen = render(&app, 80, 20);
        for expected in [
            "blackoutty — settings",
            "work: 25",
            "break: 5",
            "long_break: 10",
            "long_break_every: 4",
            "sound: true",
            "sp_token: ",
            "Esc/S: voltar",
        ] {
            assert!(screen.contains(expected), "faltou {expected:?}:\n{screen}");
        }
        assert!(screen.contains(&mask_secret(secret)), "tela:\n{screen}");
        assert!(!screen.contains(secret), "tela:\n{screen}");
        cleanup_config(&path);
    }

    #[test]
    fn settings_edit_saves_values_without_changing_active_session() {
        let path = temp_config("edit");
        std::fs::write(
            &path,
            "work = 25\nbreak = 5\nlong_break = 0\nlong_break_every = 4\nsound = true\nsp_token = \n",
        )
        .unwrap();
        let active = config();
        let mut app = settings_app(&path, active.clone());
        app.handle_key(key(KeyCode::Char('s')));
        app.handle_key(key(KeyCode::Enter));
        clear_and_type(&mut app, 2, "40");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(Config::load(&path).unwrap().work_minutes, 40);
        assert_eq!(app.config, active);
        assert_eq!(
            app.settings.as_ref().unwrap().message.as_deref(),
            Some("configuração salva; vale para a próxima sessão")
        );

        for _ in 0..4 {
            app.handle_key(key(KeyCode::Down));
        }
        app.handle_key(key(KeyCode::Enter));
        clear_and_type(&mut app, 4, "false");
        app.handle_key(key(KeyCode::Enter));
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.work_minutes, 40);
        assert!(!loaded.sound);
        assert!(app.config.sound);
        let screen = render(&app, 80, 20);
        assert!(screen.contains("sound: false"), "tela:\n{screen}");
        assert!(screen.contains("configuração salva"), "tela:\n{screen}");

        app.handle_key(key(KeyCode::Esc));
        assert!(app.settings.is_none());
        assert!(app.is_running());
        app.handle_key(key(KeyCode::Char('s')));
        assert!(app.settings.is_some());
        app.handle_key(key(KeyCode::Char('S')));
        assert!(app.settings.is_none());
        app.handle_key(key(KeyCode::Char('s')));
        app.handle_key(key(KeyCode::Char('Q')));
        assert!(!app.is_running());
        cleanup_config(&path);
    }

    #[test]
    fn settings_invalid_value_keeps_old_config_and_file() {
        let path = temp_config("invalid");
        let original = "work = 25\nbreak = 5\nlong_break = 0\nlong_break_every = 4\nsound = true\nsp_token = \n";
        std::fs::write(&path, original).unwrap();
        let mut app = settings_app(&path, config());
        app.handle_key(key(KeyCode::Char('s')));
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Enter));
        clear_and_type(&mut app, 1, "0");
        app.handle_key(key(KeyCode::Enter));
        let settings = app.settings.as_ref().unwrap();
        assert!(settings.editing.is_some());
        assert_eq!(settings.config.break_minutes, 5);
        assert!(
            settings
                .message
                .as_deref()
                .unwrap()
                .contains("break deve ser maior que zero")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        let screen = render(&app, 80, 20);
        assert!(screen.contains("aviso:"), "tela:\n{screen}");

        app.handle_key(key(KeyCode::Esc));
        assert!(app.settings.as_ref().unwrap().editing.is_none());
        assert!(app.settings.is_some());
        cleanup_config(&path);
    }

    #[test]
    fn settings_token_is_masked_while_typing_and_never_leaks_in_errors() {
        let path = temp_config("token");
        std::fs::write(
            &path,
            "work = 25\nbreak = 5\nlong_break = 0\nlong_break_every = 4\nsound = true\nsp_token = \n",
        )
        .unwrap();
        let mut app = settings_app(&path, config());
        app.handle_key(key(KeyCode::Char('s')));
        for _ in 0..5 {
            app.handle_key(key(KeyCode::Down));
        }
        app.handle_key(key(KeyCode::Enter));
        let secret = "segredo-secreto";
        for character in secret.chars() {
            app.handle_key(key(KeyCode::Char(character)));
        }
        let screen = render(&app, 80, 20);
        assert!(
            screen.contains(&format!("editando sp_token: {}_", mask_secret(secret))),
            "tela:\n{screen}"
        );
        assert!(!screen.contains(secret), "tela:\n{screen}");
        app.handle_key(key(KeyCode::Enter));
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.sp_token.as_deref(), Some(secret));
        let screen = render(&app, 80, 20);
        assert!(!screen.contains(secret), "tela:\n{screen}");
        assert!(
            screen.contains("sp_token: ***************"),
            "tela:\n{screen}"
        );

        app.handle_key(key(KeyCode::Enter));
        let invalid = "segredo\x07x";
        clear_and_type(&mut app, secret.chars().count(), invalid);
        app.handle_key(key(KeyCode::Enter));
        let settings = app.settings.as_ref().unwrap();
        assert!(settings.editing.is_some());
        assert!(settings.message.is_some());
        let screen = render(&app, 80, 20);
        assert!(!screen.contains("segredo"), "tela:\n{screen}");
        assert_eq!(
            Config::load(&path).unwrap().sp_token.as_deref(),
            Some(secret)
        );

        clear_and_type(&mut app, invalid.chars().count(), "outro");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            Config::load(&path).unwrap().sp_token.as_deref(),
            Some("outro")
        );

        app.handle_key(key(KeyCode::Enter));
        clear_and_type(&mut app, "outro".chars().count(), "");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(Config::load(&path).unwrap().sp_token, None);
        cleanup_config(&path);
    }

    #[test]
    fn settings_keeps_selected_field_and_edit_visible_on_small_terminal() {
        let path = temp_config("small");
        std::fs::write(
            &path,
            "work = 25\nbreak = 5\nlong_break = 0\nlong_break_every = 4\nsound = true\nsp_token = \n",
        )
        .unwrap();
        let mut app = settings_app(&path, config());
        app.handle_key(key(KeyCode::Char('s')));
        for _ in 0..5 {
            app.handle_key(key(KeyCode::Down));
        }
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('x')));
        let screen = render(&app, 40, 10);
        assert!(screen.contains("sp_token"), "tela:\n{screen}");
        assert!(screen.contains("editando sp_token: *_"), "tela:\n{screen}");
        assert!(screen.contains("Enter: salvar"), "tela:\n{screen}");
        assert!(!screen.contains("work: 25"), "tela:\n{screen}");
        cleanup_config(&path);
    }
}
