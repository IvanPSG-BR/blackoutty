use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, tcp::OwnedReadHalf};
use tokio::sync::Mutex;

use crate::clock::{Environment, SystemEnvironment};
use crate::config::{Config, default_config_path};
use crate::cycle::{Cycle, Event, Phase, StartOptions};
use crate::ipc::{
    Endpoint, Fields, IpcClient, IpcError, acquire_instance_lock, connect_endpoint,
    default_instance_path, ensure_running_with_env, format_err, format_ok, generate_token,
    parse_command, remove_endpoint_if_owned, write_endpoint,
};
use crate::sound::{SoundPlayer, SystemSound};
use crate::state::{PersistedState, default_state_path};
use crate::suspend::{SuspendBackend, SystemSuspender};

const IDLE_EXIT_DELAY: Duration = Duration::from_millis(300);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const TICK_INTERVAL: Duration = Duration::from_millis(50);
const MAX_LINE_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StartRequest {
    pub task: Option<String>,
    pub work_minutes: Option<u32>,
    pub break_minutes: Option<u32>,
    pub no_suspend: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub phase: Phase,
    pub remaining_secs: Option<u64>,
    pub task: Option<String>,
    pub works_in_cycle: u32,
    pub daily: u64,
    pub total: u64,
    pub suspend: bool,
    pub suspend_error: Option<String>,
    pub woke_early: bool,
    pub sound_failures: u64,
}

pub fn phase_wire(phase: Phase) -> &'static str {
    match phase {
        Phase::Idle => "idle",
        Phase::Working => "working",
        Phase::Paused => "paused",
        Phase::Break(crate::cycle::BreakKind::Short) => "break_short",
        Phase::Break(crate::cycle::BreakKind::Long) => "break_long",
        Phase::BreakCompleted(crate::cycle::BreakKind::Short) => "break_completed_short",
        Phase::BreakCompleted(crate::cycle::BreakKind::Long) => "break_completed_long",
    }
}

pub fn phase_label(phase: Phase) -> &'static str {
    use crate::cycle::BreakKind;
    match phase {
        Phase::Idle => "ocioso",
        Phase::Working => "trabalhando",
        Phase::Paused => "pausado",
        Phase::Break(BreakKind::Short) => "pausa curta",
        Phase::Break(BreakKind::Long) => "pausa longa",
        Phase::BreakCompleted(BreakKind::Short) => "pausa concluída (curta)",
        Phase::BreakCompleted(BreakKind::Long) => "pausa concluída (longa)",
    }
}

pub fn phase_from_wire(value: &str) -> Option<Phase> {
    use crate::cycle::BreakKind;
    match value {
        "idle" => Some(Phase::Idle),
        "working" => Some(Phase::Working),
        "paused" => Some(Phase::Paused),
        "break_short" => Some(Phase::Break(BreakKind::Short)),
        "break_long" => Some(Phase::Break(BreakKind::Long)),
        "break_completed_short" => Some(Phase::BreakCompleted(BreakKind::Short)),
        "break_completed_long" => Some(Phase::BreakCompleted(BreakKind::Long)),
        _ => None,
    }
}

impl StatusSnapshot {
    fn to_fields(&self) -> Fields {
        vec![
            ("phase".to_string(), phase_wire(self.phase).to_string()),
            (
                "remaining_secs".to_string(),
                self.remaining_secs
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            ),
            ("task".to_string(), self.task.clone().unwrap_or_default()),
            ("cycle".to_string(), self.works_in_cycle.to_string()),
            ("daily".to_string(), self.daily.to_string()),
            ("total".to_string(), self.total.to_string()),
            (
                "suspend".to_string(),
                if self.suspend { "on" } else { "off" }.to_string(),
            ),
            (
                "suspend_error".to_string(),
                self.suspend_error.clone().unwrap_or_default(),
            ),
            ("woke_early".to_string(), self.woke_early.to_string()),
            (
                "sound_failures".to_string(),
                self.sound_failures.to_string(),
            ),
        ]
    }

    fn from_fields(fields: &Fields) -> Result<Self, IpcError> {
        let field = |key: &str| -> Result<Option<String>, IpcError> {
            let mut found = None;
            for (name, value) in fields {
                if name == key {
                    if found.is_some() {
                        return Err(IpcError::Protocol(format!("campo duplicado: {key}")));
                    }
                    found = Some(value.clone());
                }
            }
            Ok(found)
        };
        let required = |key: &str| -> Result<String, IpcError> {
            field(key)?.ok_or_else(|| IpcError::Protocol(format!("campo ausente: {key}")))
        };
        let phase_value = required("phase")?;
        let phase = phase_from_wire(&phase_value)
            .ok_or_else(|| IpcError::Protocol(format!("fase desconhecida: {phase_value}")))?;
        let remaining_secs = match required("remaining_secs")? {
            value if value.is_empty() => None,
            value => Some(
                value
                    .parse::<u64>()
                    .map_err(|_| IpcError::Protocol(format!("restante inválido: {value}")))?,
            ),
        };
        let task_raw = required("task")?;
        let task = if task_raw.is_empty() {
            None
        } else {
            Some(task_raw)
        };
        let works_in_cycle = required("cycle")?
            .parse::<u32>()
            .map_err(|_| IpcError::Protocol("ciclo inválido".into()))?;
        let daily = required("daily")?
            .parse::<u64>()
            .map_err(|_| IpcError::Protocol("diário inválido".into()))?;
        let total = required("total")?
            .parse::<u64>()
            .map_err(|_| IpcError::Protocol("total inválido".into()))?;
        let suspend = match required("suspend")?.as_str() {
            "on" => true,
            "off" => false,
            other => return Err(IpcError::Protocol(format!("suspensão inválida: {other}"))),
        };
        let suspend_error_raw = required("suspend_error")?;
        let suspend_error = if suspend_error_raw.is_empty() {
            None
        } else {
            Some(suspend_error_raw)
        };
        let woke_early = match required("woke_early")?.as_str() {
            "true" => true,
            "false" => false,
            other => return Err(IpcError::Protocol(format!("despertar inválido: {other}"))),
        };
        let sound_failures = match field("sound_failures")? {
            Some(value) => value
                .parse::<u64>()
                .map_err(|_| IpcError::Protocol("falhas de som inválidas".into()))?,
            None => 0,
        };
        Ok(Self {
            phase,
            remaining_secs,
            task,
            works_in_cycle,
            daily,
            total,
            suspend,
            suspend_error,
            woke_early,
            sound_failures,
        })
    }
}

