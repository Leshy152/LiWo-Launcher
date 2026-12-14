use crate::settings::{Garland, Lights, Snow};
use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Stroke, Vec2};
use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

pub fn winter_year(date: NaiveDate) -> Option<i32> {
    match date.month() {
        12 => Some(date.year() + 1),
        1 | 2 => Some(date.year()),
        _ => None,
    }
}

pub fn winter_finished(
    rendered_year: &mut Option<i32>,
    date: NaiveDate,
    active_year: Option<i32>,
) -> bool {
    let previous = std::mem::replace(rendered_year, active_year);
    winter_year(date).is_none()
        && previous
            .and_then(|year| NaiveDate::from_ymd_opt(year, 3, 1))
            .is_some_and(|end| date >= end)
}
pub fn countdown<T: TimeZone>(now: DateTime<T>) -> Option<u64> {
    if now.month() != 12 {
        return None;
    }
    let midnight = now
        .timezone()
        .with_ymd_and_hms(now.year() + 1, 1, 1, 0, 0, 0)
        .earliest()?;
    Some(((midnight - now).num_milliseconds().max(0) as u64 + 999) / 1000)
}
pub fn can_celebrate(month: u32, day: u32, year: i32, seen: i64) -> bool {
    month == 1 && day == 1 && i64::from(year) > seen
}
pub fn show(
    ctx: &egui::Context,
    started: Instant,
    salute: Option<Instant>,
    snow: &Snow,
    garland: &Garland,
    now: DateTime<Local>,
    nav: Rect,
    glow: egui::TextureId,
    show_cube: bool,
) {
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("season"));
    let painter = ctx.layer_painter(layer);
    let screen = ctx.screen_rect();
    let time = started.elapsed().as_secs_f32();
    if snow.enabled && screen.is_positive() {
        let count = (0.92 * snow.intensity * (screen.width() / 1160.).clamp(0.7, 1.6))
            .clamp(0., 235.) as usize;
        let speed = snow.speed / 100.;
        let clock = time * speed;
        static FLAKES: OnceLock<[[f32; 5]; 235]> = OnceLock::new();
        let flakes = FLAKES.get_or_init(|| {
            std::array::from_fn(|i| {
                std::array::from_fn(|channel| {
                    let value = sample((i * 5 + channel) as u32);
                    if channel == 1 {
                        value.powf(1.6)
                    } else {
                        value
                    }
                })
            })
        });
        for &[start_y, depth, start_x, drift, phase] in &flakes[..count] {
            let margin = 16.;
            let x = (start_x * screen.width()
                + clock * (1.7 + depth * 4.5)
                + (clock * (0.51 + drift * 0.62) + phase * 11.).sin() * (5. + 10. * depth))
                .rem_euclid(screen.width() + margin);
            let y = (start_y * screen.height() + clock * (12. + depth * 29.))
                .rem_euclid(screen.height() + margin);
            let position = screen.min + Vec2::new(x - 8., y - 8.);
            let rgb = [183, 207, 225];
            let alpha = 41. + depth * 104.;
            let radius = 0.65 + depth * 1.65;
            if depth > 0.67 {
                painter.circle_filled(
                    position,
                    radius + 0.9,
                    Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], (alpha * 0.24) as u8),
                );
            }
            painter.circle_filled(
                position,
                radius,
                Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], alpha as u8),
            );
        }
    }
    if garland.enabled && nav.width() > 0. {
        let left = nav.left() + nav.width() * 0.335;
        let width = nav.right() - left - nav.width() * 0.04;
        let count = (width * garland.intensity / 3280.0).clamp(3., 75.) as usize;
        let wire = |t: f32| {
            Pos2::new(
                left + width * t,
                nav.bottom() - 18. + 6.5 * (std::f32::consts::PI * t).sin(),
            )
        };
        painter.add(egui::Shape::line(
            (0..=50).map(|i| wire(i as f32 / 50.)).collect(),
            Stroke::new(0.9_f32, Color32::from_rgb(54, 76, 96)),
        ));
        let phase = time * garland.speed / 48.;
        for i in 0..count {
            let t = (i + 1) as f32 / (count + 1) as f32;
            let socket = wire(t);
            let point = socket + Vec2::new(0., 4.8);
            let rgb = [
                [246, 182, 94],
                [84, 231, 184],
                [98, 178, 249],
                [192, 126, 236],
                [237, 109, 153],
                [149, 220, 104],
            ][i % 6];
            let animation = lamp_power(garland.mode, phase, i);
            let power = (garland.brightness / 100. * animation).clamp(0.04, 1.);
            painter.line_segment(
                [socket, point],
                Stroke::new(0.85_f32, Color32::from_rgb(78, 96, 114)),
            );
            let tint =
                Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], (145. * power) as u8);
            crate::art::glow(&painter, glow, point, Vec2::splat(7.), tint);
            painter.circle_filled(
                point,
                1.6,
                Color32::from_rgb(rgb[0], rgb[1], rgb[2]).gamma_multiply(power),
            );
            painter.circle_filled(
                point - Vec2::new(0.4, 0.5),
                0.55,
                Color32::WHITE.gamma_multiply(power * 0.78),
            );
        }
    }
    let active = salute
        .map(|start| start.elapsed().as_secs_f32())
        .filter(|&s| s < 10.);
    let final_seconds = countdown(now).filter(|s| (1..=3).contains(s));
    if let Some(elapsed) = active {
        painter.rect_filled(screen, 0.0, Color32::from_black_alpha(90));
        for burst in 0..13 {
            let phase = (elapsed - burst as f32 * 0.61).rem_euclid(2.8);
            if elapsed < burst as f32 * 0.38 || phase > 1.5 {
                continue;
            }
            let x = screen.left() + screen.width() * (0.1 + (burst * 23 % 81) as f32 / 100.);
            let y = screen.top() + screen.height() * (0.12 + (burst * 17 % 69) as f32 / 100.);
            let alpha = (1.0 - phase / 1.5) * 255.0;
            let radius = phase.sqrt() * (46 + burst % 7 * 9) as f32;
            for i in 0..30 {
                let angle = i as f32 * std::f32::consts::TAU / 30.0 + burst as f32;
                let direction = Vec2::angled(angle);
                let point = Pos2::new(x, y + phase * phase * 18.0)
                    + direction * radius * (0.72 + ((i * 7) % 11) as f32 * 0.05);
                let base = [
                    Color32::LIGHT_RED,
                    Color32::LIGHT_GREEN,
                    Color32::GOLD,
                    Color32::LIGHT_BLUE,
                    Color32::WHITE,
                ][burst % 5];
                let color =
                    Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), alpha as u8);
                painter.line_segment([point - direction * 8.0, point], Stroke::new(2_f32, color));
            }
        }
        painter.text(
            screen.center(),
            Align2::CENTER_CENTER,
            "С Новым годом!",
            FontId::proportional(62.0),
            Color32::WHITE,
        );
    } else if let Some(seconds) = final_seconds {
        painter.rect_filled(screen, 0.0, Color32::from_black_alpha(145));
        let card = Rect::from_center_size(screen.center(), Vec2::new(360.0, 220.0));
        painter.rect_filled(card, 16.0, Color32::from_rgb(16, 28, 47));
        painter.rect_stroke(
            card,
            16.0,
            Stroke::new(1_f32, Color32::from_rgb(53, 79, 105)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            Pos2::new(card.center().x, card.top() + 33.0),
            Align2::CENTER_CENTER,
            "До Нового года",
            FontId::proportional(25.0),
            Color32::WHITE,
        );
        painter.text(
            card.center() + Vec2::new(0.0, 22.0),
            Align2::CENTER_CENTER,
            seconds,
            FontId::proportional(110.0),
            Color32::from_rgb(255, 64, 70),
        );
    }
    let moving = snow.enabled || (garland.enabled && garland.mode != Lights::Steady) || show_cube;
    if moving || active.is_some() || final_seconds.is_some() {
        let focused = ctx.input(|input| input.viewport().focused != Some(false));
        let frame_ms = if focused || active.is_some() { 33 } else { 100 };
        ctx.request_repaint_after(Duration::from_millis(frame_ms));
    }
}

