use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::state::default_state_path;
use crate::storage::{create_private_dir, write_atomic};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(400);
const CONNECT_TIMEOUT: Duration = Duration::from_millis(300);
const SPAWN_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY_DELAY: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub port: u16,
    pub token: String,
    pub pid: u32,
}

#[derive(Debug)]
pub enum IpcError {
    Io(io::Error),
    Path(String),
    Protocol(String),
    Server(String),
    Auth,
    Spawn(io::Error),
}

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(source) => write!(f, "falha de IPC: {source}"),
            Self::Path(message) => write!(f, "{message}"),
            Self::Protocol(message) => write!(f, "protocolo IPC inválido: {message}"),
            Self::Server(message) => write!(f, "{message}"),
            Self::Auth => write!(f, "instância recusou a autenticação"),
            Self::Spawn(source) => write!(f, "falha ao iniciar instância: {source}"),
        }
    }
}

impl std::error::Error for IpcError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(source) | Self::Spawn(source) => Some(source),
            _ => None,
        }
    }
}

impl From<io::Error> for IpcError {
    fn from(source: io::Error) -> Self {
        Self::Io(source)
    }
}

pub type Fields = Vec<(String, String)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    Ok(Fields),
    Err(String),
}

#[derive(Debug)]
pub struct IpcClient {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl IpcClient {
    pub fn connect(endpoint: &Endpoint) -> Result<Self, IpcError> {
        let address = SocketAddr::from(([127, 0, 0, 1], endpoint.port));
        let writer = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)?;
        writer.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
        writer.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
        let reader = writer.try_clone()?;
        let mut client = Self {
            reader: BufReader::new(reader),
            writer,
        };
        let auth = format!("HELLO\t{}\n", endpoint.token);
        client.writer.write_all(auth.as_bytes())?;
        client.writer.flush()?;
        let mut line = String::new();
        let read = client.reader.read_line(&mut line)?;
        if read == 0 {
            return Err(IpcError::Protocol("conexão encerrada no handshake".into()));
        }
        let response = line.trim_end_matches(['\r', '\n']);
        if response == "OK" {
            Ok(client)
        } else if response == "ERR" || response.starts_with("ERR\t") {
            Err(IpcError::Auth)
        } else {
            Err(IpcError::Protocol(format!(
                "resposta inesperada: {response}"
            )))
        }
    }

    pub fn request(&mut self, command: &str, args: &[&str]) -> Result<Response, IpcError> {
        let mut line = String::from(command);
        for arg in args {
            line.push('\t');
            line.push_str(&escape(arg));
        }
        line.push('\n');
        self.writer.write_all(line.as_bytes())?;
        self.writer.flush()?;

        let mut response = String::new();
        let read = self.reader.read_line(&mut response)?;
        if read == 0 {
            return Err(IpcError::Protocol("conexão encerrada".into()));
        }
        parse_response(response.trim_end_matches(['\r', '\n']))
    }

    pub fn request_ok(&mut self, command: &str, args: &[&str]) -> Result<Fields, IpcError> {
        match self.request(command, args)? {
            Response::Ok(fields) => Ok(fields),
            Response::Err(message) => Err(IpcError::Server(message)),
        }
    }
}

pub fn parse_response(line: &str) -> Result<Response, IpcError> {
    let mut parts = line.split('\t');
    let status = parts.next().unwrap_or_default();
    match status {
        "OK" => {
            let mut fields = Vec::new();
            for part in parts {
                let Some((key, value)) = part.split_once('=') else {
                    return Err(IpcError::Protocol(format!("campo inválido: {part}")));
                };
                fields.push((key.to_string(), unescape(value)?));
            }
            Ok(Response::Ok(fields))
        }
        "ERR" => {
            let message = match parts.next() {
                Some(value) => unescape(value)?,
                None => String::new(),
            };
            Ok(Response::Err(message))
        }
        _ => Err(IpcError::Protocol(format!(
            "resposta desconhecida: {status}"
        ))),
    }
}

