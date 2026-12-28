use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::clock::LocalDate;
use crate::cycle::Cycle;
use crate::stats::Stats;
use crate::storage::write_atomic;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedState {
    pub date: LocalDate,
    pub daily: u64,
    pub total: u64,
    pub works_in_cycle: u32,
}

impl PersistedState {
    pub fn new(today: LocalDate) -> Self {
        Self {
            date: today,
            daily: 0,
            total: 0,
            works_in_cycle: 0,
        }
    }

    pub fn from_cycle(cycle: &Cycle) -> Self {
        let stats = cycle.stats();
        Self {
            date: stats.date(),
            daily: stats.daily(),
            total: stats.total(),
            works_in_cycle: cycle.works_in_cycle(),
        }
    }

    pub fn into_cycle(mut self, today: LocalDate) -> Cycle {
        self.normalize(today);
        let stats = Stats::from_parts(self.date, self.daily, self.total);
        Cycle::restore(today, stats, self.works_in_cycle)
    }

    pub fn normalize(&mut self, today: LocalDate) {
        if self.date != today {
            self.date = today;
            self.daily = 0;
        }
    }

    pub fn parse(content: &str) -> Result<Self, StateError> {
        let mut date = None;
        let mut daily = None;
        let mut total = None;
        let mut cycle = None;
        let mut seen = Vec::new();

        for (index, raw_line) in content.lines().enumerate() {
            let line_number = index + 1;
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((raw_key, raw_value)) = line.split_once('=') else {
                return Err(StateError::Parse {
                    line: line_number,
                    message: "esperado chave = valor".to_string(),
                });
            };
            let key = raw_key.trim();
            let value = raw_value.trim();
            if key.is_empty() {
                return Err(StateError::Parse {
                    line: line_number,
                    message: "chave vazia".to_string(),
                });
            }
            if seen.contains(&key) {
                return Err(StateError::Parse {
                    line: line_number,
                    message: format!("chave duplicada: {key}"),
                });
            }
            seen.push(key);

            match key {
                "date" => {
                    date = Some(LocalDate::parse(value).ok_or_else(|| StateError::Parse {
                        line: line_number,
                        message: format!("data inválida: {value}"),
                    })?);
                }
                "daily" => {
                    daily = Some(parse_number::<u64>("daily", value, line_number)?);
                }
                "total" => {
                    total = Some(parse_number::<u64>("total", value, line_number)?);
                }
                "cycle" => {
                    cycle = Some(parse_number::<u32>("cycle", value, line_number)?);
                }
                _ => {
                    return Err(StateError::Parse {
                        line: line_number,
                        message: format!("chave desconhecida: {key}"),
                    });
                }
            }
        }

        let date = date.ok_or(StateError::MissingField("date"))?;
        let daily = daily.ok_or(StateError::MissingField("daily"))?;
        let total = total.ok_or(StateError::MissingField("total"))?;
        let works_in_cycle = cycle.ok_or(StateError::MissingField("cycle"))?;
        let state = Self {
            date,
            daily,
            total,
            works_in_cycle,
        };
        state.validate()?;
        Ok(state)
    }

    pub fn serialize(&self) -> String {
        format!(
            "date = {}\ndaily = {}\ntotal = {}\ncycle = {}\n",
            self.date, self.daily, self.total, self.works_in_cycle
        )
    }

