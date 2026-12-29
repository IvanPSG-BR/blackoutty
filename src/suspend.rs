use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuspendError {
    Unsupported(String),
    Permission(String),
    Failed(String),
}

impl fmt::Display for SuspendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(message) => write!(f, "suspensão indisponível: {message}"),
            Self::Permission(message) => {
                write!(f, "permissão insuficiente para suspender: {message}")
            }
            Self::Failed(message) => write!(f, "falha ao suspender: {message}"),
        }
    }
}

impl std::error::Error for SuspendError {}

pub trait SuspendBackend: Send + Sync {
    fn diagnose(&self) -> Result<(), SuspendError>;
    fn suspend_until(&self, deadline: SystemTime) -> Result<(), SuspendError>;
}

pub fn wake_epoch_seconds(deadline: SystemTime) -> Result<u64, SuspendError> {
    let duration = deadline
        .duration_since(UNIX_EPOCH)
        .map_err(|_| SuspendError::Failed("prazo de despertar anterior à epoch".to_string()))?;
    Ok(epoch_seconds_ceil(duration))
}

fn epoch_seconds_ceil(duration: Duration) -> u64 {
    duration.as_secs() + u64::from(duration.subsec_nanos() > 0)
}

fn duration_to_100ns_ceil(duration: Duration) -> Result<i64, SuspendError> {
    let ticks = duration.as_nanos().div_ceil(100);
    i64::try_from(ticks)
        .map_err(|_| SuspendError::Failed("prazo de despertar longo demais".to_string()))
}

pub fn wake_delay_100ns(
    now: SystemTime,
    deadline: SystemTime,
) -> Result<Option<i64>, SuspendError> {
    let Ok(duration) = deadline.duration_since(now) else {
        return Ok(None);
    };
    if duration.is_zero() {
        return Ok(None);
    }
    duration_to_100ns_ceil(duration).map(Some)
}

pub use platform::SystemSuspender;

#[cfg(target_os = "linux")]
mod platform {
    use std::fs::{self, OpenOptions};
    use std::io::{self, Write};
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    use super::{SuspendBackend, SuspendError, wake_epoch_seconds};

    #[derive(Debug, Clone)]
    pub struct SystemSuspender {
        root: PathBuf,
    }

    impl SystemSuspender {
        pub fn new() -> Self {
            Self {
                root: PathBuf::from("/sys"),
            }
        }

        pub fn with_root(root: impl Into<PathBuf>) -> Self {
            Self { root: root.into() }
        }

        fn resolve(&self) -> Result<Resolved, SuspendError> {
            let power_path = self.root.join("power").join("state");
            let content = fs::read_to_string(&power_path)
                .map_err(|error| map_io("ler estado de suspensão", &power_path, error))?;
            let state = if content.split_whitespace().any(|token| token == "mem") {
                "mem"
            } else if content.split_whitespace().any(|token| token == "freeze") {
                "freeze"
            } else {
                return Err(SuspendError::Unsupported(
                    "kernel não oferece estado mem ou freeze".to_string(),
                ));
            };
            OpenOptions::new()
                .write(true)
                .open(&power_path)
                .map_err(|error| {
                    map_io("abrir estado de suspensão para escrita", &power_path, error)
                })?;
            let wakealarm = self.find_wakealarm()?;
            OpenOptions::new()
                .write(true)
                .open(&wakealarm)
                .map_err(|error| {
                    map_io("abrir alarme de despertar para escrita", &wakealarm, error)
                })?;
            Ok(Resolved {
                power_path,
                state,
                wakealarm,
            })
        }

        fn find_wakealarm(&self) -> Result<PathBuf, SuspendError> {
            let rtc_dir = self.root.join("class").join("rtc");
            let entries =
                fs::read_dir(&rtc_dir).map_err(|error| map_io("listar RTCs", &rtc_dir, error))?;
            let mut candidates = Vec::new();
            for entry in entries {
                let entry = entry.map_err(|error| map_io("listar RTCs", &rtc_dir, error))?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if !name.starts_with("rtc") {
                    continue;
                }
                let path = entry.path().join("wakealarm");
                if path.exists() {
                    let index = name
                        .strip_prefix("rtc")
                        .and_then(|rest| rest.parse::<u32>().ok())
                        .unwrap_or(u32::MAX);
                    candidates.push((index, name.to_string(), path));
                }
            }
            candidates
                .sort_by(|left, right| (left.0, left.1.as_str()).cmp(&(right.0, right.1.as_str())));
            candidates
                .into_iter()
                .next()
                .map(|(_, _, path)| path)
                .ok_or_else(|| {
                    SuspendError::Unsupported(
                        "nenhum RTC com alarme de despertar disponível".to_string(),
                    )
                })
        }

