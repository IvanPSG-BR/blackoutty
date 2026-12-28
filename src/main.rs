use blackoutty::instance::{InstanceClient, StartRequest, format_status, serve_instance};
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
        [command, rest @ ..]
            if matches!(command.as_str(), "start" | "pause" | "resume" | "cancel") =>
        {
            let result = match command.as_str() {
                "start" => run_start(rest),
                "pause" => run_control(
                    "pause",
                    rest,
                    "trabalho pausado",
                    "não há trabalho em andamento",
                ),
                "resume" => run_control(
                    "resume",
                    rest,
                    "trabalho retomado",
                    "não há trabalho pausado",
                ),
                "cancel" => run_control("cancel", rest, "sessão cancelada", "não há sessão ativa"),
                _ => unreachable!(),
            };
            match result {
                Ok(()) => Ok(()),
                Err(message) => {
                    eprintln!("erro: {message}");
                    std::process::exit(1);
                }
            }
        }
        _ => {
            eprintln!("comando inválido");
            std::process::exit(2);
        }
    }
}

fn run_start(args: &[String]) -> Result<(), String> {
    let request = parse_start_request(args)?;
    let instance_path = default_instance_path().map_err(|error| error.to_string())?;
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut client = InstanceClient::connect_or_spawn(&instance_path, &executable)
        .map_err(|error| error.to_string())?;
    client.start(&request).map_err(|error| error.to_string())?;
    println!("sessão iniciada");
    Ok(())
}

fn run_control(
    command: &str,
    args: &[String],
    done_message: &str,
    missing_message: &str,
) -> Result<(), String> {
    if let Some(argument) = args.first() {
        return Err(format!("argumento desconhecido: {argument}"));
    }
    let instance_path = default_instance_path().map_err(|error| error.to_string())?;
    let Some(mut client) =
        InstanceClient::connect(&instance_path).map_err(|error| error.to_string())?
    else {
        return Err(missing_message.to_string());
    };
    let result = match command {
        "pause" => client.pause(),
        "resume" => client.resume(),
        "cancel" => client.cancel(),
        _ => unreachable!(),
    };
    result.map_err(|error| error.to_string())?;
    println!("{done_message}");
    Ok(())
}

fn parse_start_request(args: &[String]) -> Result<StartRequest, String> {
    let mut request = StartRequest::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--task" => {
                let value = flag_value(args, index)?;
                request.task = Some(value.to_string());
                index += 2;
            }
            "--work" => {
                let value = flag_value(args, index)?;
                request.work_minutes = Some(parse_minutes("work", value)?);
                index += 2;
            }
            "--break" => {
                let value = flag_value(args, index)?;
                request.break_minutes = Some(parse_minutes("break", value)?);
                index += 2;
            }
            "--no-suspend" => {
                request.no_suspend = true;
                index += 1;
            }
            other => return Err(format!("argumento desconhecido: {other}")),
        }
    }
    Ok(request)
}

fn flag_value(args: &[String], index: usize) -> Result<&str, String> {
    args.get(index + 1)
        .map(String::as_str)
        .ok_or_else(|| format!("{} exige um valor", args[index]))
}

fn parse_minutes(name: &str, value: &str) -> Result<u32, String> {
    value
        .parse::<u32>()
        .map_err(|_| format!("{name} deve ser um inteiro não negativo"))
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