    pub fn load(path: &Path, today: LocalDate) -> Result<Self, StateError> {
        let content = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(source) if source.kind() == io::ErrorKind::NotFound => {
                return Ok(Self::new(today));
            }
            Err(source) => {
                return Err(StateError::Io {
                    path: path.to_path_buf(),
                    source,
                });
            }
        };
        let mut state = Self::parse(&content)?;
        state.normalize(today);
        Ok(state)
    }

    pub fn save(&self, path: &Path) -> Result<(), StateError> {
        self.validate()?;
        let content = self.serialize();
        write_atomic(path, &content).map_err(|source| StateError::Io {
            path: path.to_path_buf(),
            source,
        })
    }

    fn validate(&self) -> Result<(), StateError> {
        if self.daily > self.total {
            return Err(StateError::Invalid(
                "daily não pode ser maior que total".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum StateError {
    Io { path: PathBuf, source: io::Error },
    MissingStateDir,
    Parse { line: usize, message: String },
    MissingField(&'static str),
    Invalid(String),
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "falha ao acessar {}: {source}", path.display())
            }
            Self::MissingStateDir => {
                write!(f, "não foi possível determinar o diretório de dados do SO")
            }
            Self::Parse { line, message } => {
                write!(f, "estado inválido na linha {line}: {message}")
            }
            Self::MissingField(field) => write!(f, "campo ausente no estado: {field}"),
            Self::Invalid(message) => write!(f, "estado inválido: {message}"),
        }
    }
}

impl std::error::Error for StateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

fn parse_number<T: std::str::FromStr>(
    key: &str,
    value: &str,
    line: usize,
) -> Result<T, StateError> {
    value.parse::<T>().map_err(|_| StateError::Parse {
        line,
        message: format!("{key} deve ser um inteiro não negativo"),
    })
}

pub fn default_state_path() -> Result<PathBuf, StateError> {
    let base = state_base_dir().ok_or(StateError::MissingStateDir)?;
    Ok(base.join("blackoutty").join("state"))
}

#[cfg(unix)]
fn state_base_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        let path = PathBuf::from(xdg);
        if path.is_absolute() {
            return Some(path);
        }
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
}

#[cfg(windows)]
fn state_base_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)
}