pub struct InstanceClient {
    inner: IpcClient,
}

impl InstanceClient {
    pub fn connect(instance_path: &Path) -> Result<Option<Self>, IpcError> {
        Ok(connect_endpoint(instance_path)?.map(|inner| Self { inner }))
    }

    pub fn connect_or_spawn(instance_path: &Path, executable: &Path) -> Result<Self, IpcError> {
        Self::connect_or_spawn_with_env(instance_path, executable, &[])
    }

    pub fn connect_or_spawn_with_env(
        instance_path: &Path,
        executable: &Path,
        envs: &[(&str, &str)],
    ) -> Result<Self, IpcError> {
        Ok(Self {
            inner: ensure_running_with_env(instance_path, executable, envs)?,
        })
    }

    pub fn status(&mut self) -> Result<StatusSnapshot, IpcError> {
        let fields = self.inner.request_ok("STATUS", &[])?;
        StatusSnapshot::from_fields(&fields)
    }

    pub fn start(&mut self, request: &StartRequest) -> Result<(), IpcError> {
        let task = request.task.clone().unwrap_or_default();
        let work = request
            .work_minutes
            .map(|value| value.to_string())
            .unwrap_or_default();
        let pause = request
            .break_minutes
            .map(|value| value.to_string())
            .unwrap_or_default();
        let no_suspend = if request.no_suspend { "true" } else { "false" };
        self.inner
            .request_ok("START", &[&task, &work, &pause, no_suspend])?;
        Ok(())
    }

    pub fn pause(&mut self) -> Result<(), IpcError> {
        self.inner.request_ok("PAUSE", &[])?;
        Ok(())
    }

    pub fn resume(&mut self) -> Result<(), IpcError> {
        self.inner.request_ok("RESUME", &[])?;
        Ok(())
    }

    pub fn cancel(&mut self) -> Result<(), IpcError> {
        self.inner.request_ok("CANCEL", &[])?;
        Ok(())
    }

    pub fn edit_task(&mut self, task: Option<&str>) -> Result<(), IpcError> {
        self.inner.request_ok("EDIT_TASK", &[task.unwrap_or("")])?;
        Ok(())
    }

    pub fn attach(&mut self) -> Result<(), IpcError> {
        self.inner.request_ok("ATTACH", &[])?;
        Ok(())
    }

    pub fn detach(&mut self) -> Result<(), IpcError> {
        self.inner.request_ok("DETACH", &[])?;
        Ok(())
    }

    pub fn shutdown(&mut self) -> Result<(), IpcError> {
        self.inner.request_ok("SHUTDOWN", &[])?;
        Ok(())
    }
}

struct ServiceState<E: Environment> {
    env: E,
    cycle: Cycle,
    config_path: PathBuf,
    state_path: PathBuf,
    sound: Arc<dyn SoundPlayer>,
    suspender: Arc<dyn SuspendBackend>,
    sound_enabled: bool,
    sound_failures: u64,
    attached: usize,
    connections: usize,
    shutdown: bool,
}

impl<E: Environment> ServiceState<E> {
    fn tick(&mut self) -> Vec<Event> {
        let events = self.cycle.tick(&self.env);
        if self.sound_enabled {
            for event in &events {
                let count = match event {
                    Event::WorkFinished => 1,
                    Event::BreakFinished(_) => 3,
                };
                if self.sound.play(count).is_err() {
                    self.sound_failures = self.sound_failures.saturating_add(1);
                }
            }
        }
        if let Some(deadline) = self.cycle.pending_suspend() {
            self.persist();
            match self.suspender.suspend_until(deadline) {
                Ok(()) => {
                    self.cycle.suspend_returned(&self.env);
                }
                Err(error) => {
                    self.cycle.suspend_failed(error.to_string());
                }
            }
        }
        events
    }

    fn start(&mut self, options: StartOptions) -> Result<(), String> {
        let config = Config::load(&self.config_path).map_err(|error| error.to_string())?;
        self.cycle
            .start(&self.env, &config, options)
            .map_err(|error| error.to_string())?;
        self.sound_enabled = config.sound;
        Ok(())
    }

    fn pause(&mut self) -> Result<(), String> {
        self.cycle
            .pause(&self.env)
            .map_err(|error| error.to_string())
    }

    fn resume(&mut self) -> Result<(), String> {
        self.cycle
            .resume(&self.env)
            .map_err(|error| error.to_string())
    }

    fn cancel(&mut self) -> Result<(), String> {
        self.cycle.cancel().map_err(|error| error.to_string())
    }

    fn edit_task(&mut self, task: Option<String>) -> Result<(), String> {
        self.cycle
            .edit_task(task)
            .map_err(|error| error.to_string())
    }

    fn persist(&self) {
        let _ = PersistedState::from_cycle(&self.cycle).save(&self.state_path);
    }

    fn snapshot(&self) -> StatusSnapshot {
        StatusSnapshot {
            phase: self.cycle.phase(),
            remaining_secs: self
                .cycle
                .remaining(&self.env)
                .map(|duration| duration.as_secs()),
            task: self.cycle.task().map(str::to_string),
            works_in_cycle: self.cycle.works_in_cycle(),
            daily: self.cycle.stats().daily_for(self.env.today()),
            total: self.cycle.stats().total(),
            suspend: !self.cycle.no_suspend(),
            suspend_error: self.cycle.break_error().map(str::to_string),
            woke_early: self.cycle.woke_early(),
            sound_failures: self.sound_failures,
        }
    }
}