pub fn format_ok(fields: &[(&str, String)]) -> String {
    if fields.is_empty() {
        return "OK\n".to_string();
    }
    let mut line = String::from("OK");
    for (key, value) in fields {
        line.push('\t');
        line.push_str(key);
        line.push('=');
        line.push_str(&escape(value));
    }
    line.push('\n');
    line
}

pub fn format_err(message: &str) -> String {
    format!("ERR\t{}\n", escape(message))
}

pub fn parse_command(line: &str) -> Result<(String, Vec<String>), IpcError> {
    let mut parts = line.split('\t');
    let command = parts.next().unwrap_or_default().trim().to_string();
    if command.is_empty() {
        return Err(IpcError::Protocol("comando vazio".into()));
    }
    let args = parts.map(unescape).collect::<Result<Vec<_>, _>>()?;
    Ok((command, args))
}

pub fn escape(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(byte as char);
        } else {
            output.push_str(&format!("%{byte:02X}"));
        }
    }
    output
}

pub fn unescape(value: &str) -> Result<String, IpcError> {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return Err(IpcError::Protocol("escape incompleto".into()));
            }
            let high = hex_value(bytes[index + 1])
                .ok_or_else(|| IpcError::Protocol("escape inválido".into()))?;
            let low = hex_value(bytes[index + 2])
                .ok_or_else(|| IpcError::Protocol("escape inválido".into()))?;
            output.push((high << 4) | low);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(output).map_err(|_| IpcError::Protocol("UTF-8 inválido".into()))
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub fn default_instance_path() -> Result<PathBuf, IpcError> {
    default_state_path()
        .map(|path| path.with_file_name("instance"))
        .map_err(|error| IpcError::Path(error.to_string()))
}

pub fn read_endpoint(path: &Path) -> Option<Endpoint> {
    let content = fs::read_to_string(path).ok()?;
    let mut port = None;
    let mut token = None;
    let mut pid = None;
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once('=')?;
        let value = value.trim();
        match key.trim() {
            "port" => port = value.parse::<u16>().ok(),
            "token" => token = Some(value.to_string()),
            "pid" => pid = value.parse::<u32>().ok(),
            _ => return None,
        }
    }
    let token = token.filter(|token| !token.is_empty())?;
    Some(Endpoint {
        port: port?,
        token,
        pid: pid?,
    })
}

pub fn write_endpoint(path: &Path, endpoint: &Endpoint) -> Result<(), IpcError> {
    let content = format!(
        "port = {}\ntoken = {}\npid = {}\n",
        endpoint.port, endpoint.token, endpoint.pid
    );
    write_atomic(path, &content).map_err(IpcError::Io)
}

pub fn remove_endpoint_if_owned(path: &Path, token: &str) {
    if read_endpoint(path).is_some_and(|endpoint| endpoint.token == token) {
        let _ = fs::remove_file(path);
    }
}

pub fn connect_endpoint(path: &Path) -> Result<Option<IpcClient>, IpcError> {
    let Some(endpoint) = read_endpoint(path) else {
        return Ok(None);
    };
    match IpcClient::connect(&endpoint) {
        Ok(client) => Ok(Some(client)),
        Err(IpcError::Auth) => Err(IpcError::Auth),
        Err(_) => Ok(None),
    }
}

pub fn ensure_running(path: &Path, executable: &Path) -> Result<IpcClient, IpcError> {
    ensure_running_with_env(path, executable, &[])
}

pub fn ensure_running_with_env(
    path: &Path,
    executable: &Path,
    envs: &[(&str, &str)],
) -> Result<IpcClient, IpcError> {
    if let Some(client) = connect_endpoint(path)? {
        return Ok(client);
    }
    spawn_instance_with_env(executable, envs)?;
    let deadline = Instant::now() + SPAWN_TIMEOUT;
    loop {
        if let Some(client) = connect_endpoint(path)? {
            return Ok(client);
        }
        if Instant::now() >= deadline {
            return Err(IpcError::Protocol(
                "instância não ficou pronta a tempo".into(),
            ));
        }
        std::thread::sleep(RETRY_DELAY);
    }
}

