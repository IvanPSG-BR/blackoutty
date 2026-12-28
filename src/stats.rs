use crate::clock::LocalDate;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stats {
    date: LocalDate,
    daily: u64,
    total: u64,
}

impl Stats {
    pub fn new(today: LocalDate) -> Self {
        Self {
            date: today,
            daily: 0,
            total: 0,
        }
    }

    pub(crate) fn from_parts(date: LocalDate, daily: u64, total: u64) -> Self {
        Self { date, daily, total }
    }

    pub fn date(&self) -> LocalDate {
        self.date
    }

    pub fn daily(&self) -> u64 {
        self.daily
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    pub fn daily_for(&self, today: LocalDate) -> u64 {
        if self.date == today { self.daily } else { 0 }
    }

    pub fn roll_to(&mut self, today: LocalDate) {
        if self.date != today {
            self.date = today;
            self.daily = 0;
        }
    }

    pub fn record(&mut self, today: LocalDate) {
        self.roll_to(today);
        self.daily = self.daily.saturating_add(1);
        self.total = self.total.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_daily_and_total_and_rolls_date() {
        let day_one = LocalDate::new(2026, 12, 28);
        let day_two = LocalDate::new(2026, 12, 29);
        let mut stats = Stats::new(day_one);
        assert_eq!(stats.daily_for(day_one), 0);
        assert_eq!(stats.total(), 0);

        stats.record(day_one);
        stats.record(day_one);
        assert_eq!(stats.date(), day_one);
        assert_eq!(stats.daily(), 2);
        assert_eq!(stats.total(), 2);
        assert_eq!(stats.daily_for(day_one), 2);

        assert_eq!(stats.daily_for(day_two), 0);
        stats.record(day_two);
        assert_eq!(stats.date(), day_two);
        assert_eq!(stats.daily(), 1);
        assert_eq!(stats.total(), 3);
        assert_eq!(stats.daily_for(day_one), 0);
    }

    #[test]
    fn record_rolls_over_without_explicit_roll() {
        let day_one = LocalDate::new(2026, 12, 28);
        let day_two = LocalDate::new(2027, 1, 1);
        let mut stats = Stats::new(day_one);
        stats.record(day_one);
        stats.record(day_two);
        assert_eq!(stats.date(), day_two);
        assert_eq!(stats.daily(), 1);
        assert_eq!(stats.total(), 2);
    }
}
