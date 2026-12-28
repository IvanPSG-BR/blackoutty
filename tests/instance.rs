use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use blackoutty::clock::{Environment, SystemEnvironment};
use blackoutty::cycle::Phase;
use blackoutty::instance::InstanceClient;
use blackoutty::ipc::read_endpoint;

struct TempEnv {
    root: PathBuf,
    data: PathBuf,
    config: PathBuf,
}

impl TempEnv {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "blackoutty-instance-{label}-{}-{nanos}",
            std::process::id()
        ));
        let data = root.join("data");
        let config = root.join("config");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&config).unwrap();
        Self { root, data, config }
    }

    fn endpoint_path(&self) -> PathBuf {
        self.data.join("blackoutty").join("instance")
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_blackoutty"));
        command
            .args(args)
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("LOCALAPPDATA", &self.data)
            .env("APPDATA", &self.config)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, args: &[&str]) -> std::process::Output {
        self.command(args).output().unwrap()
    }
}

impl Drop for TempEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct ChildGuard {
    child: Child,
}

impl ChildGuard {
    fn spawn(mut command: Command) -> Self {
        Self {
            child: command.spawn().unwrap(),
        }
    }

    fn wait_until_exit(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if self.child.try_wait().unwrap().is_some() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn wait_for_endpoint(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if read_endpoint(path).is_some() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "endpoint não apareceu em {}",
            path.display()
        );
        sleep(Duration::from_millis(20));
    }
}

fn wait_for_endpoint_removal(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if read_endpoint(path).is_none() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "endpoint não foi removido em {}",
            path.display()
        );
        sleep(Duration::from_millis(20));
    }
}

