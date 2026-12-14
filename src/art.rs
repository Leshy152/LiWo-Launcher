use eframe::egui::{
    self, Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2,
};

#[derive(Clone, Copy)]
pub enum Icon {
    Home,
    Refresh,
    File,
    Link,
    Folder,
    Settings,
    Monitor,
    Sparkles,
    People,
}

#[cfg(test)]
mod tests {
    use super::cube_image;
    use image::GenericImageView;

    #[test]
    fn winter_texture_removes_mist_without_erasing_the_cube() {
        let png = include_bytes!("../assets/liwo-cube-winter.png");
        let original = cube_image(png, false).unwrap();
        let masked = cube_image(png, true).unwrap();
        assert_eq!(masked.dimensions(), (512, 512));
        assert!(original.get_pixel(255, 94).0[3] > 20);
        assert_eq!(masked.get_pixel(255, 94).0[3], 0);
        assert_eq!(masked.get_pixel(255, 275), original.get_pixel(255, 275));
    }
}

pub fn icon(painter: &Painter, at: Pos2, icon: Icon, color: Color32) {
    let point = |x: f32, y: f32| at + Vec2::new(x, y) * 0.72;
    let stroke = Stroke::new(1.35_f32, color);
    let line = |path: &[(f32, f32)]| {
        painter.add(Shape::line(
            path.iter().map(|&(x, y)| point(x, y)).collect(),
            stroke,
        ));
    };
    let circle = |x, y, r| {
        painter.circle_stroke(point(x, y), r, stroke);
    };
    match icon {
        Icon::Home => {
            line(&[(2., 11.), (12., 2.), (22., 11.)]);
            line(&[
                (5., 9.),
                (5., 21.),
                (9., 21.),
                (9., 14.),
                (15., 14.),
                (15., 21.),
                (19., 21.),
                (19., 9.),
            ]);
        }
        Icon::Refresh => {
            line(&[(20., 3.), (20., 8.), (15., 8.)]);
            line(&[
                (3., 12.),
                (4., 8.),
                (7., 5.),
                (11., 3.5),
                (15., 4.5),
                (20., 8.),
            ]);
            line(&[(4., 21.), (4., 16.), (9., 16.)]);
            line(&[
                (21., 12.),
                (20., 16.),
                (17., 19.),
                (13., 20.5),
                (9., 19.5),
                (4., 16.),
            ]);
        }
        Icon::File => {
            line(&[
                (5., 2.),
                (14., 2.),
                (20., 8.),
                (20., 22.),
                (5., 22.),
                (5., 2.),
            ]);
            line(&[(14., 2.), (14., 8.), (20., 8.)]);
            line(&[(8., 11.), (17., 11.)]);
            line(&[(8., 15.), (17., 15.)]);
            line(&[(8., 18.), (15., 18.)]);
        }
        Icon::Link => {
            line(&[
                (8., 13.),
                (6., 15.),
                (5., 18.),
                (7., 20.),
                (10., 20.),
                (14., 16.),
                (14., 13.),
            ]);
            line(&[
                (10., 11.),
                (10., 8.),
                (14., 4.),
                (17., 4.),
                (19., 6.),
                (18., 9.),
                (16., 11.),
            ]);
            line(&[(9., 15.), (15., 9.)]);
        }
        Icon::Folder => line(&[
            (2., 5.),
            (9., 5.),
            (11., 8.),
            (22., 8.),
            (22., 20.),
            (2., 20.),
            (2., 5.),
        ]),
        Icon::Settings => {
            let teeth = (0..32)
                .map(|i| {
                    let angle = std::f32::consts::TAU * i as f32 / 32.;
                    let r = if i % 4 == 1 || i % 4 == 2 { 10. } else { 7.7 };
                    point(12. + r * angle.cos(), 12. + r * angle.sin())
                })
                .collect();
            painter.add(Shape::closed_line(teeth, stroke));
            circle(12., 12., 2.35);
        }
        Icon::Monitor => {
            line(&[(2., 3.), (22., 3.), (22., 16.), (2., 16.), (2., 3.)]);
            line(&[(12., 16.), (12., 21.)]);
            line(&[(7., 21.), (17., 21.)]);
        }
        Icon::Sparkles => {
            line(&[
                (10., 5.),
                (12., 11.),
                (18., 13.),
                (12., 15.),
                (10., 21.),
                (8., 15.),
                (2., 13.),
                (8., 11.),
                (10., 5.),
            ]);
            line(&[(18., 2.), (18., 8.)]);
            line(&[(15., 5.), (21., 5.)]);
        }
        Icon::People => {
            circle(8., 7., 2.2);
            circle(16., 8., 1.9);
            line(&[
                (2., 20.),
                (3., 16.),
                (6., 13.),
                (10., 13.),
                (13., 16.),
                (14., 20.),
            ]);
            line(&[(15., 14.), (18., 14.), (21., 17.), (22., 20.)]);
        }
    }
}

