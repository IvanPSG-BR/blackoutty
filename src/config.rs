use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::storage::write_atomic;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub work_minutes: u32,
    pub break_minutes: u32,
    pub long_break_minutes: u32,
    pub long_break_every: u32,
    pub sound: bool,
    pub sp_token: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            work_minutes: 25,
            break_minutes: 5,
            long_break_minutes: 0,
            long_break_every: 4,
            sound: true,
            sp_token: None,
        }
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Io { path: PathBuf, source: io::Error },
    MissingConfigDir,
    Parse { line: usize, message: String },
    UnknownKey(String),
    Invalid(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "falha ao acessar {}: {source}", path.display())
            }
            Self::MissingConfigDir => write!(
                f,
                "não foi possível determinar o diretório de configuração do SO"
            ),
            Self::Parse { line, message } => {
                write!(f, "configuração inválida na linha {line}: {message}")
            }
            Self::UnknownKey(key) => write!(f, "chave desconhecida: {key}"),
            Self::Invalid(message) => write!(f, "configuração inválida: {message}"),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.work_minutes == 0 {
            return Err(ConfigError::Invalid(
                "work deve ser maior que zero".to_string(),
            ));
        }
        if self.break_minutes == 0 {
            return Err(ConfigError::Invalid(
                "break deve ser maior que zero".to_string(),
            ));
        }
        if self.long_break_every == 0 {
            return Err(ConfigError::Invalid(
                "long_break_every deve ser maior que zero".to_string(),
            ));
        }
        if let Some(token) = &self.sp_token {
            if token.is_empty() {
                return Err(ConfigError::Invalid(
                    "sp_token deve ser vazio ou um token válido".to_string(),
                ));
            }
            if token.chars().any(char::is_control) || token.trim() != token {
                return Err(ConfigError::Invalid(
                    "sp_token não pode conter caracteres de controle nem espaços nas pontas"
                        .to_string(),
                ));
            }
        }
        Ok(())
    }

    pub fn parse(content: &str) -> Result<Self, ConfigError> {
        let mut config = Self::default();
        let mut seen = Vec::new();

        for (index, raw_line) in content.lines().enumerate() {
            let line_number = index + 1;
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((raw_key, raw_value)) = line.split_once('=') else {
                return Err(ConfigError::Parse {
                    line: line_number,
                    message: "esperado chave = valor".to_string(),
                });
            };
            let key = raw_key.trim();
            let value = raw_value.trim();
            if key.is_empty() {
                return Err(ConfigError::Parse {
                    line: line_number,
                    message: "chave vazia".to_string(),
                });
            }
            if seen.contains(&key) {
                return Err(ConfigError::Parse {
                    line: line_number,
                    message: format!("chave duplicada: {key}"),
                });
            }
            seen.push(key);

            config.apply_value(key, value).map_err(|err| match err {
                ConfigError::UnknownKey(_) => ConfigError::Parse {
                    line: line_number,
                    message: format!("chave desconhecida: {key}"),
                },
                ConfigError::Invalid(message) => ConfigError::Parse {
                    line: line_number,
                    message,
                },
                other => other,
            })?;
        }

        config.validate()?;
        Ok(config)
    }

    pub fn set(&mut self, key: &str, value: &str) -> Result<(), ConfigError> {
        let mut updated = self.clone();
        updated.apply_value(key, value.trim())?;
        updated.validate()?;
        *self = updated;
        Ok(())
    }

    pub fn reset(&mut self, key: Option<&str>) -> Result<(), ConfigError> {
        let defaults = Self::default();
        let mut updated = self.clone();
        match key {
            None => updated = defaults,
            Some("work") => updated.work_minutes = defaults.work_minutes,
            Some("break") => updated.break_minutes = defaults.break_minutes,
            Some("long_break") => updated.long_break_minutes = defaults.long_break_minutes,
            Some("long_break_every") => updated.long_break_every = defaults.long_break_every,
            Some("sound") => updated.sound = defaults.sound,
            Some("sp_token") => updated.sp_token = defaults.sp_token,
            Some(other) => return Err(ConfigError::UnknownKey(other.to_string())),
        }
        updated.validate()?;
        *self = updated;
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match fs::read_to_string(path) {
            Ok(content) => Self::parse(&content),
            Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(ConfigError::Io {
                path: path.to_path_buf(),
                source,
            }),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        self.validate()?;
        let content = self.serialize();
        write_atomic(path, &content).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })
    }

    pub fn serialize(&self) -> String {
        let mut output = String::new();
        output.push_str(&format!("work = {}\n", self.work_minutes));
        output.push_str(&format!("break = {}\n", self.break_minutes));
        output.push_str(&format!("long_break = {}\n", self.long_break_minutes));
        output.push_str(&format!("long_break_every = {}\n", self.long_break_every));
        output.push_str(&format!("sound = {}\n", self.sound));
        output.push_str(&format!(
            "sp_token = {}\n",
            self.sp_token.as_deref().unwrap_or("")
        ));
        output
    }

    fn apply_value(&mut self, key: &str, value: &str) -> Result<(), ConfigError> {
        match key {
            "work" => self.work_minutes = parse_u32("work", value)?,
            "break" => self.break_minutes = parse_u32("break", value)?,
            "long_break" => self.long_break_minutes = parse_u32("long_break", value)?,
            "long_break_every" => {
                self.long_break_every = parse_u32("long_break_every", value)?;
            }
            "sound" => {
                self.sound = match value {
                    "true" => true,
                    "false" => false,
                    _ => {
                        return Err(ConfigError::Invalid(format!(
                            "sound deve ser true ou false, recebido: {value}"
                        )));
                    }
                };
            }
            "sp_token" => {
                self.sp_token = if value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                };
            }
            _ => return Err(ConfigError::UnknownKey(key.to_string())),
        }
        Ok(())
    }
}

