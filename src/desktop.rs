//! Rules for DynamicNotch previews. No system-wide notification settings,
//! background polling or persistent foreground history.
use crate::config::General;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Desktop {
    pub app: Option<String>,
    pub app_private: bool,
    pub capture_active: bool,
    pub snoozed_until: Option<Instant>,
}

impl Desktop {
    pub fn update_app(&mut self, app: Option<String>, general: &General) {
        self.app_private =
            app.as_ref().is_some_and(|name| general.private_apps.iter().any(|rule| rule.eq_ignore_ascii_case(name)));
        self.app = app;
    }

    pub fn hidden(&self, general: &General) -> bool {
        self.app_private || general.presentation
    }

    pub fn snooze(&mut self, minutes: u16, now: Instant) {
        self.snoozed_until = (minutes > 0).then(|| now + Duration::from_secs(u64::from(minutes) * 60));
    }

    pub fn quiet(&self, general: &General, hour: u16, now: Instant) -> bool {
        let (start, end) = (general.quiet_start, general.quiet_end);
        let scheduled = if start < end { (start..end).contains(&hour) } else { hour >= start || hour < end };
        (general.quiet_hours && scheduled)
            || self.snoozed_until.is_some_and(|t| t > now)
            || (general.quiet_capture && self.capture_active)
    }

    pub fn permits(&self, general: &General, focus: bool, urgent: bool, hour: u16, now: Instant) -> bool {
        !self.hidden(general) && (urgent || !(focus || self.quiet(general, hour, now)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_respects_both_midnight_and_daytime_bounds() {
        let mut g = General { quiet_hours: true, ..Default::default() };
        let d = Desktop::default();
        let now = Instant::now();
        for hour in 0..24 {
            assert_eq!(d.quiet(&g, hour, now), !(7..22).contains(&hour));
        }
        g.quiet_start = 9;
        g.quiet_end = 11;
        for hour in 0..24 {
            assert_eq!(d.quiet(&g, hour, now), (9..11).contains(&hour));
        }
    }

    #[test]
    fn snooze_is_temporary_and_independent_of_manual_focus() {
        let mut d = Desktop::default();
        let now = Instant::now();
        let g = General::default();
        d.snooze(15, now);
        assert!(!d.permits(&g, false, false, 9, now));
        assert!(d.permits(&g, false, true, 9, now));
        let later = now + Duration::from_secs(900);
        assert!(d.permits(&g, false, false, 9, later));
        assert!(!d.permits(&g, true, false, 9, later));
        d.snooze(60, later);
        d.snooze(0, later);
        assert!(d.permits(&g, false, false, 9, later));
    }

    #[test]
    fn private_apps_use_exact_names_and_preserve_manual_presentation() {
        let mut d = Desktop::default();
        let mut g = General { private_apps: vec!["Slides.exe".into()], ..Default::default() };
        let now = Instant::now();
        d.update_app(Some("SLIDES.EXE".into()), &g);
        assert!(d.hidden(&g));
        assert!(!d.permits(&g, false, true, 10, now));
        d.update_app(Some("OtherSlides.exe".into()), &g);
        assert!(!d.hidden(&g));
        g.presentation = true;
        d.update_app(None, &g);
        assert!(d.hidden(&g));
    }

    #[test]
    fn active_capture_requires_opt_in_and_allows_urgent_alerts() {
        let now = Instant::now();
        let mut d = Desktop { capture_active: true, ..Default::default() };
        let mut g = General::default();
        assert!(d.permits(&g, false, false, 10, now));
        g.quiet_capture = true;
        assert!(!d.permits(&g, false, false, 10, now));
        assert!(d.permits(&g, false, true, 10, now));
        d.capture_active = false;
        assert!(d.permits(&g, false, false, 10, now));
    }
}