pub fn banner_texture(ctx: &egui::Context, winter: bool) -> egui::TextureHandle {
    const SIZE: [usize; 2] = [256, 64];
    let mut image = egui::ColorImage::new(SIZE, Color32::BLACK);
    for y in 0..SIZE[1] {
        for x in 0..SIZE[0] {
            let u = x as f32 / (SIZE[0] - 1) as f32;
            let v = y as f32 / (SIZE[1] - 1) as f32;
            let color = if winter {
                let distance = ((u - 0.82) / 0.37).powi(2) + ((v - 0.50) / 0.77).powi(2);
                let glow = (-distance * 1.65).exp();
                Color32::from_rgb(
                    (15. + 22. * glow) as u8,
                    (27. + 47. * glow) as u8,
                    (45. + 62. * glow) as u8,
                )
            } else {
                let distance = ((u - 0.80) / 0.26).powi(2) + ((v - 0.52) / 0.64).powi(2);
                let glow = (-distance * 2.4).exp();
                Color32::from_rgb(
                    (9. + 3. * glow) as u8,
                    (34. + 65. * glow) as u8,
                    (38. + 50. * glow) as u8,
                )
            };
            image[(x, y)] = color;
        }
    }
    ctx.load_texture(
        if winter {
            "winter-banner"
        } else {
            "modern-banner"
        },
        image,
        egui::TextureOptions::LINEAR,
    )
}

pub fn cube_image(bytes: &[u8], winter: bool) -> image::ImageResult<image::DynamicImage> {
    let mut cube = image::load_from_memory(bytes)?.into_rgba8();
    if winter {
        for pixel in cube.pixels_mut() {
            // Keep the solid cube and suppress the pale mist baked into the PNG.
            let coverage = ((f32::from(pixel.0[3]) - 48.) / 112.).clamp(0., 1.);
            let mask = coverage * coverage * (3. - 2. * coverage);
            pixel.0[3] = (f32::from(pixel.0[3]) * mask).round() as u8;
        }
    }
    Ok(image::DynamicImage::ImageRgba8(cube).resize(
        512,
        512,
        image::imageops::FilterType::Triangle,
    ))
}

pub fn timer(painter: &Painter, banner: Rect, seconds: u64, bold: egui::FontFamily) {
    let rect = Rect::from_center_size(banner.center() + Vec2::new(0., 5.), Vec2::new(338., 104.));
    painter.rect_filled(rect, 10, Color32::from_rgba_unmultiplied(12, 23, 40, 224));
    painter.rect_stroke(
        rect,
        10,
        Stroke::new(1_f32, Color32::from_rgb(57, 88, 108)),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center_top() + Vec2::new(0., 20.),
        Align2::CENTER_CENTER,
        "До Нового года",
        FontId::new(16., bold.clone()),
        Color32::from_rgb(166, 218, 241),
    );
    let values = [
        (seconds / 86_400, "дни"),
        (seconds / 3600 % 24, "часы"),
        (seconds / 60 % 60, "минуты"),
        (seconds % 60, "секунды"),
    ];
    let start = values.iter().position(|(value, _)| *value > 0).unwrap_or(3);
    let columns = &values[start..];
    for (i, (value, label)) in columns.iter().enumerate() {
        let x = rect.center().x + (i as f32 - (columns.len() - 1) as f32 * 0.5) * 76.;
        painter.text(
            Pos2::new(x, rect.top() + 54.),
            Align2::CENTER_CENTER,
            format!("{value:02}"),
            FontId::new(30., bold.clone()),
            Color32::from_rgb(113, 234, 193),
        );
        painter.text(
            Pos2::new(x, rect.top() + 80.),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.),
            Color32::from_rgb(179, 223, 242),
        );
    }
}

