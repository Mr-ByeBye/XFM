use super::*;
use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone, Timelike};
use std::time::Duration;
use xfm_core::{ThemeCycle, ThemeSchedule};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Daylight {
    Hours(u16, u16),
    PolarDay,
    PolarNight,
}

impl Daylight {
    fn appearance(&self, minute: u16) -> Appearance {
        let light = match *self {
            Self::Hours(start, end) if start < end => (start..end).contains(&minute),
            Self::Hours(start, end) => minute >= start || minute < end,
            Self::PolarDay => true,
            Self::PolarNight => false,
        };
        if light {
            Appearance::Light
        } else {
            Appearance::Dark
        }
    }
}

// NOAA Solar Calculation Details, 取当地正午的均时差和太阳赤纬近似值
// https://gml.noaa.gov/grad/solcalc/solareqns.PDF
fn solar(date: NaiveDate, offset: i32, [lat, lon]: [i16; 2]) -> Option<Daylight> {
    if !(-900..=900).contains(&lat) || !(-1800..=1800).contains(&lon) {
        return None;
    }
    let gamma = std::f64::consts::TAU * f64::from(date.ordinal0())
        / if date.leap_year() { 366. } else { 365. };
    let (s, c) = gamma.sin_cos();
    let (s2, c2) = (2. * gamma).sin_cos();
    let (s3, c3) = (3. * gamma).sin_cos();
    let correction =
        229.18 * (0.000075 + 0.001868 * c - 0.032077 * s - 0.014615 * c2 - 0.040849 * s2);
    let decl = 0.006918 - 0.399912 * c + 0.070257 * s - 0.006758 * c2 + 0.000907 * s2
        - 0.002697 * c3
        + 0.00148 * s3;
    let latitude = (f64::from(lat) / 10.).to_radians();
    let cosine = (90.833_f64.to_radians().cos() - latitude.sin() * decl.sin())
        / (latitude.cos() * decl.cos());
    if cosine <= -1. {
        return Some(Daylight::PolarDay);
    }
    if cosine >= 1. {
        return Some(Daylight::PolarNight);
    }
    let noon = 720. - 0.4 * f64::from(lon) - correction + f64::from(offset) / 60.;
    let half = 4. * cosine.acos().to_degrees();
    let minute = |value: f64| value.round().rem_euclid(1440.) as u16;
    let (rise, set) = (minute(noon - half), minute(noon + half));
    Some(if rise != set {
        Daylight::Hours(rise, set)
    } else if half > 360. {
        Daylight::PolarDay
    } else {
        Daylight::PolarNight
    })
}

fn zone(plan: ThemeSchedule, now: &DateTime<Local>) -> chrono::FixedOffset {
    plan.utc_minutes
        .filter(|v| (-720..=840).contains(v))
        .and_then(|v| chrono::FixedOffset::east_opt(i32::from(v) * 60))
        .unwrap_or(*now.offset())
}

pub(crate) fn daylight(plan: ThemeSchedule, now: &DateTime<Local>) -> Option<Daylight> {
    let now = now.with_timezone(&zone(plan, now));
    match plan.mode {
        ThemeCycle::Manual => None,
        ThemeCycle::Clock if plan.light < 1440 && plan.dark < 1440 && plan.light != plan.dark => {
            Some(Daylight::Hours(plan.light, plan.dark))
        }
        ThemeCycle::Clock => None,
        ThemeCycle::Solar => solar(
            now.date_naive(),
            now.offset().local_minus_utc(),
            plan.location?,
        ),
    }
}

fn next_wake(hours: &Daylight, now: &DateTime<chrono::FixedOffset>, system: bool) -> Duration {
    let minute = now.hour() * 60 + now.minute();
    let target = match *hours {
        Daylight::Hours(start, end) => [start, end]
            .map(u32::from)
            .into_iter()
            .filter(|t| *t > minute)
            .min()
            .unwrap_or(1440),
        _ => 1440,
    };
    // 只等到下一个边界或午夜. 若期间 UTC 偏移变化, 先在夏令时切换点重算
    let mut high = i64::from(target * 60 - now.num_seconds_from_midnight());
    let mut low = 0;
    let offset_changes = |seconds| {
        Local
            .timestamp_opt(now.timestamp() + seconds, 0)
            .single()
            .is_some_and(|then| then.offset() != now.offset())
    };
    if system && offset_changes(high) {
        while high - low > 1 {
            let mid = (high + low) / 2;
            if offset_changes(mid) {
                high = mid;
            } else {
                low = mid;
            }
        }
    }
    Duration::from_secs(high as u64)
        .saturating_sub(Duration::from_nanos(u64::from(now.nanosecond())))
        .max(Duration::from_millis(10))
}