fn parse_start_args(args: &[String]) -> Result<StartOptions, String> {
    if args.len() != 4 {
        return Err("argumentos inválidos para start".to_string());
    }
    let task = if args[0].is_empty() {
        None
    } else {
        Some(args[0].clone())
    };
    let parse_optional = |name: &str, value: &str| -> Result<Option<u32>, String> {
        if value.is_empty() {
            Ok(None)
        } else {
            value
                .parse::<u32>()
                .map(Some)
                .map_err(|_| format!("{name} deve ser um inteiro não negativo"))
        }
    };
    let work_minutes = parse_optional("work", &args[1])?;
    let break_minutes = parse_optional("break", &args[2])?;
    let no_suspend = match args[3].as_str() {
        "true" => true,
        "false" => false,
        _ => return Err("no_suspend inválido".to_string()),
    };
    Ok(StartOptions {
        work_minutes,
        break_minutes,
        task,
        no_suspend,
    })
}

fn phase_keeps_alive(phase: Phase) -> bool {
    matches!(phase, Phase::Working | Phase::Paused | Phase::Break(_))
}

pub async fn serve_instance() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let state_path = default_state_path()?;
    let config_path = default_config_path()?;
    let instance_path = default_instance_path()?;
    let directory = instance_path
        .parent()
        .ok_or("caminho de instância sem diretório")?
        .to_path_buf();
    let Some(lock) = acquire_instance_lock(&directory)? else {
        return Ok(());
    };

    let env = SystemEnvironment;
    let today = env.today();
    let persisted = PersistedState::load(&state_path, today)?;
    let cycle = persisted.into_cycle(today);

    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let token = generate_token();
    let endpoint = Endpoint {
        port,
        token: token.clone(),
        pid: std::process::id(),
    };
    write_endpoint(&instance_path, &endpoint)?;

    let state = Arc::new(Mutex::new(ServiceState::<SystemEnvironment> {
        env,
        cycle,
        config_path,
        state_path,
        sound: Arc::new(SystemSound),
        suspender: Arc::new(SystemSuspender::new()),
        sound_enabled: false,
        sound_failures: 0,
        attached: 0,
        connections: 0,
        shutdown: false,
    }));
    let had_client = Arc::new(AtomicBool::new(false));
    let started = Instant::now();
    let mut idle_since: Option<Instant> = None;
    let mut ticker = tokio::time::interval(TICK_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            _ = ticker.tick() => {}
            accepted = listener.accept() => {
                if let Ok((stream, _)) = accepted {
                    state.lock().await.connections += 1;
                    let connection_state = Arc::clone(&state);
                    let cleanup_state = Arc::clone(&state);
                    let token = token.clone();
                    let had_client = Arc::clone(&had_client);
                    tokio::spawn(async move {
                        handle_connection(stream, token, connection_state, had_client).await;
                        let mut service = cleanup_state.lock().await;
                        service.connections = service.connections.saturating_sub(1);
                    });
                }
            }
        }

        let (shutdown, active, attached, connections) = {
            let mut service = state.lock().await;
            let events = service.tick();
            if !events.is_empty() {
                service.persist();
            }
            (
                service.shutdown,
                phase_keeps_alive(service.cycle.phase()),
                service.attached,
                service.connections,
            )
        };
        if shutdown {
            break;
        }
        if !had_client.load(Ordering::Relaxed) {
            if started.elapsed() >= STARTUP_TIMEOUT {
                break;
            }
        } else if !active && attached == 0 && connections == 0 {
            let since = *idle_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= IDLE_EXIT_DELAY {
                break;
            }
        } else {
            idle_since = None;
        }
    }

    remove_endpoint_if_owned(&instance_path, &token);
    drop(lock);
    Ok(())
}

async fn read_limited_line(
    reader: &mut BufReader<OwnedReadHalf>,
) -> std::io::Result<Option<String>> {
    let mut bytes = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if bytes.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(position) = available.iter().position(|&byte| byte == b'\n') {
            if bytes.len() + position > MAX_LINE_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "linha longa demais",
                ));
            }
            bytes.extend_from_slice(&available[..position]);
            reader.consume(position + 1);
            break;
        }
        let length = available.len();
        if bytes.len() + length > MAX_LINE_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "linha longa demais",
            ));
        }
        bytes.extend_from_slice(available);
        reader.consume(length);
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "UTF-8 inválido"))
}

async fn handle_connection(
    stream: TcpStream,
    token: String,
    state: Arc<Mutex<ServiceState<SystemEnvironment>>>,
    had_client: Arc<AtomicBool>,
) {
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);

    let Some(line) = read_limited_line(&mut reader).await.ok().flatten() else {
        return;
    };
    let auth_ok = match parse_command(line.trim_end_matches(['\r', '\n'])) {
        Ok((command, args)) => command == "HELLO" && args.len() == 1 && args[0] == token,
        Err(_) => false,
    };
    if !auth_ok {
        let _ = writer
            .write_all(format_err("autenticação inválida").as_bytes())
            .await;
        let _ = writer.flush().await;
        return;
    }
    had_client.store(true, Ordering::Relaxed);
    if writer.write_all(b"OK\n").await.is_err() || writer.flush().await.is_err() {
        return;
    }

    let mut attached = false;
    loop {
        let line = match read_limited_line(&mut reader).await {
            Ok(Some(line)) => line,
            Ok(None) | Err(_) => break,
        };
        let (command, args) = match parse_command(line.trim_end_matches(['\r', '\n'])) {
            Ok(parsed) => parsed,
            Err(error) => {
                if writer
                    .write_all(format_err(&error.to_string()).as_bytes())
                    .await
                    .is_err()
                {
                    break;
                }
                let _ = writer.flush().await;
                continue;
            }
        };
        let mut stop = false;
        let response = match command.as_str() {
            "STATUS" if args.is_empty() => {
                let mut service = state.lock().await;
                let events = service.tick();
                if !events.is_empty() {
                    service.persist();
                }
                let fields = service.snapshot().to_fields();
                let formatted = fields
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.clone()))
                    .collect::<Vec<_>>();
                format_ok(&formatted)
            }
            "START" => match parse_start_args(&args) {
                Ok(options) => {
                    let mut service = state.lock().await;
                    match service.start(options) {
                        Ok(()) => "OK\n".to_string(),
                        Err(message) => format_err(&message),
                    }
                }
                Err(message) => format_err(&message),
            },
            "PAUSE" if args.is_empty() => {
                let mut service = state.lock().await;
                match service.pause() {
                    Ok(()) => "OK\n".to_string(),
                    Err(message) => format_err(&message),
                }
            }
            "RESUME" if args.is_empty() => {
                let mut service = state.lock().await;
                match service.resume() {
                    Ok(()) => "OK\n".to_string(),
                    Err(message) => format_err(&message),
                }
            }
            "CANCEL" if args.is_empty() => {
                let mut service = state.lock().await;
                match service.cancel() {
                    Ok(()) => "OK\n".to_string(),
                    Err(message) => format_err(&message),
                }
            }
            "EDIT_TASK" => {
                if args.len() != 1 {
                    format_err("argumentos inválidos para edit_task")
                } else {
                    let mut service = state.lock().await;
                    let task = if args[0].is_empty() {
                        None
                    } else {
                        Some(args[0].clone())
                    };
                    match service.edit_task(task) {
                        Ok(()) => "OK\n".to_string(),
                        Err(message) => format_err(&message),
                    }
                }
            }
            "ATTACH" if args.is_empty() => {
                if !attached {
                    state.lock().await.attached += 1;
                    attached = true;
                }
                "OK\n".to_string()
            }
            "DETACH" if args.is_empty() => {
                if attached {
                    let mut service = state.lock().await;
                    service.attached = service.attached.saturating_sub(1);
                    attached = false;
                }
                "OK\n".to_string()
            }
            "SHUTDOWN" if args.is_empty() => {
                stop = true;
                "OK\n".to_string()
            }
            _ => format_err("comando desconhecido"),
        };
        if writer.write_all(response.as_bytes()).await.is_err() || writer.flush().await.is_err() {
            stop = true;
        }
        if stop {
            if command == "SHUTDOWN" {
                state.lock().await.shutdown = true;
            }
            break;
        }
    }

    if attached {
        let mut service = state.lock().await;
        service.attached = service.attached.saturating_sub(1);
    }
}

