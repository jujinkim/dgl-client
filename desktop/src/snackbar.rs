//! One replaceable snackbar. Expiry and the gauge share the same monotonic clock.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SnackbarDuration {
    Short,
    #[default]
    Normal,
    Long,
    // Indefinite and Millis are the documented duration API shared with Kotlin
    // (docs/DEVELOPMENT.md); no production message needs them yet.
    #[cfg_attr(not(test), expect(dead_code, reason = "documented API, test-only use"))]
    Indefinite,
    /// Zero expires immediately; indefinite display always uses the explicit preset.
    #[cfg_attr(not(test), expect(dead_code, reason = "documented API, test-only use"))]
    Millis(u64),
}

impl SnackbarDuration {
    pub fn timeout(self) -> Option<Duration> {
        Some(Duration::from_millis(match self {
            Self::Short => 3_000,
            Self::Normal => 5_000,
            Self::Long => 10_000,
            Self::Indefinite => return None,
            Self::Millis(ms) => ms,
        }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Caution,
    Warning,
}

impl Severity {
    pub fn for_input(error: dgl_core::Error) -> Self {
        use dgl_core::Error::*;
        match error {
            Cancelled | StaleGeneration | NotReady | InvalidArgument | QueueFull => Self::Caution,
            _ => Self::Warning,
        }
    }
    pub fn label(self) -> &'static str {
        dgl_core::i18n::t(match self {
            Self::Caution => "notification.caution",
            Self::Warning => "notification.warning",
        })
    }
}

#[derive(Clone, Debug)]
pub struct GeneralNotice {
    pub id: u64,
    pub at: u64,
    pub message: String,
    pub severity: Severity,
}

#[derive(Clone, Debug)]
pub struct SnackbarRequest {
    pub message: String,
    pub duration: SnackbarDuration,
    pub severity: Severity,
}

impl SnackbarRequest {
    pub fn input_error(error: dgl_core::Error) -> Self {
        use dgl_core::Error::*;
        use dgl_core::i18n::t;
        let message = match error {
            NotReady => t("input.rejected_recovering").into(),
            StaleGeneration => t("input.cancelled_target_changed").into(),
            Cancelled | Closed => t("input.rejected_cancelled_or_closed").into(),
            QueueFull => t("input.rejected_queue_full").into(),
            Network => t("connection.closed_before_send_confirmed").into(),
            _ => dgl_core::tr!("terminal.send_failed", error),
        };
        Self::new(message, SnackbarDuration::Short).with_severity(Severity::for_input(error))
    }
    pub fn new(message: impl Into<String>, duration: SnackbarDuration) -> Self {
        Self {
            severity: Severity::Warning,
            message: message.into(),
            duration,
        }
    }
    pub fn with_severity(mut self, severity: Severity) -> Self {
        self.severity = severity;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Recovery {
    Network,
    Input,
}

impl Recovery {
    pub fn finished(self, state: &dgl_core::connection::State) -> bool {
        use dgl_core::connection::Phase;
        match self {
            Self::Input => state.accepts_input() || state.phase == Phase::Closed,
            Self::Network => {
                matches!(
                    state.phase,
                    Phase::Ready
                        | Phase::Shell
                        | Phase::Selecting
                        | Phase::MissingSession
                        | Phase::TrustRequired
                        | Phase::Closed
                ) || (state.phase == Phase::Failed && !state.network_notice())
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Snackbar {
    pub id: u64,
    pub request: SnackbarRequest,
    pub started_at: Instant,
    pub pending: Option<(super::TabId, Recovery)>,
    pub resolved: bool,
}

/// Every gauge step repaints the whole window, terminals included, so it moves in
/// steps of this length rather than every frame.
const GAUGE_STEP: Duration = Duration::from_millis(100);

impl Snackbar {
    fn step(&self, now: Instant) -> u128 {
        now.saturating_duration_since(self.started_at).as_millis() / GAUGE_STEP.as_millis()
    }
    /// The gauge as drawn: the remaining fraction at the start of the current step.
    pub fn gauge_fraction(&self, now: Instant) -> Option<f32> {
        let step = GAUGE_STEP * self.step(now) as u32;
        self.remaining_fraction(self.started_at + step)
    }
    pub fn remaining_fraction(&self, now: Instant) -> Option<f32> {
        if self.pending.is_some() {
            return None;
        }
        self.request.duration.timeout().map(|timeout| {
            if timeout.is_zero() {
                0.
            } else {
                (timeout
                    .saturating_sub(now.saturating_duration_since(self.started_at))
                    .as_secs_f64()
                    / timeout.as_secs_f64()) as f32
            }
        })
    }
}

#[derive(Default)]
pub struct SnackbarState {
    pub current: Option<Snackbar>,
    next_id: u64,
    pub recent: VecDeque<GeneralNotice>,
    read_through: u64,
    /// The gauge step last reported by `tick`.
    drawn: Option<u128>,
}

impl SnackbarState {
    pub fn show_snackbar(&mut self, message: impl Into<String>) {
        self.show_snackbar_with_duration(message, SnackbarDuration::default());
    }

    pub fn caution(&mut self, message: impl Into<String>, duration: SnackbarDuration) {
        self.show(
            SnackbarRequest::new(message, duration).with_severity(Severity::Caution),
            None,
        );
    }

    pub fn show_snackbar_with_duration(
        &mut self,
        message: impl Into<String>,
        duration: SnackbarDuration,
    ) {
        self.show(SnackbarRequest::new(message, duration), None);
    }

    pub fn show(&mut self, request: SnackbarRequest, pending: Option<(super::TabId, Recovery)>) {
        self.show_at(request, Instant::now(), pending);
    }

    pub fn resolve(&mut self, now: Instant) {
        if let Some(current) = &mut self.current
            && current.pending.take().is_some()
        {
            current.resolved = true;
            current.started_at = now;
            self.drawn = None;
        }
    }

    fn show_at(
        &mut self,
        request: SnackbarRequest,
        now: Instant,
        pending: Option<(super::TabId, Recovery)>,
    ) {
        self.next_id += 1;
        self.drawn = None;
        self.recent.push_front(GeneralNotice {
            id: self.next_id,
            at: dgl_core::agent::now_ms(),
            message: request.message.clone(),
            severity: request.severity,
        });
        self.recent.truncate(100);
        self.current = Some(Snackbar {
            pending,
            resolved: false,
            id: self.next_id,
            request,
            started_at: now,
        });
    }

    #[cfg(test)]
    pub fn is_some(&self) -> bool {
        self.current.is_some()
    }
    #[cfg(test)]
    pub fn is_none(&self) -> bool {
        self.current.is_none()
    }
    /// A timed snackbar whose gauge and expiry advance with the main loop.
    pub fn is_timed(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|c| c.pending.is_none() && c.request.duration.timeout().is_some())
    }

    /// A persistent connection banner must leave other tabs' controls available.
    /// One-shot action feedback retains the existing shortcut and drag guards.
    pub fn showing_action_feedback(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|n| n.pending.is_none() && !n.resolved)
    }

    pub fn mark_read(&mut self) {
        self.read_through = self.next_id;
    }

    pub fn unread_count(&self) -> usize {
        self.recent
            .iter()
            .take_while(|n| n.id > self.read_through)
            .count()
    }

    pub fn dismiss(&mut self, id: u64) {
        if self
            .current
            .as_ref()
            .is_some_and(|message| message.id == id)
        {
            self.current = None;
        }
    }

    /// True when a timed gauge moved to a new step, or on the frame that removes it.
    pub fn tick(&mut self, now: Instant) -> bool {
        let Some(current) = &self.current else {
            return false;
        };
        let Some(remaining) = current.remaining_fraction(now) else {
            return false;
        };
        if remaining <= 0. {
            self.current = None;
            return true;
        }
        let step = Some(current.step(now));
        step != std::mem::replace(&mut self.drawn, step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_starts_a_new_timeout_and_keeps_one_history_entry() {
        let now = Instant::now();
        let mut state = SnackbarState::default();
        state.show_at(
            SnackbarRequest::new("network", SnackbarDuration::Short),
            now,
            Some((7, Recovery::Network)),
        );
        let later = now + Duration::from_secs(60);
        assert!(!state.tick(later));
        assert!(!state.is_timed());
        state.resolve(later);
        assert!(state.current.as_ref().unwrap().resolved);
        assert!(state.is_timed());
        assert_eq!(
            state.current.as_ref().unwrap().gauge_fraction(later),
            Some(1.)
        );
        assert!(state.tick(later + Duration::from_secs(3)));
        assert!(state.is_none());
        assert_eq!(state.recent.len(), 1);
        assert_eq!(state.unread_count(), 1);
        state.mark_read();
        for _ in 0..101 {
            state.caution("cancelled", SnackbarDuration::Short);
        }
        assert_eq!(state.recent.len(), 100);
        assert_eq!(state.unread_count(), 100);
        assert_eq!(state.recent[0].severity, Severity::Caution);
    }

    #[test]
    fn presets_custom_and_default_expire_at_their_exact_boundary() {
        let now = Instant::now();
        let mut state = SnackbarState::default();
        state.show_snackbar("default");
        assert_eq!(
            state.current.as_ref().unwrap().request.duration,
            SnackbarDuration::Normal
        );
        for (duration, ms) in [
            (SnackbarDuration::Short, 3_000),
            (SnackbarDuration::Normal, 5_000),
            (SnackbarDuration::Long, 10_000),
            (SnackbarDuration::Millis(1_234), 1_234),
        ] {
            state.show_at(SnackbarRequest::new("timed", duration), now, None);
            let message = state.current.as_ref().unwrap();
            assert_eq!(message.remaining_fraction(now), Some(1.));
            assert_eq!(
                message.remaining_fraction(now + Duration::from_millis(ms / 2)),
                Some(0.5)
            );
            assert!(state.tick(now + Duration::from_millis(ms - 1)));
            assert!(state.is_some());
            assert!(state.tick(now + Duration::from_millis(ms)));
            assert!(state.is_none());
        }
        state.show_at(
            SnackbarRequest::new("zero", SnackbarDuration::Millis(0)),
            now,
            None,
        );
        assert!(state.tick(now));
        assert!(state.is_none());
    }

    #[test]
    fn gauge_repaints_once_per_step_not_every_frame() {
        let now = Instant::now();
        let mut state = SnackbarState::default();
        state.show_at(
            SnackbarRequest::new("timed", SnackbarDuration::Normal),
            now,
            None,
        );
        let frames = (0..5_000)
            .step_by(16)
            .map(|ms| now + Duration::from_millis(ms));
        let repaints = frames.filter(|at| state.tick(*at)).count();
        assert_eq!(repaints, 50, "one per 100 ms step over 5 s at 60 Hz");
        let message = state.current.as_ref().unwrap();
        assert_eq!(
            message.gauge_fraction(now + Duration::from_millis(2_599)),
            Some(0.5)
        );
        assert!(state.tick(now + Duration::from_secs(5)));
        assert!(state.is_none());
    }

    #[test]
    fn replacement_restarts_same_text_and_stale_dismiss_cannot_remove_it() {
        let now = Instant::now();
        let mut state = SnackbarState::default();
        state.show_at(
            SnackbarRequest::new("same", SnackbarDuration::Normal),
            now,
            None,
        );
        let old = state.current.as_ref().unwrap().id;
        let later = now + Duration::from_secs(4);
        state.show_at(
            SnackbarRequest::new("same", SnackbarDuration::Normal),
            later,
            None,
        );
        state.dismiss(old);
        assert!(state.tick(now + Duration::from_secs(5)));
        assert_eq!(
            state.current.as_ref().unwrap().remaining_fraction(later),
            Some(1.)
        );
        state.dismiss(state.current.as_ref().unwrap().id);
        assert!(state.is_none());
    }

    #[test]
    fn indefinite_has_no_gauge_or_expiry_and_can_be_replaced_or_closed() {
        let now = Instant::now();
        let mut state = SnackbarState::default();
        state.show_at(
            SnackbarRequest::new("permanent", SnackbarDuration::Indefinite),
            now,
            None,
        );
        assert_eq!(
            state.current.as_ref().unwrap().remaining_fraction(now),
            None
        );
        assert!(!state.tick(now + Duration::from_secs(1_000_000)));
        assert!(state.is_some());
        state.show_snackbar("replacement");
        state.dismiss(state.current.as_ref().unwrap().id);
        assert!(state.is_none());
    }
}