pub(super) fn resolve(plan: ThemeSchedule, manual: Appearance) -> (Appearance, Option<Duration>) {
    if plan.mode == ThemeCycle::Manual {
        return (manual, None);
    }
    let now = Local::now();
    let Some(hours) = daylight(plan, &now) else {
        return (manual, None);
    };
    let now = now.with_timezone(&zone(plan, &now));
    (
        hours.appearance((now.hour() * 60 + now.minute()) as u16),
        Some(next_wake(&hours, &now, plan.utc_minutes.is_none())),
    )
}

impl Workspace {
    pub(super) fn arm_theme(
        &mut self,
        delay: Option<Duration>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.theme_timer = delay.map(|delay| {
            cx.spawn_in(window, async move |weak, cx| {
                gpui::Timer::after(delay).await;
                let _ = weak.update_in(cx, |this, window, cx| this.sync_theme(window, cx));
            })
        });
    }

    pub(crate) fn sync_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (next, delay) = resolve(self.desktop.view.theme_schedule, self.appearance);
        self.arm_theme(delay, window, cx);
        if self.effective_theme != next || next == Appearance::System {
            self.effective_theme = next;
            #[cfg(target_os = "macos")]
            self.browser.platform.mac_appearance(match next {
                Appearance::System => None,
                Appearance::Light => Some(false),
                Appearance::Dark => Some(true),
            });
            next.apply(window, cx);
            self.palette = Palette::new(gpui_component::Theme::global(cx).is_dark());
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_offset_changes_the_local_day_and_clock() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-29T00:12:00+08:00")
            .expect("date")
            .with_timezone(&Local);
        let plan = ThemeSchedule {
            utc_minutes: Some(-210),
            ..Default::default()
        };
        let local = now.with_timezone(&zone(plan, &now));
        assert_eq!((local.day(), local.hour(), local.minute()), (28, 12, 42));
        assert_eq!(
            next_wake(&Daylight::Hours(420, 780), &local, false),
            Duration::from_secs(18 * 60)
        );
    }

    #[test]
    fn clock_wraps_and_switches_at_the_exact_minute() {
        let hours = Daylight::Hours(420, 1140);
        assert_eq!(hours.appearance(419), Appearance::Dark);
        assert_eq!(hours.appearance(420), Appearance::Light);
        assert_eq!(hours.appearance(1139), Appearance::Light);
        assert_eq!(hours.appearance(1140), Appearance::Dark);
        let overnight = Daylight::Hours(1140, 420);
        assert_eq!(overnight.appearance(0), Appearance::Light);
        assert_eq!(overnight.appearance(420), Appearance::Dark);
        assert_eq!(overnight.appearance(1140), Appearance::Light);
    }

    #[test]
    fn manual_and_incomplete_plans_do_not_wake() {
        for plan in [
            ThemeSchedule::default(),
            ThemeSchedule {
                mode: ThemeCycle::Clock,
                dark: 420,
                ..Default::default()
            },
            ThemeSchedule {
                mode: ThemeCycle::Clock,
                dark: 1440,
                ..Default::default()
            },
            ThemeSchedule {
                mode: ThemeCycle::Solar,
                ..Default::default()
            },
        ] {
            assert_eq!(resolve(plan, Appearance::Light), (Appearance::Light, None));
        }
    }

    #[test]
    fn solar_uses_local_offset_and_handles_polar_days() {
        let date = NaiveDate::from_ymd_opt(2026, 6, 21).expect("valid date");
        let Some(Daylight::Hours(rise, set)) = solar(date, 8 * 3600, [307, 1041]) else {
            panic!("daylight")
        };
        assert!((350..=370).contains(&rise) && (1200..=1230).contains(&set));
        assert_eq!(
            solar(date, 7 * 3600, [307, 1041]),
            Some(Daylight::Hours(rise - 60, set - 60))
        );
        assert_eq!(solar(date, 0, [890, 0]), Some(Daylight::PolarDay));
        assert_eq!(solar(date, 0, [-890, 0]), Some(Daylight::PolarNight));
        assert_eq!(solar(date, 0, [901, 0]), None);
    }
}
