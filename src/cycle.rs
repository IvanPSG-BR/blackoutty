use std::fmt;
use std::time::{Duration, SystemTime};

use crate::clock::{Environment, LocalDate};
use crate::config::Config;
use crate::stats::Stats;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakKind {
    Short,
    Long,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Working,
    Paused,
    Break(BreakKind),
    BreakCompleted(BreakKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    WorkFinished,
    BreakFinished(BreakKind),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StartOptions {
    pub work_minutes: Option<u32>,
    pub break_minutes: Option<u32>,
    pub task: Option<String>,
    pub no_suspend: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CycleError {
    SessionActive,
    NotWorking,
    NotPaused,
    NotActive,
    TaskNotEditable,
    InvalidDuration(&'static str),
}

impl fmt::Display for CycleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SessionActive => write!(f, "já existe uma sessão ativa"),
            Self::NotWorking => write!(f, "não há trabalho em andamento"),
            Self::NotPaused => write!(f, "não há trabalho pausado"),
            Self::NotActive => write!(f, "não há sessão ativa"),
            Self::TaskNotEditable => write!(f, "tarefa não pode ser editada neste estado"),
            Self::InvalidDuration(field) => write!(f, "duração inválida para {field}"),
        }
    }
}

impl std::error::Error for CycleError {}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BreakMode {
    PendingSuspend,
    Countdown {
        error: Option<String>,
        early_wake: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Idle,
    Working {
        deadline: SystemTime,
    },
    Paused {
        remaining: Duration,
    },
    Break {
        kind: BreakKind,
        deadline: SystemTime,
        mode: BreakMode,
    },
    BreakCompleted {
        kind: BreakKind,
    },
}

#[derive(Debug, Clone, Copy)]
struct SessionSettings {
    short_break: Duration,
    long_break: Duration,
    long_break_every: u32,
    no_suspend: bool,
}

#[derive(Debug, Clone)]
pub struct Cycle {
    state: State,
    task: Option<String>,
    works_in_cycle: u32,
    stats: Stats,
    session: Option<SessionSettings>,
}

impl Cycle {
    pub fn new(today: LocalDate) -> Self {
        Self {
            state: State::Idle,
            task: None,
            works_in_cycle: 0,
            stats: Stats::new(today),
            session: None,
        }
    }

    pub fn restore(today: LocalDate, mut stats: Stats, works_in_cycle: u32) -> Self {
        stats.roll_to(today);
        Self {
            state: State::Idle,
            task: None,
            works_in_cycle,
            stats,
            session: None,
        }
    }

    pub fn start(
        &mut self,
        env: &dyn Environment,
        config: &Config,
        options: StartOptions,
    ) -> Result<(), CycleError> {
        if matches!(
            &self.state,
            State::Working { .. } | State::Paused { .. } | State::Break { .. }
        ) {
            return Err(CycleError::SessionActive);
        }

        let work_minutes = options.work_minutes.unwrap_or(config.work_minutes);
        let break_minutes = options.break_minutes.unwrap_or(config.break_minutes);
        if work_minutes == 0 {
            return Err(CycleError::InvalidDuration("work"));
        }
        if break_minutes == 0 {
            return Err(CycleError::InvalidDuration("break"));
        }
        if config.long_break_every == 0 {
            return Err(CycleError::InvalidDuration("long_break_every"));
        }

        let work = Duration::from_secs(u64::from(work_minutes) * 60);
        let short_break = Duration::from_secs(u64::from(break_minutes) * 60);
        let long_break = Duration::from_secs(u64::from(config.long_break_minutes) * 60);
        let deadline = env
            .now()
            .checked_add(work)
            .ok_or(CycleError::InvalidDuration("work"))?;

        if let Some(task) = options.task {
            self.task = Some(task);
        }
        self.session = Some(SessionSettings {
            short_break,
            long_break,
            long_break_every: config.long_break_every,
            no_suspend: options.no_suspend,
        });
        self.state = State::Working { deadline };
        Ok(())
    }

    pub fn pause(&mut self, env: &dyn Environment) -> Result<(), CycleError> {
        let State::Working { deadline } = &self.state else {
            return Err(CycleError::NotWorking);
        };
        let remaining = deadline.duration_since(env.now()).unwrap_or(Duration::ZERO);
        self.state = State::Paused { remaining };
        Ok(())
    }

    pub fn resume(&mut self, env: &dyn Environment) -> Result<(), CycleError> {
        let State::Paused { remaining } = &self.state else {
            return Err(CycleError::NotPaused);
        };
        let remaining = *remaining;
        let deadline = env
            .now()
            .checked_add(remaining)
            .ok_or(CycleError::InvalidDuration("work"))?;
        self.state = State::Working { deadline };
        Ok(())
    }

    pub fn cancel(&mut self) -> Result<(), CycleError> {
        if matches!(&self.state, State::Idle) {
            return Err(CycleError::NotActive);
        }
        self.state = State::Idle;
        self.session = None;
        Ok(())
    }

    pub fn edit_task(&mut self, task: Option<String>) -> Result<(), CycleError> {
        if matches!(&self.state, State::Working { .. } | State::Break { .. }) {
            return Err(CycleError::TaskNotEditable);
        }
        self.task = task;
        Ok(())
    }

    pub fn tick(&mut self, env: &dyn Environment) -> Vec<Event> {
        let now = env.now();
        let mut events = Vec::new();

        match &self.state {
            State::Working { deadline } if now >= *deadline => {
                let today = env.today();
                self.stats.record(today);
                self.works_in_cycle = self.works_in_cycle.saturating_add(1);
                events.push(Event::WorkFinished);

                if let Some(session) = self.session {
                    let kind = if session.long_break > Duration::ZERO
                        && self.works_in_cycle >= session.long_break_every
                    {
                        BreakKind::Long
                    } else {
                        BreakKind::Short
                    };
                    let break_duration = match kind {
                        BreakKind::Short => session.short_break,
                        BreakKind::Long => session.long_break,
                    };
                    let break_deadline = now.checked_add(break_duration).unwrap_or(now);
                    let mode = if session.no_suspend {
                        BreakMode::Countdown {
                            error: None,
                            early_wake: false,
                        }
                    } else {
                        BreakMode::PendingSuspend
                    };
                    self.state = State::Break {
                        kind,
                        deadline: break_deadline,
                        mode,
                    };
                }
            }
            State::Break { kind, deadline, .. } if now >= *deadline => {
                let kind = *kind;
                if kind == BreakKind::Long {
                    self.works_in_cycle = 0;
                }
                self.state = State::BreakCompleted { kind };
                events.push(Event::BreakFinished(kind));
            }
            _ => {}
        }

        events
    }

    pub fn pending_suspend(&self) -> Option<SystemTime> {
        match &self.state {
            State::Break {
                deadline,
                mode: BreakMode::PendingSuspend,
                ..
            } => Some(*deadline),
            _ => None,
        }
    }

    pub fn suspend_returned(&mut self, env: &dyn Environment) -> bool {
        let State::Break { deadline, mode, .. } = &mut self.state else {
            return false;
        };
        if !matches!(mode, BreakMode::PendingSuspend) {
            return false;
        }
        *mode = BreakMode::Countdown {
            error: None,
            early_wake: env.now() < *deadline,
        };
        true
    }

    pub fn suspend_failed(&mut self, message: impl Into<String>) -> bool {
        let State::Break { mode, .. } = &mut self.state else {
            return false;
        };
        if !matches!(mode, BreakMode::PendingSuspend) {
            return false;
        }
        *mode = BreakMode::Countdown {
            error: Some(message.into()),
            early_wake: false,
        };
        true
    }

    pub fn break_error(&self) -> Option<&str> {
        match &self.state {
            State::Break {
                mode:
                    BreakMode::Countdown {
                        error: Some(error), ..
                    },
                ..
            } => Some(error),
            _ => None,
        }
    }

    pub fn woke_early(&self) -> bool {
        matches!(
            &self.state,
            State::Break {
                mode: BreakMode::Countdown {
                    early_wake: true,
                    ..
                },
                ..
            }
        )
    }

    pub fn phase(&self) -> Phase {
        match &self.state {
            State::Idle => Phase::Idle,
            State::Working { .. } => Phase::Working,
            State::Paused { .. } => Phase::Paused,
            State::Break { kind, .. } => Phase::Break(*kind),
            State::BreakCompleted { kind } => Phase::BreakCompleted(*kind),
        }
    }

    pub fn remaining(&self, env: &dyn Environment) -> Option<Duration> {
        match &self.state {
            State::Working { deadline } => {
                Some(deadline.duration_since(env.now()).unwrap_or(Duration::ZERO))
            }
            State::Paused { remaining } => Some(*remaining),
            State::Break { deadline, .. } => {
                Some(deadline.duration_since(env.now()).unwrap_or(Duration::ZERO))
            }
            State::Idle | State::BreakCompleted { .. } => None,
        }
    }

    pub fn task(&self) -> Option<&str> {
        self.task.as_deref()
    }

    pub fn works_in_cycle(&self) -> u32 {
        self.works_in_cycle
    }

    pub fn no_suspend(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.no_suspend)
    }

    pub fn stats(&self) -> &Stats {
        &self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::testing::FakeEnvironment;
    use std::time::UNIX_EPOCH;

    fn config() -> Config {
        Config {
            work_minutes: 25,
            break_minutes: 5,
            long_break_minutes: 15,
            long_break_every: 2,
            sound: true,
            sp_token: None,
        }
    }

    fn minutes(value: u64) -> Duration {
        Duration::from_secs(value * 60)
    }

    fn setup() -> (Cycle, FakeEnvironment) {
        let day = LocalDate::new(2026, 12, 28);
        let env = FakeEnvironment::new(UNIX_EPOCH, day);
        (Cycle::new(day), env)
    }

    #[test]
    fn work_finish_counts_stats_and_starts_short_break() {
        let config = config();
        let (mut cycle, env) = setup();
        let options = StartOptions {
            task: Some("escrever teste".to_string()),
            ..Default::default()
        };
        cycle.start(&env, &config, options).unwrap();
        assert_eq!(cycle.phase(), Phase::Working);
        assert_eq!(cycle.task(), Some("escrever teste"));
        assert_eq!(cycle.remaining(&env), Some(minutes(25)));

        env.advance(minutes(25));
        assert_eq!(cycle.tick(&env), vec![Event::WorkFinished]);
        assert_eq!(cycle.phase(), Phase::Break(BreakKind::Short));
        assert_eq!(cycle.remaining(&env), Some(minutes(5)));
        assert_eq!(cycle.works_in_cycle(), 1);
        assert_eq!(cycle.stats().daily(), 1);
        assert_eq!(cycle.stats().total(), 1);

        env.advance(minutes(5));
        assert_eq!(
            cycle.tick(&env),
            vec![Event::BreakFinished(BreakKind::Short)]
        );
        assert_eq!(cycle.phase(), Phase::BreakCompleted(BreakKind::Short));
        assert_eq!(cycle.works_in_cycle(), 1);
        assert_eq!(cycle.stats().total(), 1);
    }

    #[test]
    fn long_break_triggers_at_interval_and_resets_cycle() {
        let config = config();
        let (mut cycle, env) = setup();

        for expected_works in 1..=2 {
            cycle.start(&env, &config, StartOptions::default()).unwrap();
            env.advance(minutes(25));
            assert_eq!(cycle.tick(&env), vec![Event::WorkFinished]);
            assert_eq!(cycle.works_in_cycle(), expected_works);
            if expected_works == 1 {
                assert_eq!(cycle.phase(), Phase::Break(BreakKind::Short));
                env.advance(minutes(5));
                cycle.tick(&env);
                assert_eq!(cycle.phase(), Phase::BreakCompleted(BreakKind::Short));
            } else {
                assert_eq!(cycle.phase(), Phase::Break(BreakKind::Long));
                assert_eq!(cycle.remaining(&env), Some(minutes(15)));
                env.advance(minutes(15));
                assert_eq!(
                    cycle.tick(&env),
                    vec![Event::BreakFinished(BreakKind::Long)]
                );
                assert_eq!(cycle.phase(), Phase::BreakCompleted(BreakKind::Long));
                assert_eq!(cycle.works_in_cycle(), 0);
            }
        }
        assert_eq!(cycle.stats().total(), 2);
    }

    #[test]
    fn long_break_disabled_never_triggers_and_keeps_progress() {
        let mut config = config();
        config.long_break_minutes = 0;
        config.long_break_every = 1;
        let (mut cycle, env) = setup();

        for _ in 0..2 {
            cycle.start(&env, &config, StartOptions::default()).unwrap();
            env.advance(minutes(25));
            cycle.tick(&env);
            assert_eq!(cycle.phase(), Phase::Break(BreakKind::Short));
            env.advance(minutes(5));
            cycle.tick(&env);
        }
        assert_eq!(cycle.works_in_cycle(), 2);
        assert_eq!(cycle.stats().total(), 2);
    }

    #[test]
    fn pause_resume_preserve_remaining_time() {
        let config = config();
        let (mut cycle, env) = setup();
        cycle.start(&env, &config, StartOptions::default()).unwrap();

        env.advance(minutes(10));
        cycle.pause(&env).unwrap();
        assert_eq!(cycle.phase(), Phase::Paused);
        assert_eq!(cycle.remaining(&env), Some(minutes(15)));

        env.advance(minutes(3));
        assert_eq!(cycle.phase(), Phase::Paused);
        assert_eq!(cycle.remaining(&env), Some(minutes(15)));
        assert_eq!(cycle.tick(&env), vec![]);

        cycle.resume(&env).unwrap();
        assert_eq!(cycle.phase(), Phase::Working);
        assert_eq!(cycle.remaining(&env), Some(minutes(15)));

        env.advance(minutes(14));
        assert_eq!(cycle.tick(&env), vec![]);
        env.advance(minutes(1));
        assert_eq!(cycle.tick(&env), vec![Event::WorkFinished]);
        assert_eq!(cycle.stats().total(), 1);
    }

    #[test]
    fn cancel_discards_work_without_counting() {
        let config = config();
        let (mut cycle, env) = setup();
        cycle.start(&env, &config, StartOptions::default()).unwrap();
        env.advance(minutes(20));
        cycle.cancel().unwrap();
        assert_eq!(cycle.phase(), Phase::Idle);
        assert_eq!(cycle.stats().total(), 0);
        assert_eq!(cycle.works_in_cycle(), 0);
        assert_eq!(cycle.cancel(), Err(CycleError::NotActive));

        cycle.start(&env, &config, StartOptions::default()).unwrap();
        cycle.pause(&env).unwrap();
        cycle.cancel().unwrap();
        assert_eq!(cycle.phase(), Phase::Idle);
        assert_eq!(cycle.stats().total(), 0);

        cycle.start(&env, &config, StartOptions::default()).unwrap();
        env.advance(minutes(25));
        cycle.tick(&env);
        cycle.cancel().unwrap();
        assert_eq!(cycle.phase(), Phase::Idle);
        assert_eq!(cycle.stats().total(), 1);
        assert_eq!(cycle.works_in_cycle(), 1);
    }

    #[test]
    fn rejects_invalid_state_transitions() {
        let config = config();
        let (mut cycle, env) = setup();
        assert_eq!(cycle.pause(&env), Err(CycleError::NotWorking));
        assert_eq!(cycle.resume(&env), Err(CycleError::NotPaused));
        assert_eq!(cycle.cancel(), Err(CycleError::NotActive));

        cycle.start(&env, &config, StartOptions::default()).unwrap();
        assert_eq!(
            cycle.start(&env, &config, StartOptions::default()),
            Err(CycleError::SessionActive)
        );
        assert_eq!(cycle.resume(&env), Err(CycleError::NotPaused));
        cycle.pause(&env).unwrap();
        assert_eq!(cycle.pause(&env), Err(CycleError::NotWorking));
        assert_eq!(
            cycle.start(&env, &config, StartOptions::default()),
            Err(CycleError::SessionActive)
        );
    }

    #[test]
    fn start_allows_break_completed_and_overrides_are_per_session() {
        let config = config();
        let (mut cycle, env) = setup();
        let first = StartOptions {
            work_minutes: Some(1),
            break_minutes: Some(2),
            task: Some("tarefa".to_string()),
            ..Default::default()
        };
        cycle.start(&env, &config, first).unwrap();
        env.advance(minutes(1));
        cycle.tick(&env);
        assert_eq!(cycle.phase(), Phase::Break(BreakKind::Short));
        assert_eq!(cycle.remaining(&env), Some(minutes(2)));
        env.advance(minutes(2));
        cycle.tick(&env);
        assert_eq!(cycle.phase(), Phase::BreakCompleted(BreakKind::Short));

        cycle.start(&env, &config, StartOptions::default()).unwrap();
        assert_eq!(cycle.phase(), Phase::Working);
        assert_eq!(cycle.task(), Some("tarefa"));
        assert_eq!(cycle.remaining(&env), Some(minutes(25)));
    }

    #[test]
    fn no_suspend_is_per_session_and_cleared_by_cancel() {
        let config = config();
        let (mut cycle, env) = setup();
        assert!(!cycle.no_suspend());
        cycle
            .start(
                &env,
                &config,
                StartOptions {
                    no_suspend: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(cycle.no_suspend());
        cycle.cancel().unwrap();
        assert!(!cycle.no_suspend());
        cycle.start(&env, &config, StartOptions::default()).unwrap();
        assert!(!cycle.no_suspend());
    }

    #[test]
    fn rejects_zero_duration_overrides() {
        let config = config();
        let (mut cycle, env) = setup();
        let err = cycle
            .start(
                &env,
                &config,
                StartOptions {
                    work_minutes: Some(0),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(err, CycleError::InvalidDuration("work"));
        let err = cycle
            .start(
                &env,
                &config,
                StartOptions {
                    break_minutes: Some(0),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(err, CycleError::InvalidDuration("break"));
        assert_eq!(cycle.phase(), Phase::Idle);
    }

    #[test]
    fn task_can_only_be_edited_in_allowed_states() {
        let config = config();
        let (mut cycle, env) = setup();
        assert_eq!(cycle.task(), None);
        cycle.edit_task(Some("ocioso".to_string())).unwrap();
        assert_eq!(cycle.task(), Some("ocioso"));

        cycle.start(&env, &config, StartOptions::default()).unwrap();
        assert_eq!(
            cycle.edit_task(Some("x".to_string())),
            Err(CycleError::TaskNotEditable)
        );

        cycle.pause(&env).unwrap();
        cycle.edit_task(Some("pausado".to_string())).unwrap();
        assert_eq!(cycle.task(), Some("pausado"));

        cycle.resume(&env).unwrap();
        env.advance(minutes(25));
        cycle.tick(&env);
        assert_eq!(
            cycle.edit_task(Some("pausa".to_string())),
            Err(CycleError::TaskNotEditable)
        );
        env.advance(minutes(5));
        cycle.tick(&env);
        cycle
            .edit_task(Some("pausa concluída".to_string()))
            .unwrap();
        assert_eq!(cycle.task(), Some("pausa concluída"));

        cycle.edit_task(None).unwrap();
        assert_eq!(cycle.task(), None);
    }

    #[test]
    fn daily_stats_roll_over_on_date_change() {
        let config = config();
        let day_one = LocalDate::new(2026, 12, 28);
        let day_two = LocalDate::new(2026, 12, 29);
        let env = FakeEnvironment::new(UNIX_EPOCH, day_one);
        let mut cycle = Cycle::new(day_one);

        cycle.start(&env, &config, StartOptions::default()).unwrap();
        env.advance(minutes(25));
        cycle.tick(&env);
        env.advance(minutes(5));
        cycle.tick(&env);
        assert_eq!(cycle.stats().daily(), 1);

        env.set_today(day_two);
        assert_eq!(cycle.stats().daily_for(day_two), 0);
        cycle.start(&env, &config, StartOptions::default()).unwrap();
        env.advance(minutes(25));
        cycle.tick(&env);
        assert_eq!(cycle.stats().date(), day_two);
        assert_eq!(cycle.stats().daily(), 1);
        assert_eq!(cycle.stats().total(), 2);
    }

    #[test]
    fn work_finish_schedules_suspend_at_break_deadline() {
        let config = config();
        let (mut cycle, env) = setup();
        cycle.start(&env, &config, StartOptions::default()).unwrap();
        env.advance(minutes(25));

        assert_eq!(cycle.tick(&env), vec![Event::WorkFinished]);
        assert_eq!(cycle.phase(), Phase::Break(BreakKind::Short));
        assert_eq!(cycle.pending_suspend(), Some(UNIX_EPOCH + minutes(30)));
        assert_eq!(cycle.break_error(), None);
        assert!(!cycle.woke_early());

        env.advance(minutes(5));
        assert!(cycle.suspend_returned(&env));
        assert!(!cycle.woke_early());
        assert_eq!(
            cycle.tick(&env),
            vec![Event::BreakFinished(BreakKind::Short)]
        );
        assert_eq!(cycle.phase(), Phase::BreakCompleted(BreakKind::Short));
        assert_eq!(cycle.pending_suspend(), None);

        cycle.start(&env, &config, StartOptions::default()).unwrap();
        env.advance(minutes(25));
        assert_eq!(cycle.tick(&env), vec![Event::WorkFinished]);
        assert_eq!(cycle.phase(), Phase::Break(BreakKind::Long));
        assert_eq!(cycle.pending_suspend(), Some(env.now() + minutes(15)));
        assert_eq!(cycle.remaining(&env), Some(minutes(15)));
    }

    #[test]
    fn suspend_failure_falls_back_to_countdown_with_error_without_retry() {
        let config = config();
        let (mut cycle, env) = setup();
        cycle.start(&env, &config, StartOptions::default()).unwrap();
        env.advance(minutes(25));
        assert_eq!(cycle.tick(&env), vec![Event::WorkFinished]);
        assert!(cycle.pending_suspend().is_some());

        assert!(cycle.suspend_failed("sem permissão para suspender"));
        assert_eq!(cycle.pending_suspend(), None);
        assert_eq!(cycle.break_error(), Some("sem permissão para suspender"));
        assert!(!cycle.woke_early());
        assert_eq!(cycle.phase(), Phase::Break(BreakKind::Short));
        assert_eq!(cycle.remaining(&env), Some(minutes(5)));

        env.advance(minutes(2));
        assert_eq!(cycle.tick(&env), vec![]);
        assert_eq!(cycle.break_error(), Some("sem permissão para suspender"));
        assert!(!cycle.suspend_failed("outra falha"));
        assert_eq!(cycle.break_error(), Some("sem permissão para suspender"));

        env.advance(minutes(3));
        assert_eq!(
            cycle.tick(&env),
            vec![Event::BreakFinished(BreakKind::Short)]
        );
        assert_eq!(cycle.phase(), Phase::BreakCompleted(BreakKind::Short));
        assert_eq!(cycle.break_error(), None);
        assert_eq!(cycle.pending_suspend(), None);
    }

    #[test]
    fn suspend_return_before_deadline_marks_early_wake_without_resuspending() {
        let config = config();
        let (mut cycle, env) = setup();
        cycle.start(&env, &config, StartOptions::default()).unwrap();
        env.advance(minutes(25));
        assert_eq!(cycle.tick(&env), vec![Event::WorkFinished]);
        env.advance(minutes(1));

        assert!(cycle.suspend_returned(&env));
        assert_eq!(cycle.pending_suspend(), None);
        assert!(cycle.woke_early());
        assert_eq!(cycle.break_error(), None);
        assert_eq!(cycle.phase(), Phase::Break(BreakKind::Short));
        assert_eq!(cycle.remaining(&env), Some(minutes(4)));

        assert!(!cycle.suspend_returned(&env));
        env.advance(minutes(3));
        assert_eq!(cycle.tick(&env), vec![]);
        assert_eq!(cycle.remaining(&env), Some(minutes(1)));

        env.advance(minutes(1));
        assert_eq!(
            cycle.tick(&env),
            vec![Event::BreakFinished(BreakKind::Short)]
        );
        assert_eq!(cycle.phase(), Phase::BreakCompleted(BreakKind::Short));
        assert!(!cycle.woke_early());
    }

    #[test]
    fn suspend_return_after_deadline_finishes_break_automatically() {
        let config = config();
        let (mut cycle, env) = setup();
        cycle.start(&env, &config, StartOptions::default()).unwrap();
        env.advance(minutes(25));
        assert_eq!(cycle.tick(&env), vec![Event::WorkFinished]);
        env.advance(minutes(6));

        assert!(cycle.suspend_returned(&env));
        assert!(!cycle.woke_early());
        assert_eq!(cycle.pending_suspend(), None);
        assert_eq!(
            cycle.tick(&env),
            vec![Event::BreakFinished(BreakKind::Short)]
        );
        assert_eq!(cycle.phase(), Phase::BreakCompleted(BreakKind::Short));
    }

    #[test]
    fn no_suspend_and_cancel_never_leave_pending_suspend() {
        let config = config();
        let (mut cycle, env) = setup();
        cycle
            .start(
                &env,
                &config,
                StartOptions {
                    no_suspend: true,
                    ..Default::default()
                },
            )
            .unwrap();
        env.advance(minutes(25));
        assert_eq!(cycle.tick(&env), vec![Event::WorkFinished]);
        assert_eq!(cycle.pending_suspend(), None);
        assert_eq!(cycle.phase(), Phase::Break(BreakKind::Short));
        assert_eq!(cycle.break_error(), None);
        assert!(!cycle.woke_early());
        assert!(!cycle.suspend_failed("não se aplica"));
        env.advance(minutes(5));
        assert_eq!(
            cycle.tick(&env),
            vec![Event::BreakFinished(BreakKind::Short)]
        );

        cycle.start(&env, &config, StartOptions::default()).unwrap();
        env.advance(minutes(25));
        assert_eq!(cycle.tick(&env), vec![Event::WorkFinished]);
        assert!(cycle.pending_suspend().is_some());
        cycle.cancel().unwrap();
        assert_eq!(cycle.phase(), Phase::Idle);
        assert_eq!(cycle.pending_suspend(), None);
        assert_eq!(cycle.break_error(), None);
    }
}