pub fn forest(painter: &Painter, banner: Rect) {
    let base = |x, up| Pos2::new(banner.left() + banner.width() * x, banner.bottom() - up);
    let shadow = Color32::from_rgba_unmultiplied(15, 38, 60, 115);
    let light = Stroke::new(0.7_f32, Color32::from_rgba_unmultiplied(125, 177, 209, 45));
    for (x, up, height, spread) in [
        (0.668, 14., 72., 0.30),
        (0.711, 17., 40., 0.24),
        (0.776, 16., 28., 0.25),
        (0.904, 22., 63., 0.28),
        (0.947, 21., 86., 0.30),
        (0.984, 20., 55., 0.28),
    ] {
        let foot = base(x, up);
        let peak = foot - Vec2::new(-3., height);
        painter.add(Shape::convex_polygon(
            vec![
                peak,
                foot - Vec2::new(height * spread, 0.),
                foot + Vec2::new(height * spread, 2.),
            ],
            shadow,
            Stroke::NONE,
        ));
        for (rise, len) in [(0.25, 1.), (0.49, 0.76), (0.68, 0.47)] {
            let tip = foot - Vec2::new(height * spread * len, height * rise * 0.32);
            let elbow = foot - Vec2::new(height * spread * len * 0.40, height * rise * 0.63);
            let stem = foot - Vec2::new(-3. * rise, height * rise);
            painter.add(Shape::line(vec![tip, elbow, stem], light));
        }
    }
    painter.add(Shape::line(
        [
            (0.419, 0.),
            (0.56, 9.),
            (0.641, 18.),
            (0.679, 14.),
            (0.738, 22.),
            (0.816, 20.),
            (0.902, 30.),
            (0.958, 18.),
            (1., 25.),
        ]
        .map(|(x, y)| base(x, y))
        .into(),
        Stroke::new(1.2_f32, Color32::from_rgba_unmultiplied(128, 176, 208, 61)),
    ));
    for (x, y, size) in [
        (0.66, 0.20, 5.),
        (0.89, 0.21, 8.),
        (0.96, 0.43, 4.),
        (0.56, 0.73, 4.),
    ] {
        let at = banner.min + Vec2::new(banner.width() * x, banner.height() * y);
        for i in 0..3 {
            let a = Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_3) * size;
            painter.line_segment(
                [at - a, at + a],
                Stroke::new(0.7_f32, Color32::from_rgba_unmultiplied(170, 217, 242, 100)),
            );
        }
    }
}

pub fn glow_texture(ctx: &egui::Context) -> egui::TextureHandle {
    const SIZE: usize = 48;
    let mut image = egui::ColorImage::new([SIZE, SIZE], Color32::TRANSPARENT);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let offset = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) / (SIZE as f32 * 0.5);
            let radius = (offset - Vec2::splat(1.)).length();
            let alpha = (1. - radius).max(0.).powf(1.6);
            image[(x, y)] = Color32::from_white_alpha((alpha * 255.) as u8);
        }
    }
    ctx.load_texture("radial-glow", image, egui::TextureOptions::LINEAR)
}

pub fn glow(
    painter: &Painter,
    texture: egui::TextureId,
    center: Pos2,
    radius: Vec2,
    color: Color32,
) {
    painter.image(
        texture,
        Rect::from_center_size(center, radius * 2.),
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
        color,
    );
}
