use std::time::Duration;

use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use futures::StreamExt;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};
use ratatui::{DefaultTerminal, Frame};

use crate::config::{Config, default_config_path};
use crate::instance::{InstanceClient, StatusSnapshot, phase_label};
use crate::ipc::default_instance_path;

const REFRESH_INTERVAL: Duration = Duration::from_millis(250);
const MIN_WIDTH: u16 = 40;
const MIN_HEIGHT: u16 = 10;

pub trait TuiBackend {
    fn status(&mut self) -> Result<StatusSnapshot, String>;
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

    fn detach(&mut self) {
        let _ = self.client.detach();
    }
}

pub struct TuiApp<B: TuiBackend> {
    backend: B,
    status: Option<StatusSnapshot>,
    config: Config,
    connection_error: Option<String>,
    running: bool,
}

impl<B: TuiBackend> TuiApp<B> {
    pub fn new(backend: B, config: Config) -> Self {
        Self {
            backend,
            status: None,
            config,
            connection_error: None,
            running: true,
        }
    }

    pub fn refresh(&mut self) {
        match self.backend.status() {
            Ok(snapshot) => {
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
        match (key.modifiers, key.code) {
            (KeyModifiers::CONTROL, KeyCode::Char('c') | KeyCode::Char('C'))
            | (_, KeyCode::Char('q') | KeyCode::Char('Q')) => self.running = false,
            _ => {}
        }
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

        let block = Block::bordered().title(" blackoutty ");
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [body_area, footer_area] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);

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
        if self.connection_error.is_none() && self.status.is_none() {
            lines.push(Line::from("conectando à instância..."));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body_area);

        let footer = Line::from("Q sair");
        frame.render_widget(Paragraph::new(footer), footer_area);
    }
}

pub async fn run_tui() -> color_eyre::Result<()> {
    let instance_path =
        default_instance_path().map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
    let executable = std::env::current_exe()?;
    let backend = InstanceBackend::connect_or_spawn(&instance_path, &executable)
        .map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
    let config_path = default_config_path().map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
    let config = Config::load(&config_path).map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
    let mut app = TuiApp::new(backend, config);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cycle::{BreakKind, Phase};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    struct FakeBackend {
        response: Result<StatusSnapshot, String>,
        detaches: usize,
    }

    impl FakeBackend {
        fn new(response: Result<StatusSnapshot, String>) -> Self {
            Self {
                response,
                detaches: 0,
            }
        }
    }

    impl TuiBackend for FakeBackend {
        fn status(&mut self) -> Result<StatusSnapshot, String> {
            self.response.clone()
        }

        fn detach(&mut self) {
            self.detaches += 1;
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
        assert!(screen.contains("Q sair"), "tela:\n{screen}");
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
        assert_eq!(app.backend.detaches, 1);

        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let mut app = TuiApp::new(FakeBackend::new(Ok(snapshot(Phase::Idle))), config());
        app.handle_key(ctrl_c);
        assert!(!app.is_running());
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
}