#[test]
fn status_without_instance_does_not_start_or_create_files() {
    let env = TempEnv::new("status-absent");
    let output = env.run(&["status"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("não há execução"), "saída: {stdout}");
    assert!(!env.endpoint_path().exists());
    assert!(!env.data.join("blackoutty").exists());
}

#[test]
fn single_instance_accepts_status_and_shutdown() {
    let env = TempEnv::new("single");
    let endpoint_path = env.endpoint_path();
    let mut server = ChildGuard::spawn(env.command(&["--serve-instance"]));
    wait_for_endpoint(&endpoint_path);

    let mut attached = InstanceClient::connect(&endpoint_path).unwrap().unwrap();
    attached.attach().unwrap();

    let mut duplicate = ChildGuard::spawn(env.command(&["--serve-instance"]));
    assert!(duplicate.wait_until_exit(Duration::from_secs(2)));

    let output = env.run(&["status"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("fase: idle"), "saída: {stdout}");

    let output = env.run(&["shutdown"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("instância encerrada"), "saída: {stdout}");

    assert!(server.wait_until_exit(Duration::from_secs(2)));
    wait_for_endpoint_removal(&endpoint_path);

    let output = env.run(&["status"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("não há execução"));
}

#[test]
fn attach_keeps_instance_alive_and_idle_exits_after_disconnect() {
    let env = TempEnv::new("idle");
    let endpoint_path = env.endpoint_path();
    let mut server = ChildGuard::spawn(env.command(&["--serve-instance"]));
    wait_for_endpoint(&endpoint_path);

    let endpoint = read_endpoint(&endpoint_path).unwrap();
    let mut raw = TcpStream::connect(("127.0.0.1", endpoint.port)).unwrap();
    raw.write_all(b"HELLO\tinvalido\n").unwrap();
    raw.flush().unwrap();
    let mut response = String::new();
    BufReader::new(raw.try_clone().unwrap())
        .read_line(&mut response)
        .unwrap();
    assert_eq!(response, "ERR\tautentica%C3%A7%C3%A3o%20inv%C3%A1lida\n");

    let mut ui = InstanceClient::connect(&endpoint_path).unwrap().unwrap();
    ui.attach().unwrap();
    let status = ui.status().unwrap();
    assert_eq!(status.works_in_cycle, 0);

    sleep(Duration::from_millis(500));
    assert!(server.child.try_wait().unwrap().is_none());
    assert!(read_endpoint(&endpoint_path).is_some());

    ui.detach().unwrap();
    drop(ui);
    assert!(server.wait_until_exit(Duration::from_secs(2)));
    wait_for_endpoint_removal(&endpoint_path);
}

#[test]
fn connect_or_spawn_starts_once_and_reuses_instance() {
    let env = TempEnv::new("spawn");
    let endpoint_path = env.endpoint_path();
    let data = env.data.to_string_lossy().into_owned();
    let config = env.config.to_string_lossy().into_owned();
    let envs = [
        ("XDG_DATA_HOME", data.as_str()),
        ("XDG_CONFIG_HOME", config.as_str()),
        ("LOCALAPPDATA", data.as_str()),
        ("APPDATA", config.as_str()),
    ];
    let executable = Path::new(env!("CARGO_BIN_EXE_blackoutty"));

    let mut first =
        InstanceClient::connect_or_spawn_with_env(&endpoint_path, executable, &envs).unwrap();
    let first_endpoint = read_endpoint(&endpoint_path).unwrap();
    first.attach().unwrap();

    let mut second =
        InstanceClient::connect_or_spawn_with_env(&endpoint_path, executable, &envs).unwrap();
    let second_endpoint = read_endpoint(&endpoint_path).unwrap();
    assert_eq!(first_endpoint.port, second_endpoint.port);
    assert_eq!(first_endpoint.token, second_endpoint.token);
    assert_eq!(second.status().unwrap().phase, Phase::Idle);

    second.shutdown().unwrap();
    wait_for_endpoint_removal(&endpoint_path);
}

#[test]
fn cli_cycle_start_pause_resume_cancel_and_errors() {
    let env = TempEnv::new("cli-cycle");
    let endpoint_path = env.endpoint_path();
    let output = env.run(&[
        "start",
        "--task",
        "foco",
        "--work",
        "1",
        "--break",
        "2",
        "--no-suspend",
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("sessão iniciada"));
    assert!(!env.config.join("blackoutty").exists());

    let mut holder = InstanceClient::connect(&endpoint_path).unwrap().unwrap();
    holder.attach().unwrap();
    let snapshot = holder.status().unwrap();
    assert_eq!(snapshot.phase, Phase::Working);
    assert_eq!(snapshot.task.as_deref(), Some("foco"));
    assert!(snapshot.remaining_secs.unwrap() <= 60);
    assert!(!snapshot.suspend);

    let output = env.run(&["start"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("já existe uma sessão ativa"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = env.run(&["pause"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("trabalho pausado"));
    assert_eq!(holder.status().unwrap().phase, Phase::Paused);

    let output = env.run(&["pause"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("não há trabalho em andamento"));

    let output = env.run(&["resume"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("trabalho retomado"));
    assert_eq!(holder.status().unwrap().phase, Phase::Working);

    let output = env.run(&["resume"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("não há trabalho pausado"));

    let output = env.run(&["cancel"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("sessão cancelada"));
    let snapshot = holder.status().unwrap();
    assert_eq!(snapshot.phase, Phase::Idle);
    assert!(snapshot.suspend);

    let output = env.run(&["cancel"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("não há sessão ativa"));

    let output = env.run(&["start"]);
    assert!(output.status.success());
    let snapshot = holder.status().unwrap();
    assert_eq!(snapshot.phase, Phase::Working);
    assert_eq!(snapshot.task.as_deref(), Some("foco"));
    assert!(snapshot.suspend);
    assert!(snapshot.remaining_secs.unwrap() > 1400);

    holder.shutdown().unwrap();
    wait_for_endpoint_removal(&endpoint_path);
}

#[test]
fn cli_start_rejects_invalid_arguments_and_reloads_config_next_session() {
    let env = TempEnv::new("cli-config");
    let endpoint_path = env.endpoint_path();

    for args in [
        vec!["start", "--work", "abc"],
        vec!["start", "--task"],
        vec!["start", "--desconhecido"],
        vec!["pause", "extra"],
    ] {
        let output = env.run(&args);
        assert!(!output.status.success(), "args: {args:?}");
    }
    assert!(!endpoint_path.exists());

    let config_dir = env.config.join("blackoutty");
    fs::create_dir_all(&config_dir).unwrap();
    let config_path = config_dir.join("config");
    fs::write(&config_path, "work = 1\n").unwrap();
    assert!(env.run(&["start"]).status.success());
    let mut holder = InstanceClient::connect(&endpoint_path).unwrap().unwrap();
    holder.attach().unwrap();
    let first = holder.status().unwrap();
    assert!(first.remaining_secs.unwrap() <= 60);
    assert!(env.run(&["cancel"]).status.success());

    fs::write(&config_path, "work = 2\n").unwrap();
    assert!(env.run(&["start"]).status.success());
    let second = holder.status().unwrap();
    assert!(second.remaining_secs.unwrap() > 100);
    assert_eq!(fs::read_to_string(&config_path).unwrap(), "work = 2\n");
    assert!(env.run(&["cancel"]).status.success());

    let output = env.run(&["start", "--work", "0"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("duração inválida para work"));

    holder.shutdown().unwrap();
    wait_for_endpoint_removal(&endpoint_path);
}

#[test]
fn cli_control_without_instance_reports_state_errors() {
    let env = TempEnv::new("cli-absent");
    let cases = [
        ("pause", "não há trabalho em andamento"),
        ("resume", "não há trabalho pausado"),
        ("cancel", "não há sessão ativa"),
    ];
    for (command, expected) in cases {
        let output = env.run(&[command]);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "comando {command}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert!(!env.endpoint_path().exists());
}

#[test]
fn state_events_are_persisted_and_restored() {
    let env = TempEnv::new("restore");
    let state_dir = env.data.join("blackoutty");
    fs::create_dir_all(&state_dir).unwrap();
    let state_path = state_dir.join("state");
    let today = SystemEnvironment.today();
    fs::write(
        &state_path,
        format!("date = {today}\ndaily = 3\ntotal = 7\ncycle = 2\n"),
    )
    .unwrap();
    let endpoint_path = env.endpoint_path();
    let mut server = ChildGuard::spawn(env.command(&["--serve-instance"]));
    wait_for_endpoint(&endpoint_path);
    let mut client = InstanceClient::connect(&endpoint_path).unwrap().unwrap();
    let snapshot = client.status().unwrap();
    assert_eq!(snapshot.daily, 3);
    assert_eq!(snapshot.total, 7);
    assert_eq!(snapshot.works_in_cycle, 2);
    client.shutdown().unwrap();
    assert!(server.wait_until_exit(Duration::from_secs(2)));
    wait_for_endpoint_removal(&endpoint_path);
}