pub fn spawn_instance(executable: &Path) -> Result<Child, IpcError> {
    spawn_instance_with_env(executable, &[])
}

pub fn spawn_instance_with_env(
    executable: &Path,
    envs: &[(&str, &str)],
) -> Result<Child, IpcError> {
    let mut command = Command::new(executable);
    command
        .arg("--serve-instance")
        .envs(envs.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0000_0008 | 0x0000_0200);
        spawn_without_inherited_stdio(&mut command).map_err(IpcError::Spawn)
    }
    #[cfg(not(windows))]
    {
        command.spawn().map_err(IpcError::Spawn)
    }
}

#[cfg(windows)]
fn spawn_without_inherited_stdio(command: &mut Command) -> io::Result<Child> {
    use std::ffi::c_void;

    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
    const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
    const INVALID_HANDLE_VALUE: isize = -1;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(std_handle: u32) -> *mut c_void;
        fn GetHandleInformation(handle: *mut c_void, flags: *mut u32) -> i32;
        fn SetHandleInformation(handle: *mut c_void, mask: u32, flags: u32) -> i32;
    }

    let mut saved = Vec::new();
    for std_handle in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        let handle = unsafe { GetStdHandle(std_handle) };
        if handle.is_null() || handle as isize == INVALID_HANDLE_VALUE {
            continue;
        }
        let mut flags = 0u32;
        if unsafe { GetHandleInformation(handle, &mut flags) } == 0 {
            continue;
        }
        if flags & HANDLE_FLAG_INHERIT != 0
            && unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } != 0
        {
            saved.push((handle, flags & HANDLE_FLAG_INHERIT));
        }
    }

    let result = command.spawn();
    for (handle, flags) in saved {
        unsafe {
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, flags);
        }
    }
    result
}

#[cfg(windows)]
#[allow(dead_code)]
#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    h_event: *mut std::ffi::c_void,
}

pub(crate) struct InstanceLock {
    _file: File,
    #[cfg(windows)]
    _overlapped: Overlapped,
}

pub(crate) fn acquire_instance_lock(directory: &Path) -> Result<Option<InstanceLock>, IpcError> {
    create_private_dir(directory)?;
    let path = directory.join("instance.lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::io::AsRawFd;

        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        const LOCK_EX: i32 = 2;
        const LOCK_NB: i32 = 4;
        unsafe extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        let result = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
        if result == 0 {
            Ok(Some(InstanceLock { _file: file }))
        } else {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::WouldBlock || error.raw_os_error() == Some(11) {
                Ok(None)
            } else {
                Err(IpcError::Io(error))
            }
        }
    }

    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::os::windows::io::AsRawHandle;

        unsafe extern "system" {
            fn LockFileEx(
                file: *mut c_void,
                flags: u32,
                reserved: u32,
                bytes_low: u32,
                bytes_high: u32,
                overlapped: *mut Overlapped,
            ) -> i32;
        }

        let mut overlapped = Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            h_event: std::ptr::null_mut(),
        };
        const LOCKFILE_FAIL_IMMEDIATELY: u32 = 1;
        const LOCKFILE_EXCLUSIVE_LOCK: u32 = 2;
        let result = unsafe {
            LockFileEx(
                file.as_raw_handle(),
                LOCKFILE_FAIL_IMMEDIATELY | LOCKFILE_EXCLUSIVE_LOCK,
                0,
                1,
                0,
                &mut overlapped,
            )
        };
        if result != 0 {
            Ok(Some(InstanceLock {
                _file: file,
                _overlapped: overlapped,
            }))
        } else {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(33) {
                Ok(None)
            } else {
                Err(IpcError::Io(error))
            }
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        Ok(Some(InstanceLock { _file: file }))
    }
}