fn parse_u32(key: &str, value: &str) -> Result<u32, ConfigError> {
    value
        .parse::<u32>()
        .map_err(|_| ConfigError::Invalid(format!("{key} deve ser um inteiro não negativo")))
}

pub fn default_config_path() -> Result<PathBuf, ConfigError> {
    let base = config_base_dir().ok_or(ConfigError::MissingConfigDir)?;
    Ok(base.join("blackoutty").join("config"))
}

#[cfg(unix)]
fn config_base_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        let path = PathBuf::from(xdg);
        if path.is_absolute() {
            return Some(path);
        }
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
}

#[cfg(windows)]
fn config_base_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

#[cfg(not(any(unix, windows)))]
fn config_base_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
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
            "blackoutty-config-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_match_spec() {
        let config = Config::default();
        assert_eq!(config.work_minutes, 25);
        assert_eq!(config.break_minutes, 5);
        assert_eq!(config.long_break_minutes, 0);
        assert_eq!(config.long_break_every, 4);
        assert!(config.sound);
        assert_eq!(config.sp_token, None);
        config.validate().unwrap();
    }

    #[test]
    fn missing_file_loads_defaults() {
        let dir = temp_dir("missing");
        let path = dir.join("blackoutty").join("config");
        assert_eq!(Config::load(&path).unwrap(), Config::default());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("blackoutty").join("config");
        let mut config = Config {
            work_minutes: 40,
            break_minutes: 10,
            long_break_minutes: 20,
            long_break_every: 3,
            sound: false,
            sp_token: Some("token-secreto=123".to_string()),
        };
        config.validate().unwrap();
        config.save(&path).unwrap();

        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded, config);

        config.set("work", "30").unwrap();
        assert_eq!(config.work_minutes, 30);
        let err = config.set("work", "0").unwrap_err();
        assert!(err.to_string().contains("work"));
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap().work_minutes, 30);

        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name() != "config")
            .collect();
        assert!(leftovers.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn partial_file_uses_defaults_for_missing_keys() {
        let config = Config::parse("# comentário\nwork = 50\nsound = false\n").unwrap();
        assert_eq!(config.work_minutes, 50);
        assert_eq!(config.break_minutes, 5);
        assert_eq!(config.long_break_minutes, 0);
        assert!(!config.sound);
        assert_eq!(config.sp_token, None);
    }

    #[test]
    fn rejects_invalid_content() {
        let cases = [
            ("work = 0\n", "maior que zero"),
            ("break = 0\n", "maior que zero"),
            ("long_break_every = 0\n", "maior que zero"),
            ("work = abc\n", "inteiro"),
            ("sound = talvez\n", "true ou false"),
            ("desconhecida = 1\n", "desconhecida"),
            ("work 25\n", "chave = valor"),
            ("work = 25\nwork = 30\n", "duplicada"),
            ("sp_token = com\ncontrole\n", "chave = valor"),
        ];
        for (content, expected) in cases {
            let err = Config::parse(content).unwrap_err().to_string();
            assert!(
                err.contains(expected),
                "conteúdo {content:?} gerou {err:?}, esperado {expected:?}"
            );
        }
    }

    #[test]
    fn reset_restores_one_key_or_all_defaults() {
        let mut config = Config {
            work_minutes: 40,
            break_minutes: 10,
            long_break_minutes: 20,
            long_break_every: 3,
            sound: false,
            sp_token: Some("segredo".to_string()),
        };
        config.reset(Some("work")).unwrap();
        assert_eq!(config.work_minutes, 25);
        assert_eq!(config.break_minutes, 10);
        assert_eq!(config.sp_token.as_deref(), Some("segredo"));
        config.reset(Some("sp_token")).unwrap();
        assert_eq!(config.sp_token, None);
        assert!(config.reset(Some("inexistente")).is_err());
        config.reset(None).unwrap();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn long_break_zero_is_valid_and_negative_is_invalid() {
        let config = Config::parse("long_break = 0\n").unwrap();
        assert_eq!(config.long_break_minutes, 0);
        let err = Config::parse("long_break = -1\n").unwrap_err().to_string();
        assert!(err.contains("long_break"));
    }

    #[cfg(unix)]
    #[test]
    fn saved_file_is_restricted_to_owner() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("perms");
        let path = dir.join("blackoutty").join("config");
        Config::default().save(&path).unwrap();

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
