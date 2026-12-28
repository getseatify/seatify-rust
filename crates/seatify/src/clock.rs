use std::time::Duration;

use time::OffsetDateTime;

use crate::system::read_uptime;

pub(crate) trait Clock: Send + Sync {
    fn now(&self) -> OffsetDateTime;

    // The uptime also counts while the device sleeps, and a change of the clock of the device does not move it.
    fn uptime(&self) -> Duration;
}

pub(crate) struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    fn uptime(&self) -> Duration {
        read_uptime()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_uptime_moves_forward() {
        let before = SystemClock.uptime();
        std::thread::sleep(Duration::from_millis(50));
        let passed = SystemClock.uptime() - before;

        assert!(
            (Duration::from_millis(30)..Duration::from_secs(10)).contains(&passed),
            "{passed:?}"
        );
    }
}