pub fn generate_token() -> String {
    let mut bytes = [0u8; 16];
    let filled = fill_random(&mut bytes);
    if !filled || bytes.iter().all(|&byte| byte == 0) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or_default();
        let pid = u64::from(std::process::id());
        let mut value = nanos ^ (pid << 32) ^ 0x9E37_79B9_7F4A_7C15;
        for slot in &mut bytes {
            value ^= value << 13;
            value ^= value >> 7;
            value ^= value << 17;
            *slot = value as u8;
        }
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn fill_random(bytes: &mut [u8]) -> bool {
    #[cfg(unix)]
    {
        use std::io::Read;

        match File::open("/dev/urandom").and_then(|mut file| file.read_exact(bytes)) {
            Ok(()) => true,
            Err(_) => false,
        }
    }
    #[cfg(windows)]
    {
        #[link(name = "advapi32")]
        unsafe extern "system" {
            fn SystemFunction036(buffer: *mut u8, len: u32) -> u8;
        }
        let ok = unsafe { SystemFunction036(bytes.as_mut_ptr(), bytes.len() as u32) };
        ok != 0
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = bytes;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "blackoutty-ipc-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn escape_roundtrip_preserves_utf8_and_separators() {
        let value = "tarefa com espaços\tquebra\nlinha%ç";
        let escaped = escape(value);
        assert!(!escaped.contains('\t'));
        assert!(!escaped.contains('\n'));
        assert_eq!(unescape(&escaped).unwrap(), value);
        assert!(unescape("%2").is_err());
        assert!(unescape("%ZZ").is_err());
    }

    #[test]
    fn response_and_command_roundtrip() {
        let line = format_ok(&[("phase", "idle".to_string()), ("task", "a\tb".into())]);
        assert_eq!(
            parse_response(line.trim_end()).unwrap(),
            Response::Ok(vec![
                ("phase".to_string(), "idle".to_string()),
                ("task".to_string(), "a\tb".to_string()),
            ])
        );
        let err = parse_response(format_err("erro\nx").trim_end()).unwrap();
        assert_eq!(err, Response::Err("erro\nx".to_string()));
        let (command, args) = parse_command("START\t25\tfoo%20bar").unwrap();
        assert_eq!(command, "START");
        assert_eq!(args, vec!["25".to_string(), "foo bar".to_string()]);
    }

    #[test]
    fn endpoint_roundtrip_uses_private_file() {
        let dir = temp_dir("endpoint");
        let path = dir.join("blackoutty").join("instance");
        let endpoint = Endpoint {
            port: 4567,
            token: "abc123".to_string(),
            pid: 99,
        };
        write_endpoint(&path, &endpoint).unwrap();
        assert_eq!(read_endpoint(&path), Some(endpoint.clone()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        remove_endpoint_if_owned(&path, "outro");
        assert!(read_endpoint(&path).is_some());
        remove_endpoint_if_owned(&path, &endpoint.token);
        assert!(read_endpoint(&path).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn instance_lock_is_exclusive_within_process() {
        let dir = temp_dir("lock");
        let first = acquire_instance_lock(&dir).unwrap();
        assert!(first.is_some());
        let second = acquire_instance_lock(&dir).unwrap();
        assert!(second.is_none());
        drop(first);
        let third = acquire_instance_lock(&dir).unwrap();
        assert!(third.is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn client_rejects_wrong_token() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line, "HELLO\tsegredo\n");
            stream.write_all(b"ERR\n").unwrap();
            stream.flush().unwrap();
        });
        let endpoint = Endpoint {
            port: address.port(),
            token: "segredo".to_string(),
            pid: 1,
        };
        match IpcClient::connect(&endpoint) {
            Err(IpcError::Auth) => {}
            other => panic!("esperado Auth, recebido {other:?}"),
        }
        server.join().unwrap();
    }
}
