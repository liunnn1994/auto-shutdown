//! Monotonic countdown, owned and cancelled by the UI controller.
use std::time::{Duration, Instant};
#[cfg(not(test))]
pub const COUNTDOWN_TITLE: &str = "自动关机守护 - 关机倒计时警告";
#[cfg(test)]
pub const COUNTDOWN_TITLE: &str = "NSH regression - COUNTDOWN_TITLE";
pub struct Countdown {
    deadline: Instant,
}
impl Countdown {
    pub fn new(seconds: u32, now: Instant) -> Self {
        Self {
            deadline: now + Duration::from_secs(u64::from(seconds)),
        }
    }
    pub fn remaining(&self, now: Instant) -> u32 {
        self.deadline
            .saturating_duration_since(now)
            .as_secs_f64()
            .ceil() as u32
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn countdown_uses_elapsed_time_and_never_underflows() {
        let now = Instant::now();
        let timer = Countdown::new(60, now);
        assert_eq!(timer.remaining(now), 60);
        assert_eq!(timer.remaining(now + Duration::from_millis(1500)), 59);
        assert_eq!(timer.remaining(now + Duration::from_secs(60)), 0);
        assert_eq!(timer.remaining(now + Duration::from_secs(600)), 0);
        assert_eq!(Countdown::new(u32::MAX, now).remaining(now), u32::MAX);
    }
}