fn lamp_power(mode: Lights, phase: f32, index: usize) -> f32 {
    let i = index as f32;
    let pulse = |amount: f32| 0.5 + 0.5 * amount.cos();
    let alternating = || {
        let cycle = (phase / 1.6 + (index % 2) as f32).rem_euclid(2.);
        let blend = ((cycle.fract() - 0.8) / 0.2).clamp(0., 1.);
        let eased = blend * blend * (3. - 2. * blend);
        let bright = if cycle < 1. { 1. - eased } else { eased };
        0.12 + 0.88 * bright
    };
    match mode {
        Lights::Twinkle => 0.72 + 0.25 * (phase + i * 2.2).sin(),
        Lights::Steady => 1.,
        Lights::Wave => 0.65 + 0.35 * (phase - i * 0.47).sin(),
        Lights::Sequential => alternating(),
        Lights::Fade => 0.14 + 0.86 * pulse(phase * 0.74),
        Lights::Combined => {
            let phase_in_cycle = phase.rem_euclid(18.);
            if phase_in_cycle < 6. {
                0.2 + 0.8 * pulse(phase * 1.6 - i * 0.78)
            } else if phase_in_cycle < 12. {
                alternating()
            } else {
                0.18 + 0.82 * pulse(phase * 1.2)
            }
        }
    }
}

