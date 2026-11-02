use std::time::{Duration, Instant};

pub(crate) const PHASE: Duration = Duration::from_millis(500);
pub(crate) const IDLE_STOP: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub(crate) struct Blink {
    visible: bool,
    next: Option<Instant>,
    last_input: Instant,
}

impl Blink {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            visible: true,
            next: Some(now + PHASE),
            last_input: now,
        }
    }

    pub(crate) const fn visible(&self) -> bool {
        self.visible
    }

    pub(crate) const fn next_deadline(&self) -> Option<Instant> {
        self.next
    }

    pub(crate) fn on_input(&mut self, now: Instant) {
        self.visible = true;
        self.next = Some(now + PHASE);
        self.last_input = now;
    }

    /// Returns whether the phase changed.
    pub(crate) fn on_time(&mut self, now: Instant) -> bool {
        match self.next {
            Some(deadline) if now >= deadline => {}
            _ => return false,
        }
        let was_visible = self.visible;
        if now.duration_since(self.last_input) >= IDLE_STOP {
            self.visible = true;
            self.next = None;
        } else {
            self.visible = !self.visible;
            self.next = Some(now + PHASE);
        }
        self.visible != was_visible
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn starts_visible_with_a_deadline() {
        let start = Instant::now();
        let blink = Blink::new(start);
        assert!(blink.visible());
        assert_eq!(blink.next_deadline(), Some(start + PHASE));
    }

    #[test]
    fn nothing_changes_before_the_deadline() {
        let start = Instant::now();
        let mut blink = Blink::new(start);
        assert!(!blink.on_time(start + ms(499)));
        assert!(blink.visible());
        assert_eq!(blink.next_deadline(), Some(start + PHASE));
    }

    #[test]
    fn phase_flips_at_each_deadline() {
        let start = Instant::now();
        let mut blink = Blink::new(start);
        assert!(blink.on_time(start + ms(500)));
        assert!(!blink.visible());
        assert_eq!(blink.next_deadline(), Some(start + ms(1000)));
        assert!(blink.on_time(start + ms(1000)));
        assert!(blink.visible());
        assert_eq!(blink.next_deadline(), Some(start + ms(1500)));
    }

    #[test]
    fn stops_visible_after_idle_timeout() {
        let start = Instant::now();
        let mut blink = Blink::new(start);
        let mut at = start + PHASE;
        while let Some(deadline) = blink.next_deadline() {
            assert!(deadline < start + IDLE_STOP + PHASE, "never stopped");
            at = deadline;
            blink.on_time(at);
        }
        assert!(at >= start + IDLE_STOP);
        assert!(blink.visible());
        assert!(!blink.on_time(at + ms(5000)));
        assert_eq!(blink.next_deadline(), None);
    }

    #[test]
    fn stop_from_hidden_reports_a_change() {
        let start = Instant::now();
        let mut blink = Blink::new(start);
        blink.on_time(start + ms(9_600));
        assert!(!blink.visible());
        assert!(blink.on_time(start + ms(10_100)));
        assert!(blink.visible());
        assert_eq!(blink.next_deadline(), None);
    }

    #[test]
    fn stop_from_visible_reports_no_change() {
        let start = Instant::now();
        let mut blink = Blink::new(start);
        assert!(!blink.on_time(start + IDLE_STOP));
        assert!(blink.visible());
        assert_eq!(blink.next_deadline(), None);
    }

    #[test]
    fn input_restarts_visible_with_fresh_deadline() {
        let start = Instant::now();
        let mut blink = Blink::new(start);
        blink.on_time(start + ms(500));
        assert!(!blink.visible());
        blink.on_input(start + ms(700));
        assert!(blink.visible());
        assert_eq!(blink.next_deadline(), Some(start + ms(1200)));
    }

    #[test]
    fn input_after_stop_restarts_the_blink() {
        let start = Instant::now();
        let mut blink = Blink::new(start);
        blink.on_time(start + IDLE_STOP);
        assert_eq!(blink.next_deadline(), None);
        let later = start + ms(60_000);
        blink.on_input(later);
        assert_eq!(blink.next_deadline(), Some(later + PHASE));
        assert!(blink.on_time(later + PHASE));
        assert!(!blink.visible());
    }

    #[test]
    fn long_sleep_gives_one_flip_and_a_future_deadline() {
        let start = Instant::now();
        let mut blink = Blink::new(start);
        let late = start + ms(3_250);
        assert!(blink.on_time(late));
        assert!(!blink.visible());
        assert_eq!(blink.next_deadline(), Some(late + PHASE));
        assert!(!blink.on_time(late));
    }
}