        fn write_value(&self, path: &Path, value: &str, action: &str) -> Result<(), SuspendError> {
            let mut file = OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(path)
                .map_err(|error| map_io(action, path, error))?;
            file.write_all(value.as_bytes())
                .and_then(|_| file.flush())
                .map_err(|error| map_io(action, path, error))
        }

        fn arm_wakealarm(
            &self,
            wakealarm: &Path,
            deadline: SystemTime,
        ) -> Result<(), SuspendError> {
            let wake_seconds = wake_epoch_seconds(deadline)?;
            self.write_value(wakealarm, "0\n", "limpar alarme de despertar")?;
            if let Err(error) = self.write_value(
                wakealarm,
                &format!("{wake_seconds}\n"),
                "programar alarme de despertar",
            ) {
                let _ = self.write_value(wakealarm, "0\n", "limpar alarme de despertar");
                return Err(error);
            }
            Ok(())
        }
    }

    impl Default for SystemSuspender {
        fn default() -> Self {
            Self::new()
        }
    }

    struct Resolved {
        power_path: PathBuf,
        state: &'static str,
        wakealarm: PathBuf,
    }

    impl SuspendBackend for SystemSuspender {
        fn diagnose(&self) -> Result<(), SuspendError> {
            self.resolve().map(|_| ())
        }

        fn suspend_until(&self, deadline: SystemTime) -> Result<(), SuspendError> {
            if SystemTime::now() >= deadline {
                return Ok(());
            }
            let resolved = self.resolve()?;
            self.arm_wakealarm(&resolved.wakealarm, deadline)?;
            let result = self.write_value(
                &resolved.power_path,
                &format!("{}\n", resolved.state),
                "escrever estado de suspensão",
            );
            let _ = self.write_value(&resolved.wakealarm, "0\n", "limpar alarme de despertar");
            result
        }
    }