#[cfg(not(any(unix, windows)))]
fn state_base_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::testing::FakeEnvironment;
    use crate::config::Config;
    use crate::cycle::{BreakKind, Phase, StartOptions};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "blackoutty-state-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn minutes(value: u64) -> Duration {
        Duration::from_secs(value * 60)
    }

    fn config() -> Config {
        Config {
            work_minutes: 1,
            break_minutes: 1,
            long_break_minutes: 2,
            long_break_every: 2,
            sound: true,
            sp_token: None,
        }
    }

    #[test]
    fn missing_file_starts_empty_on_today() {
        let dir = temp_dir("missing");
        let path = dir.join("blackoutty").join("state");
        let today = LocalDate::new(2026, 12, 28);
        let state = PersistedState::load(&path, today).unwrap();
        assert_eq!(state, PersistedState::new(today));
        let cycle = state.into_cycle(today);
        assert_eq!(cycle.phase(), Phase::Idle);
        assert_eq!(cycle.stats().daily(), 0);
        assert_eq!(cycle.stats().total(), 0);
        assert_eq!(cycle.works_in_cycle(), 0);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("blackoutty").join("state");
        let today = LocalDate::new(2026, 12, 28);
        let state = PersistedState {
            date: today,
            daily: 3,
            total: 17,
            works_in_cycle: 2,
        };
        state.save(&path).unwrap();
        let loaded = PersistedState::load(&path, today).unwrap();
        assert_eq!(loaded, state);
        assert_eq!(PersistedState::parse(&state.serialize()).unwrap(), state);

        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name() != "state")
            .collect();
        assert!(leftovers.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn loading_on_new_day_resets_daily_and_preserves_total() {
        let dir = temp_dir("rollover");
        let path = dir.join("blackoutty").join("state");
        let day_one = LocalDate::new(2026, 12, 28);
        let day_two = LocalDate::new(2026, 12, 29);
        let state = PersistedState {
            date: day_one,
            daily: 4,
            total: 10,
            works_in_cycle: 1,
        };
        state.save(&path).unwrap();

        let loaded = PersistedState::load(&path, day_two).unwrap();
        assert_eq!(loaded.date, day_two);
        assert_eq!(loaded.daily, 0);
        assert_eq!(loaded.total, 10);
        assert_eq!(loaded.works_in_cycle, 1);

        let mut cycle = loaded.into_cycle(day_two);
        assert_eq!(cycle.stats().daily_for(day_two), 0);
        assert_eq!(cycle.stats().total(), 10);
        let env = FakeEnvironment::new(UNIX_EPOCH, day_two);
        cycle
            .start(&env, &config(), StartOptions::default())
            .unwrap();
        env.advance(minutes(1));
        cycle.tick(&env);
        assert_eq!(cycle.stats().daily(), 1);
        assert_eq!(cycle.stats().total(), 11);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cycle_progress_is_restored_and_resets_only_after_long_break() {
        let dir = temp_dir("cycle");
        let path = dir.join("blackoutty").join("state");
        let day = LocalDate::new(2026, 12, 28);
        let cfg = config();
        let env = FakeEnvironment::new(UNIX_EPOCH, day);
        let mut cycle = Cycle::new(day);

        cycle.start(&env, &cfg, StartOptions::default()).unwrap();
        env.advance(minutes(1));
        cycle.tick(&env);
        env.advance(minutes(1));
        cycle.tick(&env);
        assert_eq!(cycle.works_in_cycle(), 1);
        PersistedState::from_cycle(&cycle).save(&path).unwrap();

        let restored = PersistedState::load(&path, day).unwrap().into_cycle(day);
        let mut cycle = restored;
        assert_eq!(cycle.works_in_cycle(), 1);
        assert_eq!(cycle.stats().total(), 1);

        cycle.start(&env, &cfg, StartOptions::default()).unwrap();
        env.advance(minutes(1));
        cycle.tick(&env);
        assert_eq!(cycle.works_in_cycle(), 2);
        assert_eq!(cycle.phase(), Phase::Break(BreakKind::Long));
        PersistedState::from_cycle(&cycle).save(&path).unwrap();
        let pending = PersistedState::load(&path, day).unwrap();
        assert_eq!(pending.works_in_cycle, 2);

        let mut cycle = pending.into_cycle(day);
        cycle.start(&env, &cfg, StartOptions::default()).unwrap();
        env.advance(minutes(1));
        cycle.tick(&env);
        assert_eq!(cycle.phase(), Phase::Break(BreakKind::Long));
        env.advance(minutes(2));
        cycle.tick(&env);
        assert_eq!(cycle.phase(), Phase::BreakCompleted(BreakKind::Long));
        assert_eq!(cycle.works_in_cycle(), 0);
        PersistedState::from_cycle(&cycle).save(&path).unwrap();
        let reset = PersistedState::load(&path, day).unwrap();
        assert_eq!(reset.works_in_cycle, 0);
        assert_eq!(reset.total, 3);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_malformed_or_invalid_state() {
        let valid = "date = 2026-12-28\ndaily = 1\ntotal = 2\ncycle = 0\n";
        assert!(PersistedState::parse(valid).is_ok());
        let cases = [
            (
                "date = 2026-02-31\ndaily = 1\ntotal = 2\ncycle = 0\n",
                "data inválida",
            ),
            (
                "date = 2026-12-28\ndaily = -1\ntotal = 2\ncycle = 0\n",
                "inteiro",
            ),
            (
                "date = 2026-12-28\ndaily = 3\ntotal = 2\ncycle = 0\n",
                "maior que total",
            ),
            (
                "date = 2026-12-28\ndaily = 1\ntotal = 2\ncycle = 0\nextra = 1\n",
                "desconhecida",
            ),
            (
                "date = 2026-12-28\ndaily = 1\ndaily = 2\ntotal = 2\ncycle = 0\n",
                "duplicada",
            ),
            ("date = 2026-12-28\ndaily = 1\ntotal = 2\n", "ausente"),
            (
                "date = 2026-12-28\ndaily 1\ntotal = 2\ncycle = 0\n",
                "chave = valor",
            ),
        ];
        for (content, expected) in cases {
            let err = PersistedState::parse(content).unwrap_err().to_string();
            assert!(
                err.contains(expected),
                "conteúdo {content:?} gerou {err:?}, esperado {expected:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn saved_state_file_is_restricted_to_owner() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("perms");
        let path = dir.join("blackoutty").join("state");
        let state = PersistedState::new(LocalDate::new(2026, 12, 28));
        state.save(&path).unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        fs::remove_dir_all(dir).unwrap();
    }
}
