use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl LocalDate {
    pub const fn new(year: i32, month: u8, day: u8) -> Self {
        Self { year, month, day }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let bytes = value.as_bytes();
        if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
            return None;
        }
        if bytes
            .iter()
            .enumerate()
            .any(|(index, byte)| !matches!(index, 4 | 7) && !byte.is_ascii_digit())
        {
            return None;
        }
        let year = value[0..4].parse::<i32>().ok()?;
        let month = value[5..7].parse::<u8>().ok()?;
        let day = value[8..10].parse::<u8>().ok()?;
        if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
            return None;
        }
        Some(Self { year, month, day })
    }
}

impl fmt::Display for LocalDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if leap { 29 } else { 28 }
        }
        _ => 0,
    }
}

pub trait Environment {
    fn now(&self) -> SystemTime;
    fn local_date(&self, at: SystemTime) -> LocalDate;

    fn today(&self) -> LocalDate {
        self.local_date(self.now())
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemEnvironment;

impl Environment for SystemEnvironment {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn local_date(&self, at: SystemTime) -> LocalDate {
        system_local_date(at)
    }
}

pub(crate) fn system_local_date(at: SystemTime) -> LocalDate {
    let seconds = unix_seconds(at);
    let local = os_local_date(seconds);
    local.unwrap_or_else(|| date_from_unix_seconds(seconds, 0))
}

fn unix_seconds(at: SystemTime) -> i64 {
    match at.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(error) => -(error.duration().as_secs() as i64),
    }
}

#[cfg(unix)]
fn os_local_date(seconds: i64) -> Option<LocalDate> {
    use std::os::raw::{c_char, c_int, c_long};

    #[repr(C)]
    struct Tm {
        tm_sec: c_int,
        tm_min: c_int,
        tm_hour: c_int,
        tm_mday: c_int,
        tm_mon: c_int,
        tm_year: c_int,
        tm_wday: c_int,
        tm_yday: c_int,
        tm_isdst: c_int,
        tm_gmtoff: c_long,
        tm_zone: *const c_char,
    }

    unsafe extern "C" {
        fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
    }

    let mut tm = Tm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
    };
    let result = unsafe { localtime_r(&seconds, &mut tm) };
    if result.is_null() {
        return None;
    }
    Some(LocalDate {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u8,
        day: tm.tm_mday as u8,
    })
}

#[cfg(windows)]
fn os_local_date(seconds: i64) -> Option<LocalDate> {
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[repr(C)]
    struct WinSystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToLocalFileTime(
            file_time: *const FileTime,
            local_file_time: *mut FileTime,
        ) -> i32;
        fn FileTimeToSystemTime(file_time: *const FileTime, system_time: *mut WinSystemTime)
        -> i32;
    }

    if seconds < 0 {
        return None;
    }
    let ticks = (seconds as u64)
        .checked_mul(10_000_000)?
        .checked_add(116_444_736_000_000_000)?;
    let utc = FileTime {
        low: ticks as u32,
        high: (ticks >> 32) as u32,
    };
    let mut local = FileTime { low: 0, high: 0 };
    let mut system = WinSystemTime {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    let ok = unsafe {
        FileTimeToLocalFileTime(&utc, &mut local) != 0
            && FileTimeToSystemTime(&local, &mut system) != 0
    };
    if !ok {
        return None;
    }
    Some(LocalDate {
        year: system.year as i32,
        month: system.month as u8,
        day: system.day as u8,
    })
}

#[cfg(not(any(unix, windows)))]
fn os_local_date(_seconds: i64) -> Option<LocalDate> {
    None
}

pub(crate) fn date_from_unix_seconds(seconds: i64, offset_seconds: i64) -> LocalDate {
    let days = (seconds + offset_seconds).div_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    LocalDate { year, month, day }
}

fn civil_from_days(days: i64) -> (i32, u8, u8) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    (year as i32, month as u8, day as u8)
}

#[cfg(test)]
pub(crate) mod testing {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime};

    use super::{Environment, LocalDate};

    #[derive(Clone)]
    pub struct FakeEnvironment {
        now: Arc<Mutex<SystemTime>>,
        today: Arc<Mutex<LocalDate>>,
    }

    impl FakeEnvironment {
        pub fn new(now: SystemTime, today: LocalDate) -> Self {
            Self {
                now: Arc::new(Mutex::new(now)),
                today: Arc::new(Mutex::new(today)),
            }
        }

        pub fn advance(&self, duration: Duration) {
            let mut now = self.now.lock().unwrap();
            *now += duration;
        }

        pub fn set_today(&self, today: LocalDate) {
            *self.today.lock().unwrap() = today;
        }
    }

    impl Environment for FakeEnvironment {
        fn now(&self) -> SystemTime {
            *self.now.lock().unwrap()
        }

        fn local_date(&self, _at: SystemTime) -> LocalDate {
            *self.today.lock().unwrap()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn converts_unix_seconds_to_utc_date() {
        assert_eq!(date_from_unix_seconds(0, 0), LocalDate::new(1970, 1, 1));
        assert_eq!(
            date_from_unix_seconds(86_399, 0),
            LocalDate::new(1970, 1, 1)
        );
        assert_eq!(
            date_from_unix_seconds(86_400, 0),
            LocalDate::new(1970, 1, 2)
        );
        assert_eq!(
            date_from_unix_seconds(1_798_416_000, 0),
            LocalDate::new(2026, 12, 28)
        );
        assert_eq!(
            date_from_unix_seconds(86_400 - 3 * 3600, 3 * 3600),
            LocalDate::new(1970, 1, 2)
        );
    }

    #[test]
    fn date_parse_and_display_roundtrip() {
        let date = LocalDate::new(2026, 12, 28);
        assert_eq!(date.to_string(), "2026-12-28");
        assert_eq!(LocalDate::parse("2026-12-28"), Some(date));
        assert_eq!(LocalDate::parse("2026-13-01"), None);
        assert_eq!(LocalDate::parse("2026-02-31"), None);
        assert_eq!(LocalDate::parse("2026-1-1"), None);
        assert_eq!(LocalDate::parse("+2026-12-28"), None);
        assert_eq!(LocalDate::parse("2025-02-29"), None);
        assert_eq!(
            LocalDate::parse("2024-02-29"),
            Some(LocalDate::new(2024, 2, 29))
        );
        assert_eq!(LocalDate::parse("2026-12-28-1"), None);
        assert_eq!(LocalDate::parse("abc"), None);
    }

    #[test]
    fn system_environment_provides_current_date() {
        let env = SystemEnvironment;
        let now = env.now();
        let date = env.local_date(now);
        assert!((2024..=3000).contains(&date.year));
        assert!((1..=12).contains(&date.month));
        assert!((1..=31).contains(&date.day));
    }

    #[test]
    fn system_environment_handles_epoch_and_future() {
        let env = SystemEnvironment;
        let epoch_date = env.local_date(UNIX_EPOCH);
        assert!((1969..=1970).contains(&epoch_date.year));

        let seconds: u64 = 1_798_416_000;
        let future_date = env.local_date(UNIX_EPOCH + Duration::from_secs(seconds));
        let earliest = date_from_unix_seconds(seconds as i64, -12 * 3600);
        let latest = date_from_unix_seconds(seconds as i64, 14 * 3600);
        assert!(
            future_date >= earliest && future_date <= latest,
            "data {future_date} fora do intervalo [{earliest}, {latest}]"
        );
    }
}
