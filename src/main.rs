use std::io::{self, BufRead, IsTerminal, Read, Write};

use blackoutty::clock::{Environment, SystemEnvironment};
use blackoutty::config::{Config, default_config_path};
use blackoutty::instance::{
    InstanceClient, StartRequest, format_status, format_status_json, serve_instance,
};
use blackoutty::ipc::default_instance_path;
use blackoutty::json;
use blackoutty::state::{PersistedState, default_state_path};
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
        [command, rest @ ..]
            if matches!(
                command.as_str(),
                "start"
                    | "pause"
                    | "resume"
                    | "cancel"
                    | "status"
                    | "stats"
                    | "config"
                    | "shutdown"
            ) =>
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
                "status" => run_status(rest),
                "stats" => run_stats(rest),
                "config" => run_config(rest),
                "shutdown" => run_shutdown(rest),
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

fn run_status(args: &[String]) -> Result<(), String> {
    let json_output = parse_json_flag(args)?;
    let instance_path = default_instance_path().map_err(|error| error.to_string())?;
    match InstanceClient::connect(&instance_path).map_err(|error| error.to_string())? {
        Some(mut client) => {
            let snapshot = client.status().map_err(|error| error.to_string())?;
            if json_output {
                println!("{}", format_status_json(&snapshot));
            } else {
                println!("{}", format_status(&snapshot));
            }
        }
        None => {
            if json_output {
                println!("{{\"running\":false}}");
            } else {
                println!("não há execução");
            }
        }
    }
    Ok(())
}

fn run_stats(args: &[String]) -> Result<(), String> {
    let json_output = parse_json_flag(args)?;
    let state_path = default_state_path().map_err(|error| error.to_string())?;
    let today = SystemEnvironment.today();
    let state = PersistedState::load(&state_path, today).map_err(|error| error.to_string())?;
    if json_output {
        println!("{{\"daily\":{},\"total\":{}}}", state.daily, state.total);
    } else {
        println!("hoje: {}\ntotal: {}", state.daily, state.total);
    }
    Ok(())
}

fn run_config(args: &[String]) -> Result<(), String> {
    let mut json_output = false;
    let mut positional = Vec::new();
    for arg in args {
        if arg == "--json" {
            json_output = true;
        } else {
            positional.push(arg.as_str());
        }
    }
    let Some(subcommand) = positional.first().copied() else {
        return Err("uso: config show|set|reset".to_string());
    };
    match subcommand {
        "show" => {
            if positional.len() != 1 {
                return Err("uso: config show [--json]".to_string());
            }
            let config = load_config()?;
            print_config(&config, json_output);
            Ok(())
        }
        "set" => {
            let rest = &positional[1..];
            if rest.is_empty() || rest.len() > 2 {
                return Err("uso: config set <chave> <valor>".to_string());
            }
            let key = rest[0];
            let config_path = default_config_path().map_err(|error| error.to_string())?;
            let mut config = Config::load(&config_path).map_err(|error| error.to_string())?;
            if key == "sp_token" {
                if rest.len() != 1 {
                    return Err(
                        "sp_token deve ser informado por stdin/prompt, não por argumento"
                            .to_string(),
                    );
                }
                let token = read_sp_token()?;
                config.set(key, &token).map_err(|error| error.to_string())?;
            } else {
                let Some(value) = rest.get(1) else {
                    return Err(format!("{key} exige um valor"));
                };
                config.set(key, value).map_err(|error| error.to_string())?;
            }
            config
                .save(&config_path)
                .map_err(|error| error.to_string())?;
            print_config(&config, json_output);
            Ok(())
        }
        "reset" => {
            let rest = &positional[1..];
            if rest.len() > 1 {
                return Err("uso: config reset [chave]".to_string());
            }
            let config_path = default_config_path().map_err(|error| error.to_string())?;
            let mut config = Config::load(&config_path).map_err(|error| error.to_string())?;
            config
                .reset(rest.first().copied())
                .map_err(|error| error.to_string())?;
            config
                .save(&config_path)
                .map_err(|error| error.to_string())?;
            if json_output {
                print_config(&config, true);
            } else {
                println!("configuração redefinida");
            }
            Ok(())
        }
        other => Err(format!("subcomando desconhecido: {other}")),
    }
}

fn run_shutdown(args: &[String]) -> Result<(), String> {
    if let Some(argument) = args.first() {
        return Err(format!("argumento desconhecido: {argument}"));
    }
    let instance_path = default_instance_path().map_err(|error| error.to_string())?;
    match InstanceClient::connect(&instance_path).map_err(|error| error.to_string())? {
        Some(mut client) => {
            client.shutdown().map_err(|error| error.to_string())?;
            println!("instância encerrada");
        }
        None => println!("não há execução"),
    }
    Ok(())
}

fn parse_json_flag(args: &[String]) -> Result<bool, String> {
    match args {
        [] => Ok(false),
        [flag] if flag == "--json" => Ok(true),
        [argument, ..] => Err(format!("argumento desconhecido: {argument}")),
    }
}

fn load_config() -> Result<Config, String> {
    let path = default_config_path().map_err(|error| error.to_string())?;
    Config::load(&path).map_err(|error| error.to_string())
}

fn print_config(config: &Config, json_output: bool) {
    let masked = config.sp_token.is_some();
    if json_output {
        println!(
            "{{\"work\":{},\"break\":{},\"long_break\":{},\"long_break_every\":{},\"sound\":{},\"sp_token\":{}}}",
            config.work_minutes,
            config.break_minutes,
            config.long_break_minutes,
            config.long_break_every,
            config.sound,
            if masked {
                json::quote("********")
            } else {
                "null".to_string()
            }
        );
    } else {
        println!("work = {}", config.work_minutes);
        println!("break = {}", config.break_minutes);
        println!("long_break = {}", config.long_break_minutes);
        println!("long_break_every = {}", config.long_break_every);
        println!("sound = {}", config.sound);
        println!("sp_token = {}", if masked { "********" } else { "" });
    }
}

fn read_sp_token() -> Result<String, String> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        prompt_hidden_token()
    } else {
        let mut input = stdin.lock();
        let mut line = String::new();
        input
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        Ok(strip_newline(line))
    }
}

fn prompt_hidden_token() -> Result<String, String> {
    eprint!("sp_token: ");
    io::stderr().flush().map_err(|error| error.to_string())?;
    crossterm::terminal::enable_raw_mode().map_err(|error| error.to_string())?;
    let result = read_hidden_line();
    let _ = crossterm::terminal::disable_raw_mode();
    eprintln!();
    result
}

fn read_hidden_line() -> Result<String, String> {
    let mut token = String::new();
    let mut input = io::stdin();
    let mut byte = [0u8; 1];
    loop {
        let read = input.read(&mut byte).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        match byte[0] {
            b'\r' | b'\n' => break,
            3 => return Err("entrada cancelada".to_string()),
            8 | 127 => {
                token.pop();
            }
            value if (0x20..0x7f).contains(&value) => token.push(value as char),
            _ => {}
        }
    }
    Ok(token)
}

fn strip_newline(mut line: String) -> String {
    if line.ends_with('\n') {
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
    }
    line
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