pub fn format_status(snapshot: &StatusSnapshot) -> String {
    let mut lines = vec![
        "fonte: normal".to_string(),
        format!("fase: {}", phase_label(snapshot.phase)),
    ];
    if let Some(secs) = snapshot.remaining_secs {
        lines.push(format!("restante: {:02}:{:02}", secs / 60, secs % 60));
    }
    lines.push(format!(
        "tarefa: {}",
        snapshot.task.as_deref().unwrap_or("nenhuma")
    ));
    lines.push(format!("ciclo: {}", snapshot.works_in_cycle));
    lines.push(format!(
        "suspensão: {}",
        if snapshot.suspend {
            "ligada"
        } else {
            "desligada"
        }
    ));
    if let Some(error) = snapshot.suspend_error.as_deref() {
        lines.push(format!("erro de suspensão: {error}"));
    }
    if snapshot.woke_early {
        lines.push("despertar: antecipado".to_string());
    }
    lines.push("SP: não conectado".to_string());
    lines.join("\n")
}

pub fn format_status_json(snapshot: &StatusSnapshot) -> String {
    format!(
        "{{\"running\":true,\"source\":\"normal\",\"phase\":{},\"remaining_seconds\":{},\"task\":{},\"cycle\":{},\"suspend\":{},\"suspend_error\":{},\"woke_early\":{},\"sp_connected\":false}}",
        crate::json::quote(phase_wire(snapshot.phase)),
        crate::json::optional_u64(snapshot.remaining_secs),
        crate::json::optional_string(snapshot.task.as_deref()),
        snapshot.works_in_cycle,
        snapshot.suspend,
        crate::json::optional_string(snapshot.suspend_error.as_deref()),
        snapshot.woke_early
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::LocalDate;
    use crate::clock::testing::FakeEnvironment;
    use crate::config::Config;
    use crate::cycle::{BreakKind, StartOptions};
    use crate::ipc;
    use crate::ipc::Response;
    use crate::suspend::SuspendError;
    use crate::suspend::testing::{FakeSuspend, FakeSuspendAction};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn phase_wire_roundtrip() {
        let phases = [
            Phase::Idle,
            Phase::Working,
            Phase::Paused,
            Phase::Break(BreakKind::Short),
            Phase::Break(BreakKind::Long),
            Phase::BreakCompleted(BreakKind::Short),
            Phase::BreakCompleted(BreakKind::Long),
        ];
        for phase in phases {
            let wire = phase_wire(phase);
            assert_eq!(phase_from_wire(wire), Some(phase));
        }
        assert_eq!(phase_from_wire("desconhecida"), None);
    }

    #[test]
    fn status_snapshot_fields_roundtrip() {
        let snapshot = StatusSnapshot {
            phase: Phase::Paused,
            remaining_secs: Some(125),
            task: Some("escrever\ttestes".to_string()),
            works_in_cycle: 2,
            daily: 3,
            total: 9,
            suspend: false,
            suspend_error: Some("sem permissão".to_string()),
            woke_early: true,
            sound_failures: 3,
        };
        let fields = snapshot.to_fields();
        assert_eq!(StatusSnapshot::from_fields(&fields).unwrap(), snapshot);
        let legacy: Fields = fields
            .iter()
            .filter(|(key, _)| key != "sound_failures")
            .cloned()
            .collect();
        assert_eq!(
            StatusSnapshot::from_fields(&legacy).unwrap().sound_failures,
            0
        );
        let cloneless = StatusSnapshot {
            phase: Phase::Idle,
            remaining_secs: None,
            task: None,
            works_in_cycle: 0,
            daily: 0,
            total: 0,
            suspend: true,
            suspend_error: None,
            woke_early: false,
            sound_failures: 0,
        };
        assert_eq!(
            StatusSnapshot::from_fields(&cloneless.to_fields()).unwrap(),
            cloneless
        );
    }

    #[test]
    fn active_phases_keep_instance_alive() {
        assert!(!phase_keeps_alive(Phase::Idle));
        assert!(!phase_keeps_alive(Phase::BreakCompleted(BreakKind::Short)));
        assert!(phase_keeps_alive(Phase::Working));
        assert!(phase_keeps_alive(Phase::Paused));
        assert!(phase_keeps_alive(Phase::Break(BreakKind::Short)));
    }

    #[test]
    fn status_format_includes_phase_and_timer() {
        let text = format_status(&StatusSnapshot {
            phase: Phase::Working,
            remaining_secs: Some(65),
            task: Some("tarefa".to_string()),
            works_in_cycle: 1,
            daily: 1,
            total: 4,
            suspend: true,
            suspend_error: None,
            woke_early: false,
            sound_failures: 0,
        });
        assert!(text.contains("fonte: normal"));
        assert!(text.contains("fase: trabalhando"));
        assert!(text.contains("restante: 01:05"));
        assert!(text.contains("tarefa: tarefa"));
        assert!(text.contains("ciclo: 1"));
        assert!(text.contains("suspensão: ligada"));
        assert!(!text.contains("erro de suspensão"));
        assert!(!text.contains("despertar: antecipado"));
        assert!(text.contains("SP: não conectado"));
    }

    #[test]
    fn status_format_reports_suspend_error_and_early_wake() {
        let snapshot = StatusSnapshot {
            phase: Phase::Break(BreakKind::Short),
            remaining_secs: Some(40),
            task: None,
            works_in_cycle: 1,
            daily: 1,
            total: 1,
            suspend: true,
            suspend_error: Some("permissão insuficiente".to_string()),
            woke_early: true,
            sound_failures: 0,
        };
        let text = format_status(&snapshot);
        assert!(text.contains("erro de suspensão: permissão insuficiente"));
        assert!(text.contains("despertar: antecipado"));
        let json = format_status_json(&snapshot);
        assert!(json.contains("\"suspend_error\":\"permissão insuficiente\""));
        assert!(json.contains("\"woke_early\":true"));
    }

    #[test]
    fn status_json_is_valid_and_escapes_task() {
        let snapshot = StatusSnapshot {
            phase: Phase::Paused,
            remaining_secs: Some(90),
            task: Some("a\"b\nc".to_string()),
            works_in_cycle: 2,
            daily: 1,
            total: 4,
            suspend: false,
            suspend_error: Some("a\"b".to_string()),
            woke_early: false,
            sound_failures: 0,
        };
        let text = format_status_json(&snapshot);
        assert!(text.contains("\"running\":true"));
        assert!(text.contains("\"source\":\"normal\""));
        assert!(text.contains("\"phase\":\"paused\""));
        assert!(text.contains("\"remaining_seconds\":90"));
        assert!(text.contains("\"task\":\"a\\\"b\\nc\""));
        assert!(text.contains("\"cycle\":2"));
        assert!(text.contains("\"suspend\":false"));
        assert!(text.contains("\"suspend_error\":\"a\\\"b\""));
        assert!(text.contains("\"woke_early\":false"));
        assert!(text.contains("\"sp_connected\":false"));
    }

    #[test]
    fn response_errors_surface_as_protocol() {
        let response = ipc::parse_response("ERR\tfalhou").unwrap();
        assert_eq!(response, Response::Err("falhou".to_string()));
    }

    #[test]
    fn tick_persists_work_event_to_state_file() {
        let day = LocalDate::new(2026, 12, 28);
        let env = FakeEnvironment::new(UNIX_EPOCH, day);
        let config = Config {
            work_minutes: 1,
            break_minutes: 1,
            long_break_minutes: 0,
            long_break_every: 4,
            sound: true,
            sp_token: None,
        };
        let mut cycle = Cycle::new(day);
        cycle.start(&env, &config, StartOptions::default()).unwrap();
        env.advance(Duration::from_secs(60));

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "blackoutty-instance-tick-{}-{nanos}",
            std::process::id()
        ));
        let state_path = dir.join("blackoutty").join("state");
        let fake = Arc::new(FakeSound::new());
        let sound: Arc<dyn SoundPlayer> = fake.clone();
        let suspender: Arc<dyn SuspendBackend> =
            Arc::new(FakeSuspend::wake_at_deadline(env.clone()));
        let mut state = ServiceState {
            env,
            cycle,
            config_path: dir.join("blackoutty").join("config"),
            state_path: state_path.clone(),
            sound,
            suspender,
            sound_enabled: true,
            sound_failures: 0,
            attached: 0,
            connections: 0,
            shutdown: false,
        };
        let events = state.tick();
        assert_eq!(events, vec![Event::WorkFinished]);
        assert_eq!(fake.calls(), vec![1]);
        state.persist();

        let loaded = PersistedState::load(&state_path, day).unwrap();
        assert_eq!(loaded.daily, 1);
        assert_eq!(loaded.total, 1);
        assert_eq!(loaded.works_in_cycle, 1);
        fs::remove_dir_all(dir).unwrap();
    }

    use crate::sound::SoundPlayer;
    use crate::sound::testing::FakeSound;

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "blackoutty-instance-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(dir.join("blackoutty")).unwrap();
        dir
    }

    fn write_config(dir: &Path, content: &str) {
        fs::create_dir_all(dir.join("blackoutty")).unwrap();
        fs::write(dir.join("blackoutty").join("config"), content).unwrap();
    }

    fn make_service_with_suspender(
        env: FakeEnvironment,
        cycle: Cycle,
        dir: &Path,
        sound: Arc<dyn SoundPlayer>,
        suspender: Arc<dyn SuspendBackend>,
    ) -> ServiceState<FakeEnvironment> {
        ServiceState {
            env,
            cycle,
            config_path: dir.join("blackoutty").join("config"),
            state_path: dir.join("blackoutty").join("state"),
            sound,
            suspender,
            sound_enabled: false,
            sound_failures: 0,
            attached: 0,
            connections: 0,
            shutdown: false,
        }
    }

    fn make_service(
        env: FakeEnvironment,
        cycle: Cycle,
        dir: &Path,
        sound: Arc<dyn SoundPlayer>,
    ) -> ServiceState<FakeEnvironment> {
        let suspender: Arc<dyn SuspendBackend> =
            Arc::new(FakeSuspend::wake_at_deadline(env.clone()));
        make_service_with_suspender(env, cycle, dir, sound, suspender)
    }

    #[test]
    fn service_cycle_plays_notices_and_persists_counts_once() {
        let day = LocalDate::new(2026, 12, 28);
        let env = FakeEnvironment::new(UNIX_EPOCH, day);
        let dir = temp_root("cycle-sound");
        write_config(
            &dir,
            "work = 1\nbreak = 1\nlong_break = 0\nlong_break_every = 4\nsound = true\n",
        );
        let fake = Arc::new(FakeSound::new());
        let sound: Arc<dyn SoundPlayer> = fake.clone();
        let mut state = make_service(env, Cycle::new(day), &dir, sound);
        let countdown = StartOptions {
            no_suspend: true,
            ..Default::default()
        };

        state.start(countdown.clone()).unwrap();
        state.cancel().unwrap();
        state.start(countdown.clone()).unwrap();
        state.env.advance(Duration::from_secs(30));
        state.pause().unwrap();
        state.resume().unwrap();
        assert!(fake.calls().is_empty());

        write_config(
            &dir,
            "work = 1\nbreak = 1\nlong_break = 0\nlong_break_every = 4\nsound = false\n",
        );
        state.env.advance(Duration::from_secs(30));
        assert_eq!(state.tick(), vec![Event::WorkFinished]);
        assert_eq!(state.cycle.phase(), Phase::Break(BreakKind::Short));
        assert_eq!(state.cycle.works_in_cycle(), 1);
        assert_eq!(state.cycle.stats().daily(), 1);
        assert_eq!(state.cycle.stats().total(), 1);
        assert_eq!(fake.calls(), vec![1]);
        state.persist();

        assert_eq!(state.tick(), vec![]);
        assert_eq!(fake.calls(), vec![1]);

        state.env.advance(Duration::from_secs(60));
        assert_eq!(state.tick(), vec![Event::BreakFinished(BreakKind::Short)]);
        assert_eq!(state.cycle.phase(), Phase::BreakCompleted(BreakKind::Short));
        assert_eq!(state.cycle.works_in_cycle(), 1);
        assert_eq!(fake.calls(), vec![1, 3]);
        state.persist();
        assert_eq!(state.tick(), vec![]);
        assert_eq!(fake.calls(), vec![1, 3]);

        let snapshot = state.snapshot();
        assert_eq!(snapshot.phase, Phase::BreakCompleted(BreakKind::Short));
        assert_eq!(snapshot.works_in_cycle, 1);
        assert_eq!(snapshot.daily, 1);
        assert_eq!(snapshot.total, 1);
        let text = format_status(&snapshot);
        assert!(text.contains("pausa concluída"));
        assert!(text.contains("ciclo: 1"));
        let json = format_status_json(&snapshot);
        assert!(json.contains("\"phase\":\"break_completed_short\""));
        assert!(json.contains("\"cycle\":1"));

        let loaded = PersistedState::load(&state.state_path, day).unwrap();
        assert_eq!(loaded.daily, 1);
        assert_eq!(loaded.total, 1);
        assert_eq!(loaded.works_in_cycle, 1);

        state.start(countdown).unwrap();
        state.env.advance(Duration::from_secs(60));
        assert_eq!(state.tick(), vec![Event::WorkFinished]);
        assert_eq!(state.cycle.phase(), Phase::Break(BreakKind::Short));
        assert_eq!(fake.calls(), vec![1, 3]);

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn service_long_break_resets_cycle_only_after_completion() {
        let day = LocalDate::new(2026, 12, 28);
        let env = FakeEnvironment::new(UNIX_EPOCH, day);
        let dir = temp_root("long-break");
        write_config(
            &dir,
            "work = 1\nbreak = 1\nlong_break = 2\nlong_break_every = 2\nsound = true\n",
        );
        let fake = Arc::new(FakeSound::new());
        let sound: Arc<dyn SoundPlayer> = fake.clone();
        let mut state = make_service(env, Cycle::new(day), &dir, sound);

        state.start(StartOptions::default()).unwrap();
        state.env.advance(Duration::from_secs(60));
        assert_eq!(state.tick(), vec![Event::WorkFinished]);
        assert_eq!(state.cycle.phase(), Phase::Break(BreakKind::Short));
        state.env.advance(Duration::from_secs(60));
        assert_eq!(state.tick(), vec![Event::BreakFinished(BreakKind::Short)]);
        assert_eq!(state.cycle.works_in_cycle(), 1);
        assert_eq!(fake.calls(), vec![1, 3]);

        state.start(StartOptions::default()).unwrap();
        state.env.advance(Duration::from_secs(60));
        assert_eq!(state.tick(), vec![Event::WorkFinished]);
        assert_eq!(state.cycle.phase(), Phase::Break(BreakKind::Long));
        assert_eq!(state.cycle.works_in_cycle(), 2);
        assert_eq!(state.cycle.stats().total(), 2);
        assert_eq!(fake.calls(), vec![1, 3, 1]);

        state.env.advance(Duration::from_secs(120));
        assert_eq!(state.tick(), vec![Event::BreakFinished(BreakKind::Long)]);
        assert_eq!(state.cycle.phase(), Phase::BreakCompleted(BreakKind::Long));
        assert_eq!(state.cycle.works_in_cycle(), 0);
        assert_eq!(state.cycle.stats().total(), 2);
        assert_eq!(fake.calls(), vec![1, 3, 1, 3]);
        state.persist();

        let loaded = PersistedState::load(&state.state_path, day).unwrap();
        assert_eq!(loaded.daily, 2);
        assert_eq!(loaded.total, 2);
        assert_eq!(loaded.works_in_cycle, 0);

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn service_silent_config_and_sound_failure_keep_flow_and_state() {
        let day = LocalDate::new(2026, 12, 28);

        let silent_env = FakeEnvironment::new(UNIX_EPOCH, day);
        let silent_dir = temp_root("silent");
        write_config(
            &silent_dir,
            "work = 1\nbreak = 1\nlong_break = 0\nlong_break_every = 4\nsound = false\n",
        );
        let silent_fake = Arc::new(FakeSound::new());
        let silent_sound: Arc<dyn SoundPlayer> = silent_fake.clone();
        let mut silent = make_service(silent_env, Cycle::new(day), &silent_dir, silent_sound);
        silent.start(StartOptions::default()).unwrap();
        silent.env.advance(Duration::from_secs(60));
        silent.tick();
        silent.env.advance(Duration::from_secs(60));
        silent.tick();
        assert_eq!(
            silent.cycle.phase(),
            Phase::BreakCompleted(BreakKind::Short)
        );
        assert!(silent_fake.calls().is_empty());
        silent.persist();
        let loaded = PersistedState::load(&silent.state_path, day).unwrap();
        assert_eq!(loaded.daily, 1);
        assert_eq!(loaded.total, 1);
        assert_eq!(loaded.works_in_cycle, 1);
        fs::remove_dir_all(silent_dir).unwrap();

        let failing_env = FakeEnvironment::new(UNIX_EPOCH, day);
        let failing_dir = temp_root("failing-sound");
        write_config(
            &failing_dir,
            "work = 1\nbreak = 1\nlong_break = 0\nlong_break_every = 4\nsound = true\n",
        );
        let failing_fake = Arc::new(FakeSound::failing());
        let failing_sound: Arc<dyn SoundPlayer> = failing_fake.clone();
        let mut failing = make_service(failing_env, Cycle::new(day), &failing_dir, failing_sound);
        failing.start(StartOptions::default()).unwrap();
        failing.env.advance(Duration::from_secs(60));
        assert_eq!(failing.tick(), vec![Event::WorkFinished]);
        failing.env.advance(Duration::from_secs(60));
        assert_eq!(failing.tick(), vec![Event::BreakFinished(BreakKind::Short)]);
        assert_eq!(
            failing.cycle.phase(),
            Phase::BreakCompleted(BreakKind::Short)
        );
        assert_eq!(failing.cycle.works_in_cycle(), 1);
        assert_eq!(failing.cycle.stats().total(), 1);
        assert_eq!(failing_fake.calls(), vec![1, 3]);
        failing.persist();
        let snapshot = failing.snapshot();
        assert_eq!(snapshot.phase, Phase::BreakCompleted(BreakKind::Short));
        assert_eq!(snapshot.works_in_cycle, 1);
        assert_eq!(snapshot.daily, 1);
        assert_eq!(snapshot.total, 1);
        assert_eq!(snapshot.sound_failures, 2);
        let loaded = PersistedState::load(&failing.state_path, day).unwrap();
        assert_eq!(loaded.daily, 1);
        assert_eq!(loaded.total, 1);
        assert_eq!(loaded.works_in_cycle, 1);
        fs::remove_dir_all(failing_dir).unwrap();
    }

    #[test]
    fn service_suspends_work_end_and_wakes_at_break_deadline_with_sounds() {
        let day = LocalDate::new(2026, 12, 28);
        let env = FakeEnvironment::new(UNIX_EPOCH, day);
        let dir = temp_root("suspend-wake");
        write_config(
            &dir,
            "work = 1\nbreak = 1\nlong_break = 0\nlong_break_every = 4\nsound = true\n",
        );
        let fake = Arc::new(FakeSound::new());
        let sound: Arc<dyn SoundPlayer> = fake.clone();
        let suspend = Arc::new(FakeSuspend::wake_at_deadline(env.clone()));
        let suspender: Arc<dyn SuspendBackend> = suspend.clone();
        let mut state =
            make_service_with_suspender(env.clone(), Cycle::new(day), &dir, sound, suspender);

        state.start(StartOptions::default()).unwrap();
        state.env.advance(Duration::from_secs(60));
        assert_eq!(state.tick(), vec![Event::WorkFinished]);
        assert_eq!(suspend.calls(), vec![UNIX_EPOCH + Duration::from_secs(120)]);
        assert_eq!(fake.calls(), vec![1]);
        assert_eq!(state.cycle.phase(), Phase::Break(BreakKind::Short));
        assert_eq!(state.env.now(), UNIX_EPOCH + Duration::from_secs(120));
        let snapshot = state.snapshot();
        assert!(snapshot.suspend);
        assert_eq!(snapshot.suspend_error, None);
        assert!(!snapshot.woke_early);

        assert_eq!(state.tick(), vec![Event::BreakFinished(BreakKind::Short)]);
        assert_eq!(fake.calls(), vec![1, 3]);
        assert_eq!(state.cycle.phase(), Phase::BreakCompleted(BreakKind::Short));
        assert_eq!(suspend.calls().len(), 1);

        let loaded = PersistedState::load(&state.state_path, day).unwrap();
        assert_eq!(loaded.daily, 1);
        assert_eq!(loaded.total, 1);
        assert_eq!(loaded.works_in_cycle, 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn service_suspend_failure_reports_error_and_uses_countdown_sounds() {
        let day = LocalDate::new(2026, 12, 28);
        let env = FakeEnvironment::new(UNIX_EPOCH, day);
        let dir = temp_root("suspend-fail");
        write_config(
            &dir,
            "work = 1\nbreak = 1\nlong_break = 0\nlong_break_every = 4\nsound = true\n",
        );
        let fake = Arc::new(FakeSound::new());
        let sound: Arc<dyn SoundPlayer> = fake.clone();
        let suspend = Arc::new(FakeSuspend::with_actions(
            env.clone(),
            vec![FakeSuspendAction::Fail(SuspendError::Permission(
                "negada".to_string(),
            ))],
        ));
        let suspender: Arc<dyn SuspendBackend> = suspend.clone();
        let mut state =
            make_service_with_suspender(env.clone(), Cycle::new(day), &dir, sound, suspender);

        state.start(StartOptions::default()).unwrap();
        state.env.advance(Duration::from_secs(60));
        assert_eq!(state.tick(), vec![Event::WorkFinished]);
        assert_eq!(suspend.calls().len(), 1);
        assert_eq!(fake.calls(), vec![1]);
        assert_eq!(state.cycle.phase(), Phase::Break(BreakKind::Short));
        assert_eq!(state.env.now(), UNIX_EPOCH + Duration::from_secs(60));
        let snapshot = state.snapshot();
        let error = snapshot.suspend_error.clone().unwrap();
        assert!(error.contains("permissão insuficiente"));
        assert!(!snapshot.woke_early);
        let text = format_status(&snapshot);
        assert!(text.contains("erro de suspensão: permissão insuficiente"));
        let json = format_status_json(&snapshot);
        assert!(json.contains("\"suspend_error\":\"permissão insuficiente"));

        state.env.advance(Duration::from_secs(60));
        assert_eq!(state.tick(), vec![Event::BreakFinished(BreakKind::Short)]);
        assert_eq!(fake.calls(), vec![1, 3]);
        assert_eq!(suspend.calls().len(), 1);
        assert_eq!(state.snapshot().suspend_error, None);
        assert_eq!(state.cycle.phase(), Phase::BreakCompleted(BreakKind::Short));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn service_early_wake_keeps_remaining_time_without_resuspending() {
        let day = LocalDate::new(2026, 12, 28);
        let env = FakeEnvironment::new(UNIX_EPOCH, day);
        let dir = temp_root("suspend-early");
        write_config(
            &dir,
            "work = 1\nbreak = 2\nlong_break = 0\nlong_break_every = 4\nsound = true\n",
        );
        let fake = Arc::new(FakeSound::new());
        let sound: Arc<dyn SoundPlayer> = fake.clone();
        let suspend = Arc::new(FakeSuspend::with_actions(
            env.clone(),
            vec![FakeSuspendAction::EarlyWake(Duration::from_secs(20))],
        ));
        let suspender: Arc<dyn SuspendBackend> = suspend.clone();
        let mut state =
            make_service_with_suspender(env.clone(), Cycle::new(day), &dir, sound, suspender);

        state.start(StartOptions::default()).unwrap();
        state.env.advance(Duration::from_secs(60));
        assert_eq!(state.tick(), vec![Event::WorkFinished]);
        assert_eq!(suspend.calls(), vec![UNIX_EPOCH + Duration::from_secs(180)]);
        assert_eq!(state.env.now(), UNIX_EPOCH + Duration::from_secs(80));
        assert_eq!(fake.calls(), vec![1]);
        let snapshot = state.snapshot();
        assert!(snapshot.woke_early);
        assert_eq!(snapshot.suspend_error, None);
        assert_eq!(snapshot.remaining_secs, Some(100));

        state.env.advance(Duration::from_secs(100));
        assert_eq!(state.tick(), vec![Event::BreakFinished(BreakKind::Short)]);
        assert_eq!(fake.calls(), vec![1, 3]);
        assert_eq!(suspend.calls().len(), 1);
        assert!(!state.snapshot().woke_early);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn service_no_suspend_skips_backend_and_keeps_countdown() {
        let day = LocalDate::new(2026, 12, 28);
        let env = FakeEnvironment::new(UNIX_EPOCH, day);
        let dir = temp_root("no-suspend");
        write_config(
            &dir,
            "work = 1\nbreak = 1\nlong_break = 0\nlong_break_every = 4\nsound = true\n",
        );
        let fake = Arc::new(FakeSound::new());
        let sound: Arc<dyn SoundPlayer> = fake.clone();
        let suspend = Arc::new(FakeSuspend::wake_at_deadline(env.clone()));
        let suspender: Arc<dyn SuspendBackend> = suspend.clone();
        let mut state =
            make_service_with_suspender(env.clone(), Cycle::new(day), &dir, sound, suspender);

        state
            .start(StartOptions {
                no_suspend: true,
                ..Default::default()
            })
            .unwrap();
        state.env.advance(Duration::from_secs(60));
        assert_eq!(state.tick(), vec![Event::WorkFinished]);
        assert!(suspend.calls().is_empty());
        assert_eq!(fake.calls(), vec![1]);
        assert_eq!(state.env.now(), UNIX_EPOCH + Duration::from_secs(60));
        assert!(!state.snapshot().suspend);

        state.env.advance(Duration::from_secs(60));
        assert_eq!(state.tick(), vec![Event::BreakFinished(BreakKind::Short)]);
        assert_eq!(fake.calls(), vec![1, 3]);
        assert!(suspend.calls().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn service_edit_task_respects_allowed_phases() {
        let day = LocalDate::new(2026, 12, 28);
        let env = FakeEnvironment::new(UNIX_EPOCH, day);
        let dir = temp_root("edit-task");
        write_config(
            &dir,
            "work = 1\nbreak = 1\nlong_break = 0\nlong_break_every = 4\nsound = true\n",
        );
        let fake = Arc::new(FakeSound::new());
        let sound: Arc<dyn SoundPlayer> = fake.clone();
        let mut state = make_service(env, Cycle::new(day), &dir, sound);

        state.edit_task(Some("ocioso".to_string())).unwrap();
        assert_eq!(state.snapshot().task.as_deref(), Some("ocioso"));
        state
            .start(StartOptions {
                no_suspend: true,
                ..Default::default()
            })
            .unwrap();
        let error = state.edit_task(Some("durante".to_string())).unwrap_err();
        assert!(error.contains("não pode ser editada"));
        assert_eq!(state.snapshot().task.as_deref(), Some("ocioso"));
        state.pause().unwrap();
        state.edit_task(Some("pausado".to_string())).unwrap();
        assert_eq!(state.snapshot().task.as_deref(), Some("pausado"));
        state.edit_task(None).unwrap();
        assert_eq!(state.snapshot().task, None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn service_sound_disabled_still_uses_suspend_backend() {
        let day = LocalDate::new(2026, 12, 28);
        let env = FakeEnvironment::new(UNIX_EPOCH, day);
        let dir = temp_root("silent-suspend");
        write_config(
            &dir,
            "work = 1\nbreak = 1\nlong_break = 0\nlong_break_every = 4\nsound = false\n",
        );
        let fake = Arc::new(FakeSound::new());
        let sound: Arc<dyn SoundPlayer> = fake.clone();
        let suspend = Arc::new(FakeSuspend::wake_at_deadline(env.clone()));
        let suspender: Arc<dyn SuspendBackend> = suspend.clone();
        let mut state =
            make_service_with_suspender(env.clone(), Cycle::new(day), &dir, sound, suspender);

        state.start(StartOptions::default()).unwrap();
        state.env.advance(Duration::from_secs(60));
        assert_eq!(state.tick(), vec![Event::WorkFinished]);
        assert_eq!(suspend.calls().len(), 1);
        assert!(fake.calls().is_empty());
        assert_eq!(state.tick(), vec![Event::BreakFinished(BreakKind::Short)]);
        assert!(fake.calls().is_empty());
        assert_eq!(suspend.calls().len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
}