    fn map_io(action: &str, path: &Path, error: io::Error) -> SuspendError {
        let message = format!("{action} em {}: {error}", path.display());
        match error.kind() {
            io::ErrorKind::PermissionDenied => SuspendError::Permission(message),
            io::ErrorKind::NotFound => SuspendError::Unsupported(message),
            _ => SuspendError::Failed(message),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs;
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        fn temp_root(label: &str) -> PathBuf {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "blackoutty-suspend-{label}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(dir.join("power")).unwrap();
            fs::create_dir_all(dir.join("class").join("rtc").join("rtc0")).unwrap();
            fs::write(dir.join("power").join("state"), "freeze mem disk\n").unwrap();
            fs::write(
                dir.join("class").join("rtc").join("rtc0").join("wakealarm"),
                "",
            )
            .unwrap();
            dir
        }

        #[test]
        fn diagnose_accepts_supported_power_state_and_rtc() {
            let root = temp_root("diagnose-ok");
            let suspender = SystemSuspender::with_root(&root);
            assert_eq!(suspender.diagnose(), Ok(()));
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn diagnose_falls_back_to_freeze_when_mem_is_absent() {
            let root = temp_root("diagnose-freeze");
            fs::write(root.join("power").join("state"), "freeze\n").unwrap();
            let suspender = SystemSuspender::with_root(&root);
            let deadline = SystemTime::now() + Duration::from_secs(90) + Duration::from_millis(300);
            assert_eq!(suspender.diagnose(), Ok(()));
            suspender.suspend_until(deadline).unwrap();
            let content = fs::read_to_string(root.join("power").join("state")).unwrap();
            assert_eq!(content.trim(), "freeze");
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn diagnose_rejects_missing_or_unsupported_power_state() {
            let root = temp_root("diagnose-missing");
            fs::remove_file(root.join("power").join("state")).unwrap();
            let suspender = SystemSuspender::with_root(&root);
            let error = suspender.diagnose().unwrap_err();
            assert!(matches!(error, SuspendError::Unsupported(_)));
            assert!(error.to_string().contains("indisponível"));
            fs::remove_dir_all(root).unwrap();

            let root = temp_root("diagnose-state");
            fs::write(root.join("power").join("state"), "disk\n").unwrap();
            let suspender = SystemSuspender::with_root(&root);
            let error = suspender.diagnose().unwrap_err();
            assert!(matches!(error, SuspendError::Unsupported(_)));
            assert!(error.to_string().contains("mem ou freeze"));
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn diagnose_rejects_missing_rtc_wakealarm() {
            let root = temp_root("diagnose-rtc");
            fs::remove_file(
                root.join("class")
                    .join("rtc")
                    .join("rtc0")
                    .join("wakealarm"),
            )
            .unwrap();
            let suspender = SystemSuspender::with_root(&root);
            let error = suspender.diagnose().unwrap_err();
            assert!(matches!(error, SuspendError::Unsupported(_)));
            assert!(error.to_string().contains("RTC"));
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn suspend_programs_wake_alarm_and_clears_it_on_return() {
            let root = temp_root("suspend-ok");
            let suspender = SystemSuspender::with_root(&root);
            let deadline =
                SystemTime::now() + Duration::from_secs(120) + Duration::from_millis(300);

            suspender.suspend_until(deadline).unwrap();

            let state = fs::read_to_string(root.join("power").join("state")).unwrap();
            assert_eq!(state.trim(), "mem");
            let alarm = fs::read_to_string(
                root.join("class")
                    .join("rtc")
                    .join("rtc0")
                    .join("wakealarm"),
            )
            .unwrap();
            assert_eq!(alarm.trim(), "0");
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn arm_wakealarm_writes_absolute_epoch_seconds() {
            let root = temp_root("suspend-arm");
            let suspender = SystemSuspender::with_root(&root);
            let alarm = root
                .join("class")
                .join("rtc")
                .join("rtc0")
                .join("wakealarm");
            let deadline =
                UNIX_EPOCH + Duration::from_secs(1_800_000_000) + Duration::from_millis(250);

            suspender.arm_wakealarm(&alarm, deadline).unwrap();

            assert_eq!(
                fs::read_to_string(&alarm).unwrap().trim(),
                wake_epoch_seconds(deadline).unwrap().to_string()
            );
            fs::write(&alarm, "0\n").unwrap();
            assert_eq!(fs::read_to_string(&alarm).unwrap().trim(), "0");
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn suspend_does_nothing_when_deadline_already_passed() {
            let root = temp_root("suspend-past");
            fs::remove_file(root.join("power").join("state")).unwrap();
            let suspender = SystemSuspender::with_root(&root);
            suspender.suspend_until(UNIX_EPOCH).unwrap();
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn suspend_reports_failure_when_wakealarm_cannot_be_written() {
            let root = temp_root("suspend-fail");
            let rtc0 = root.join("class").join("rtc").join("rtc0");
            fs::remove_file(rtc0.join("wakealarm")).unwrap();
            fs::create_dir(rtc0.join("wakealarm")).unwrap();
            let suspender = SystemSuspender::with_root(&root);
            let error = suspender
                .suspend_until(SystemTime::now() + Duration::from_secs(60))
                .unwrap_err();
            assert!(!error.to_string().is_empty());
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn io_errors_distinguish_permission_unsupported_and_failure() {
            let path = Path::new("/sys/teste");
            let permission = map_io(
                "abrir",
                path,
                io::Error::from(io::ErrorKind::PermissionDenied),
            );
            assert!(matches!(permission, SuspendError::Permission(_)));
            let missing = map_io("abrir", path, io::Error::from(io::ErrorKind::NotFound));
            assert!(matches!(missing, SuspendError::Unsupported(_)));
            let failed = map_io("abrir", path, io::Error::from(io::ErrorKind::Other));
            assert!(matches!(failed, SuspendError::Failed(_)));
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::io;
    use std::ptr;
    use std::time::SystemTime;

    use super::{SuspendBackend, SuspendError, wake_delay_100ns};

    #[repr(C)]
    struct Luid {
        low: u32,
        high: i32,
    }

    #[repr(C)]
    struct TokenPrivileges {
        count: u32,
        luid: Luid,
        attributes: u32,
    }

    #[link(name = "powrprof")]
    unsafe extern "system" {
        fn IsPwrSuspendAllowed() -> u8;
        fn SetSuspendState(hibernate: u8, force: u8, disable_wake_events: u8) -> u8;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(
            process: *mut c_void,
            desired_access: u32,
            token: *mut *mut c_void,
        ) -> i32;
        fn LookupPrivilegeValueW(system: *const u16, name: *const u16, luid: *mut Luid) -> i32;
        fn AdjustTokenPrivileges(
            token: *mut c_void,
            disable_all: i32,
            new_state: *const TokenPrivileges,
            buffer_len: u32,
            previous: *mut c_void,
            return_len: *mut u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn CreateWaitableTimerW(
            attributes: *mut c_void,
            manual_reset: i32,
            name: *const u16,
        ) -> *mut c_void;
        fn SetWaitableTimer(
            timer: *mut c_void,
            due: *const i64,
            period: i32,
            completion: *mut c_void,
            arg: *mut c_void,
            resume: i32,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    const TOKEN_ADJUST_PRIVILEGES: u32 = 0x0020;
    const TOKEN_QUERY: u32 = 0x0008;
    const SE_PRIVILEGE_ENABLED: u32 = 0x0002;
    const ERROR_NOT_ALL_ASSIGNED: i32 = 1300;

    #[derive(Debug, Default, Clone, Copy)]
    pub struct SystemSuspender;

    impl SystemSuspender {
        pub fn new() -> Self {
            Self
        }
    }

    fn enable_shutdown_privilege() -> Result<(), SuspendError> {
        let mut token: *mut c_void = ptr::null_mut();
        let opened = unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            )
        };
        if opened == 0 || token.is_null() {
            return Err(SuspendError::Permission(format!(
                "não foi possível abrir o token do processo: {}",
                io::Error::last_os_error()
            )));
        }

        let privilege: Vec<u16> = "SeShutdownPrivilege\0".encode_utf16().collect();
        let mut luid = Luid { low: 0, high: 0 };
        let looked_up =
            unsafe { LookupPrivilegeValueW(ptr::null(), privilege.as_ptr(), &mut luid) };
        if looked_up == 0 {
            let error = io::Error::last_os_error();
            unsafe {
                CloseHandle(token);
            }
            return Err(SuspendError::Failed(format!(
                "não foi possível consultar SeShutdownPrivilege: {error}"
            )));
        }

        let privileges = TokenPrivileges {
            count: 1,
            luid,
            attributes: SE_PRIVILEGE_ENABLED,
        };
        let adjusted = unsafe {
            AdjustTokenPrivileges(token, 0, &privileges, 0, ptr::null_mut(), ptr::null_mut())
        };
        let error = io::Error::last_os_error();
        unsafe {
            CloseHandle(token);
        }
        if adjusted == 0 {
            return Err(SuspendError::Permission(format!(
                "não foi possível habilitar SeShutdownPrivilege: {error}"
            )));
        }
        if error.raw_os_error() == Some(ERROR_NOT_ALL_ASSIGNED) {
            return Err(SuspendError::Permission(
                "privilégio de suspensão não concedido ao processo".to_string(),
            ));
        }
        Ok(())
    }

    impl SuspendBackend for SystemSuspender {
        fn diagnose(&self) -> Result<(), SuspendError> {
            let allowed = unsafe { IsPwrSuspendAllowed() };
            if allowed == 0 {
                return Err(SuspendError::Unsupported(
                    "suspensão indisponível ou bloqueada pelas políticas de energia do Windows"
                        .to_string(),
                ));
            }
            Ok(())
        }

        fn suspend_until(&self, deadline: SystemTime) -> Result<(), SuspendError> {
            self.diagnose()?;
            let Some(ticks) = wake_delay_100ns(SystemTime::now(), deadline)? else {
                return Ok(());
            };
            enable_shutdown_privilege()?;
            let timer = unsafe { CreateWaitableTimerW(ptr::null_mut(), 1, ptr::null()) };
            if timer.is_null() {
                return Err(SuspendError::Failed(format!(
                    "CreateWaitableTimerW falhou: {}",
                    io::Error::last_os_error()
                )));
            }
            let outcome = (|| {
                let due = -ticks;
                let armed = unsafe {
                    SetWaitableTimer(timer, &due, 0, ptr::null_mut(), ptr::null_mut(), 1)
                };
                if armed == 0 {
                    return Err(SuspendError::Failed(format!(
                        "SetWaitableTimer falhou: {}",
                        io::Error::last_os_error()
                    )));
                }
                let suspended = unsafe { SetSuspendState(0, 0, 0) };
                if suspended == 0 {
                    return Err(SuspendError::Failed(format!(
                        "SetSuspendState falhou: {}",
                        io::Error::last_os_error()
                    )));
                }
                Ok(())
            })();
            unsafe {
                CloseHandle(timer);
            }
            outcome
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    use std::time::SystemTime;

    use super::{SuspendBackend, SuspendError};

    #[derive(Debug, Default, Clone, Copy)]
    pub struct SystemSuspender;

    impl SystemSuspender {
        pub fn new() -> Self {
            Self
        }
    }

    impl SuspendBackend for SystemSuspender {
        fn diagnose(&self) -> Result<(), SuspendError> {
            Err(SuspendError::Unsupported(
                "backend de suspensão não implementado nesta plataforma".to_string(),
            ))
        }

        fn suspend_until(&self, _deadline: SystemTime) -> Result<(), SuspendError> {
            Err(SuspendError::Unsupported(
                "backend de suspensão não implementado nesta plataforma".to_string(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn epoch_seconds_rounds_up_any_partial_second() {
        assert_eq!(epoch_seconds_ceil(Duration::from_secs(100)), 100);
        assert_eq!(
            epoch_seconds_ceil(Duration::from_secs(100) + Duration::from_nanos(1)),
            101
        );
    }

    #[test]
    fn wake_epoch_rounds_up_partial_seconds() {
        assert_eq!(
            wake_epoch_seconds(UNIX_EPOCH + Duration::from_secs(100)).unwrap(),
            100
        );
        assert_eq!(
            wake_epoch_seconds(UNIX_EPOCH + Duration::from_secs(100) + Duration::from_millis(1))
                .unwrap(),
            101
        );
        let error = wake_epoch_seconds(UNIX_EPOCH - Duration::from_secs(1)).unwrap_err();
        assert!(matches!(error, SuspendError::Failed(_)));
    }

    #[test]
    fn duration_to_100ns_rounds_up_any_partial_tick() {
        assert_eq!(
            duration_to_100ns_ceil(Duration::from_secs(1)).unwrap(),
            10_000_000
        );
        assert_eq!(
            duration_to_100ns_ceil(Duration::from_nanos(100)).unwrap(),
            1
        );
        assert_eq!(
            duration_to_100ns_ceil(Duration::from_nanos(101)).unwrap(),
            2
        );
        let error = duration_to_100ns_ceil(Duration::from_secs(i64::MAX as u64)).unwrap_err();
        assert!(matches!(error, SuspendError::Failed(_)));
    }

    #[test]
    fn wake_delay_uses_100ns_units_rounded_up() {
        let now = UNIX_EPOCH + Duration::from_secs(1000);
        assert_eq!(
            wake_delay_100ns(now, now + Duration::from_secs(1)).unwrap(),
            Some(10_000_000)
        );
        assert_eq!(
            wake_delay_100ns(now, now + Duration::from_millis(1)).unwrap(),
            Some(10_000)
        );
        assert_eq!(wake_delay_100ns(now, now).unwrap(), None);
        assert_eq!(
            wake_delay_100ns(now, now - Duration::from_millis(1)).unwrap(),
            None
        );
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::{Duration, SystemTime};

    use super::{SuspendBackend, SuspendError};
    use crate::clock::Environment;
    use crate::clock::testing::FakeEnvironment;

    #[derive(Debug, Clone)]
    pub enum FakeSuspendAction {
        WakeAtDeadline,
        EarlyWake(Duration),
        Fail(SuspendError),
    }

    pub struct FakeSuspend {
        env: FakeEnvironment,
        actions: Mutex<VecDeque<FakeSuspendAction>>,
        calls: Mutex<Vec<SystemTime>>,
    }

    impl FakeSuspend {
        pub fn wake_at_deadline(env: FakeEnvironment) -> Self {
            Self::with_actions(env, Vec::new())
        }

        pub fn with_actions(env: FakeEnvironment, actions: Vec<FakeSuspendAction>) -> Self {
            Self {
                env,
                actions: Mutex::new(actions.into()),
                calls: Mutex::new(Vec::new()),
            }
        }

        pub fn calls(&self) -> Vec<SystemTime> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl SuspendBackend for FakeSuspend {
        fn diagnose(&self) -> Result<(), SuspendError> {
            Ok(())
        }

        fn suspend_until(&self, deadline: SystemTime) -> Result<(), SuspendError> {
            self.calls.lock().unwrap().push(deadline);
            let action = self
                .actions
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(FakeSuspendAction::WakeAtDeadline);
            match action {
                FakeSuspendAction::WakeAtDeadline => {
                    let delay = deadline
                        .duration_since(self.env.now())
                        .unwrap_or(Duration::ZERO);
                    self.env.advance(delay);
                    Ok(())
                }
                FakeSuspendAction::EarlyWake(duration) => {
                    self.env.advance(duration);
                    Ok(())
                }
                FakeSuspendAction::Fail(error) => Err(error),
            }
        }
    }
}
