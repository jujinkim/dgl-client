//! Cross-platform wake detection: wall time advances during sleep on both macOS and Windows.
use std::time::{Duration, SystemTime};
const CHECK_AFTER: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct ResumeDetector {
    previous: Option<(bool, SystemTime)>,
    inactive_since: Option<SystemTime>,
    pub check_transport: bool,
}
impl ResumeDetector {
    pub fn update(&mut self, foreground: bool, now: SystemTime) -> bool {
        let previous = self.previous.replace((foreground, now));
        let elapsed = |at| now.duration_since(at).is_ok_and(|gap| gap >= CHECK_AFTER);
        let woke = previous.is_some_and(|(_, at)| elapsed(at));
        let activated = foreground && previous.is_some_and(|(active, _)| !active);
        // Quick app switches are still focus changes. A transport check would
        // invalidate even the keys just accepted by this healthy connection.
        self.check_transport = woke || (activated && self.inactive_since.is_some_and(elapsed));
        if foreground {
            self.inactive_since = None;
        } else if self.inactive_since.is_none() || woke {
            self.inactive_since = Some(now);
        }
        activated || woke
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn foreground_and_sleep_resume_once_without_initial_or_repeated_checks() {
        let mut detector = ResumeDetector::default();
        let now = SystemTime::UNIX_EPOCH;
        assert!(!detector.update(true, now));
        assert!(!detector.update(false, now));
        assert!(detector.update(true, now));
        assert!(!detector.check_transport);
        assert!(!detector.update(true, now + Duration::from_millis(16)));
        let wake = now + Duration::from_secs(60);
        assert!(detector.update(true, wake));
        assert!(detector.check_transport);
        assert!(!detector.update(true, wake));
        assert!(!detector.check_transport);
        assert!(
            !detector.update(true, now),
            "clock moving backwards is not a wake"
        );
    }
    #[test]
    fn background_time_includes_ticks_but_a_sleep_check_is_not_repeated() {
        let mut detector = ResumeDetector::default();
        let at = |n| SystemTime::UNIX_EPOCH + Duration::from_secs(n);
        for n in 0..3 {
            assert!(!detector.update(false, at(n)));
        }
        assert!(detector.update(true, at(3)));
        assert!(detector.check_transport);
        assert!(!detector.update(false, at(4)));
        assert!(detector.update(false, at(60)));
        assert!(detector.check_transport);
        assert!(detector.update(true, at(61)));
        assert!(!detector.check_transport);
    }
}