fn sample(index: u32) -> f32 {
    let mut hash = index.wrapping_add(0x9e3779b9);
    hash = (hash ^ (hash >> 16)).wrapping_mul(0x21f0aaad);
    hash = (hash ^ (hash >> 15)).wrapping_mul(0x735a2d97);
    ((hash ^ (hash >> 15)) >> 8) as f32 / 16_777_216.
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;
    #[test]
    fn season_boundaries() {
        let date = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(winter_year(date(2027, 11, 30)), None);
        assert_eq!(winter_year(date(2027, 12, 1)), Some(2028));
        assert_eq!(winter_year(date(2028, 1, 1)), Some(2028));
        assert_eq!(winter_year(date(2028, 2, 29)), Some(2028));
        assert_eq!(winter_year(date(2028, 3, 1)), None);
    }
    #[test]
    fn leaving_the_rendered_winter_schedules_one_restart() {
        let date = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        let mut year = None;
        assert!(!winter_finished(&mut year, date(2028, 2, 29), Some(2028)));
        assert!(winter_finished(&mut year, date(2028, 3, 1), None));
        assert!(!winter_finished(&mut year, date(2028, 3, 1), None));
        assert!(!winter_finished(&mut year, date(2028, 12, 9), Some(2029)));
        assert!(!winter_finished(&mut year, date(2028, 12, 10), None));
        assert!(!winter_finished(&mut year, date(2029, 3, 1), None));
        assert!(!winter_finished(&mut year, date(2029, 12, 16), Some(2030)));
        assert!(winter_finished(&mut year, date(2030, 3, 4), None));
    }
    #[test]
    fn a_single_january_first_salute() {
        assert!(can_celebrate(1, 1, 2027, 0));
        assert!(!can_celebrate(1, 1, 2027, 2027));
        assert!(!can_celebrate(1, 2, 2027, 0));
    }
    #[test]
    fn local_midnight_and_shrinking_units() {
        for offset in [-8, 3, 12] {
            let tz = FixedOffset::east_opt(offset * 3600).unwrap();
            assert_eq!(
                countdown(tz.with_ymd_and_hms(2026, 12, 31, 23, 59, 57).unwrap()),
                Some(3)
            );
        }
    }
    #[test]
    fn alternating_lights_swap_neighboring_groups_and_crossfade() {
        for pair in 0..4 {
            let even = pair * 2;
            let odd = even + 1;
            assert_eq!(lamp_power(Lights::Sequential, 0., even), 1.);
            assert_eq!(lamp_power(Lights::Sequential, 0., odd), 0.12);
            assert_eq!(lamp_power(Lights::Sequential, 1.6, even), 0.12);
            assert_eq!(lamp_power(Lights::Sequential, 1.6, odd), 1.);
            let at_transition = 1.44;
            let a = lamp_power(Lights::Sequential, at_transition, even);
            let b = lamp_power(Lights::Sequential, at_transition, odd);
            assert!((a - b).abs() < 0.001);
        }
        assert_eq!(
            lamp_power(Lights::Combined, 8., 0),
            lamp_power(Lights::Sequential, 8., 0)
        );
    }
    #[test]
    fn garland_modes_have_distinct_motion_and_stable_saved_names() {
        assert_eq!(
            lamp_power(Lights::Fade, 1., 0),
            lamp_power(Lights::Fade, 1., 4)
        );
        assert!(lamp_power(Lights::Fade, 0., 0) > lamp_power(Lights::Fade, 1., 0));
        for (name, mode) in [
            ("twinkle", Lights::Twinkle),
            ("steady", Lights::Steady),
            ("wave", Lights::Wave),
            ("sequential", Lights::Sequential),
            ("fade", Lights::Fade),
            ("combined", Lights::Combined),
        ] {
            assert_eq!(serde_json::to_value(mode).unwrap(), name);
            for tick in 0..240 {
                assert!((0.0..=1.0).contains(&lamp_power(mode, tick as f32 / 10., tick % 24)));
            }
        }
    }
}
