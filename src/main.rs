use blackoutty::instance::{InstanceClient, format_status, serve_instance};
use blackoutty::ipc::default_instance_path;
use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use futures::{FutureExt, StreamExt};
use ratatui::{
    DefaultTerminal, Frame,
    style::Stylize,
    text::Line,
    widgets::{Block, Paragraph},
};

#[tokio::main]
async fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => run_tui().await,
        [command] if command == "tui" => run_tui().await,
        [command] if command == "--serve-instance" => serve_instance()
            .await
            .map_err(|error| color_eyre::eyre::eyre!("{error}")),
        [command] if command == "status" => run_status(),
        [command] if command == "shutdown" => run_shutdown(),
        _ => {
            eprintln!("comando inválido");
            std::process::exit(2);
        }
    }
}

fn run_status() -> color_eyre::Result<()> {
    let instance_path =
        default_instance_path().map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
    match InstanceClient::connect(&instance_path)
        .map_err(|error| color_eyre::eyre::eyre!("{error}"))?
    {
        Some(mut client) => {
            let snapshot = client
                .status()
                .map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
            println!("{}", format_status(&snapshot));
        }
        None => println!("não há execução"),
    }
    Ok(())
}

fn run_shutdown() -> color_eyre::Result<()> {
    let instance_path =
        default_instance_path().map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
    match InstanceClient::connect(&instance_path)
        .map_err(|error| color_eyre::eyre::eyre!("{error}"))?
    {
        Some(mut client) => {
            client
                .shutdown()
                .map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
            println!("instância encerrada");
        }
        None => println!("não há execução"),
    }
    Ok(())
}

async fn run_tui() -> color_eyre::Result<()> {
    let terminal = ratatui::init();
    let result = App::new().run(terminal).await;
    ratatui::restore();
    result
}

#[derive(Debug, Default)]
pub struct App {
    running: bool,
    event_stream: EventStream,
}

impl App {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn run(mut self, mut terminal: DefaultTerminal) -> color_eyre::Result<()> {
        self.running = true;
        while self.running {
            terminal.draw(|frame| self.draw(frame))?;
            self.handle_crossterm_events().await?;
        }
        Ok(())
    }

    fn draw(&mut self, frame: &mut Frame) {
        let title = Line::from("Ratatui Simple Template")
            .bold()
            .blue()
            .centered();
        let text = "Hello, Ratatui!\n\n\
            Created using https://github.com/ratatui/templates\n\
            Press `Esc`, `Ctrl-C` or `q` to stop running.";
        frame.render_widget(
            Paragraph::new(text)
                .block(Block::bordered().title(title))
                .centered(),
            frame.area(),
        );
    }

    async fn handle_crossterm_events(&mut self) -> color_eyre::Result<()> {
        let event = self.event_stream.next().fuse().await;
        if let Some(Ok(Event::Key(key))) = event
            && key.kind == KeyEventKind::Press
        {
            self.on_key_event(key);
        }
        Ok(())
    }

    fn on_key_event(&mut self, key: KeyEvent) {
        match (key.modifiers, key.code) {
            (_, KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q'))
            | (KeyModifiers::CONTROL, KeyCode::Char('c') | KeyCode::Char('C')) => self.quit(),
            _ => {}
        }
    }

    fn quit(&mut self) {
        self.running = false;
    }
}
