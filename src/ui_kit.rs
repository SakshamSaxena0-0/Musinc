//! Musinc's visual language, modelled on the Dynamic Island "Customize" window:
//! near-black grain background, Manrope + JetBrains Mono, glossy bone primary buttons,
//! steel-rimmed secondary buttons, pill segmented controls and iOS-style toggles.

use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontFamily, FontId, Pos2, Rect, Response, Sense, Shape,
    Stroke, StrokeKind, Vec2,
};

// ------------------------------------------------------------------ palette

pub const BG: Color32 = Color32::from_rgb(7, 7, 7);
pub const BONE: Color32 = Color32::from_rgb(236, 236, 232);
/// Secondary text (about 7:1 contrast on BG).
pub const DIM: Color32 = Color32::from_rgb(150, 150, 147);
/// Tertiary text / hints (about 4.6:1 contrast on BG, still AA).
pub const FAINT: Color32 = Color32::from_rgb(118, 118, 115);
pub const BLUE: Color32 = Color32::from_rgb(100, 210, 255);
pub const GREEN: Color32 = Color32::from_rgb(48, 209, 88);
pub const AMBER: Color32 = Color32::from_rgb(255, 180, 42);
pub const RED: Color32 = Color32::from_rgb(255, 107, 122);

pub fn white(a: u8) -> Color32 {
    Color32::from_white_alpha(a)
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()), m(a.a(), b.a()))
}

// ------------------------------------------------------------------ fonts

#[derive(Clone, Copy)]
pub enum W {
    Medium,
    Semi,
    Bold,
    XBold,
    Mono,
    MonoBold,
}

pub fn font(size: f32, w: W) -> FontId {
    let fam = match w {
        W::Medium => FontFamily::Proportional,
        W::Mono => FontFamily::Monospace,
        W::Semi => FontFamily::Name("semi".into()),
        W::Bold => FontFamily::Name("bold".into()),
        W::XBold => FontFamily::Name("xbold".into()),
        W::MonoBold => FontFamily::Name("monobold".into()),
    };
    FontId::new(size, fam)
}

pub fn setup_fonts(ctx: &egui::Context) {
    let mut defs = egui::FontDefinitions::default();
    let builtin: [(&str, &'static [u8]); 6] = [
        ("manrope-medium", include_bytes!("../assets/fonts/manrope-medium.ttf")),
        ("manrope-semibold", include_bytes!("../assets/fonts/manrope-semibold.ttf")),
        ("manrope-bold", include_bytes!("../assets/fonts/manrope-bold.ttf")),
        ("manrope-extrabold", include_bytes!("../assets/fonts/manrope-extrabold.ttf")),
        ("jbm-medium", include_bytes!("../assets/fonts/jetbrainsmono-medium.ttf")),
        ("jbm-bold", include_bytes!("../assets/fonts/jetbrainsmono-bold.ttf")),
    ];
    for (name, bytes) in builtin {
        defs.font_data.insert(name.into(), Arc::new(egui::FontData::from_static(bytes)));
    }

    // Windows fonts as fallbacks for symbols and non-Latin song names (Hindi, CJK, Korean...).
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    let dir = std::path::Path::new(&windir).join("Fonts");
    let mut fallbacks: Vec<String> = Vec::new();
    for (name, file) in [
        ("segoe", "segoeui.ttf"),
        ("segoe-sym", "seguisym.ttf"),
        ("nirmala", "Nirmala.ttc"),
        ("nirmala2", "Nirmala.ttf"),
        ("yahei", "msyh.ttc"),
        ("meiryo", "meiryo.ttc"),
        ("malgun", "malgun.ttf"),
    ] {
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            defs.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
            fallbacks.push(name.into());
        }
    }
    // egui's own emoji/icon fonts stay in the chain as well.
    let egui_defaults = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let chain = |primary: &str| -> Vec<String> {
        let mut v = vec![primary.to_string()];
        v.extend(fallbacks.iter().cloned());
        v.extend(egui_defaults.iter().cloned());
        v
    };
    defs.families.insert(FontFamily::Proportional, chain("manrope-medium"));
    defs.families.insert(FontFamily::Monospace, chain("jbm-medium"));
    defs.families.insert(FontFamily::Name("semi".into()), chain("manrope-semibold"));
    defs.families.insert(FontFamily::Name("bold".into()), chain("manrope-bold"));
    defs.families.insert(FontFamily::Name("xbold".into()), chain("manrope-extrabold"));
    defs.families.insert(FontFamily::Name("monobold".into()), chain("jbm-bold"));
    ctx.set_fonts(defs);
}

// ------------------------------------------------------------------ global style

pub fn setup_style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        use egui::TextStyle as T;
        s.text_styles = [
            (T::Heading, font(26.0, W::XBold)),
            (T::Body, font(14.5, W::Medium)),
            (T::Button, font(14.0, W::Semi)),
            (T::Small, font(12.0, W::Medium)),
            (T::Monospace, font(12.5, W::Mono)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(10.0, 8.0);
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.interact_size.y = 30.0;

        let v = &mut s.visuals;
        v.panel_fill = Color32::TRANSPARENT;
        v.window_fill = Color32::from_rgb(16, 16, 16);
        v.window_stroke = Stroke::new(1.0, white(28));
        v.window_corner_radius = CornerRadius::same(18);
        v.menu_corner_radius = CornerRadius::same(12);
        v.extreme_bg_color = Color32::from_rgb(14, 14, 14);
        v.faint_bg_color = white(8);
        v.override_text_color = Some(BONE);
        v.selection.bg_fill = white(46);
        v.selection.stroke = Stroke::new(1.0, BONE);
        v.hyperlink_color = BONE;

        let w = &mut v.widgets;
        w.noninteractive.bg_stroke = Stroke::new(1.0, white(18));
        w.noninteractive.fg_stroke = Stroke::new(1.0, DIM);
        for (wv, fill, stroke) in [
            (&mut w.inactive, 14u8, 30u8),
            (&mut w.hovered, 24, 70),
            (&mut w.active, 34, 110),
            (&mut w.open, 24, 70),
        ] {
            wv.weak_bg_fill = white(fill);
            wv.bg_fill = white(fill);
            wv.bg_stroke = Stroke::new(1.0, white(stroke));
            wv.corner_radius = CornerRadius::same(10);
            wv.fg_stroke = Stroke::new(1.5, BONE);
            wv.expansion = 0.0;
        }
    });
}

// ------------------------------------------------------------------ background

const GRAIN_SIZE: usize = 180;

/// A 180x180 tile of white pixels with random transparency, drawn repeated at 7.5 % strength,
/// exactly like the island's settings window.
pub fn make_grain(ctx: &egui::Context) -> egui::TextureHandle {
    let mut seed: u32 = 7;
    let mut rgba = vec![255u8; GRAIN_SIZE * GRAIN_SIZE * 4];
    for px in rgba.chunks_exact_mut(4) {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        px[3] = (seed >> 24) as u8;
    }
    let img = egui::ColorImage::from_rgba_unmultiplied([GRAIN_SIZE, GRAIN_SIZE], &rgba);
    ctx.load_texture("grain", img, egui::TextureOptions::NEAREST_REPEAT)
}

pub fn paint_background(painter: &egui::Painter, r: Rect, grain: &egui::TextureHandle) {
    painter.rect_filled(r, 0.0, BG);
    let ppp = painter.ctx().pixels_per_point();
    let uv = Rect::from_min_size(Pos2::ZERO, r.size() * ppp / GRAIN_SIZE as f32);
    painter.image(grain.id(), r, uv, Color32::WHITE.gamma_multiply(0.075));
}

// ------------------------------------------------------------------ painting helpers

fn rounded_outline(r: Rect, radius: f32) -> Vec<Pos2> {
    let rad = radius.min(r.width() / 2.0).min(r.height() / 2.0);
    let mut pts = Vec::with_capacity(40);
    let corners = [
        (r.right() - rad, r.bottom() - rad, 0.0),
        (r.left() + rad, r.bottom() - rad, 90.0),
        (r.left() + rad, r.top() + rad, 180.0),
        (r.right() - rad, r.top() + rad, 270.0),
    ];
    for (cx, cy, start) in corners {
        for k in 0..=8 {
            let a = (start + 90.0 * k as f32 / 8.0f32).to_radians();
            pts.push(egui::pos2(cx + rad * a.cos(), cy + rad * a.sin()));
        }
    }
    pts
}

/// Rounded rectangle filled with a vertical three-stop gradient (top, middle at 48 %, bottom).
pub fn gradient_rrect(p: &egui::Painter, r: Rect, radius: f32, stops: [Color32; 3]) {
    let color_at = |y: f32| {
        let t = ((y - r.top()) / r.height()).clamp(0.0, 1.0);
        if t < 0.48 {
            lerp_color(stops[0], stops[1], t / 0.48)
        } else {
            lerp_color(stops[1], stops[2], (t - 0.48) / 0.52)
        }
    };
    let outline = rounded_outline(r, radius);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(r.center(), color_at(r.center().y));
    for pt in &outline {
        mesh.colored_vertex(*pt, color_at(pt.y));
    }
    let n = outline.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    p.add(Shape::mesh(mesh));
}

/// The island's glossy "Solid" bone surface.
pub fn paint_glossy(p: &egui::Painter, r: Rect, radius: f32) {
    gradient_rrect(p, r, radius, [Color32::WHITE, BONE, Color32::from_rgb(189, 189, 184)]);
    p.rect_stroke(r, radius, Stroke::new(1.0, Color32::from_rgb(200, 200, 196)), StrokeKind::Inside);
}

/// The island's dark "Sheen" surface with a steel rim.
pub fn paint_steel(p: &egui::Painter, r: Rect, radius: f32, hover: f32) {
    let boost = (hover * 14.0) as u8;
    gradient_rrect(p, r, radius, [white(30 + boost), white(10 + boost), white(18 + boost)]);
    // steel rim: bright top edge fading to a darker bottom edge
    p.rect_stroke(r, radius, Stroke::new(1.5, Color32::from_rgb(120, 120, 118)), StrokeKind::Inside);
    let top = Rect::from_min_max(r.min, egui::pos2(r.max.x, r.min.y + r.height() * 0.5));
    p.with_clip_rect(top).rect_stroke(r, radius, Stroke::new(1.5, Color32::from_rgb(205, 205, 200)), StrokeKind::Inside);
}

fn text_size(ui: &egui::Ui, text: &str, f: &FontId) -> Vec2 {
    ui.painter().layout_no_wrap(text.to_string(), f.clone(), BONE).size()
}

// ------------------------------------------------------------------ widgets

/// Big glossy bone button: the one main action on screen.
pub fn primary_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> Response {
    let f = font(15.0, W::Bold);
    let size = egui::vec2(text_size(ui, text, &f).x + 48.0, 42.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(size, sense);
    if ui.is_rect_visible(r) {
        let p = ui.painter();
        let radius = 13.0;
        if enabled {
            if resp.hovered() {
                p.rect_stroke(r.expand(3.0), radius + 3.0, Stroke::new(2.0, white(40)), StrokeKind::Inside);
            }
            paint_glossy(p, r, radius);
            if resp.is_pointer_button_down_on() {
                p.rect_filled(r, radius, Color32::from_black_alpha(28));
            }
            p.text(r.center(), Align2::CENTER_CENTER, text, f, Color32::from_rgb(10, 10, 10));
        } else {
            p.rect_filled(r, radius, white(16));
            p.rect_stroke(r, radius, Stroke::new(1.0, white(26)), StrokeKind::Inside);
            p.text(r.center(), Align2::CENTER_CENTER, text, f, FAINT);
        }
    }
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// Steel-rimmed secondary button.
pub fn steel_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> Response {
    steel_button_sized(ui, text, enabled, 36.0)
}

pub fn steel_button_sized(ui: &mut egui::Ui, text: &str, enabled: bool, height: f32) -> Response {
    let f = font(13.5, W::Semi);
    let size = egui::vec2(text_size(ui, text, &f).x + 30.0, height);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(size, sense);
    if ui.is_rect_visible(r) {
        let p = ui.painter();
        let radius = height * 0.36;
        if enabled {
            let hover = ui.ctx().animate_bool(resp.id.with("h"), resp.hovered());
            paint_steel(p, r, radius, hover);
            if resp.is_pointer_button_down_on() {
                p.rect_filled(r, radius, Color32::from_black_alpha(40));
            }
            p.text(r.center(), Align2::CENTER_CENTER, text, f, BONE);
        } else {
            p.rect_stroke(r, radius, Stroke::new(1.0, white(24)), StrokeKind::Inside);
            p.text(r.center(), Align2::CENTER_CENTER, text, f, FAINT);
        }
    }
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// Quiet text button (links such as "Select all").
pub fn link(ui: &mut egui::Ui, text: &str) -> Response {
    let f = font(13.0, W::Semi);
    let size = text_size(ui, text, &f) + egui::vec2(12.0, 8.0);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let c = if resp.hovered() { BONE } else { DIM };
    if resp.hovered() {
        ui.painter().rect_filled(r, 8.0, white(12));
    }
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, f, c);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Pill segmented control (like "Live | Clipboard | CP | Notifications").
pub fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, String)]) -> bool {
    let f = font(12.5, W::MonoBold);
    let pad = 4.0;
    let h = 30.0;
    let widths: Vec<f32> = options.iter().map(|(_, t)| text_size(ui, t, &f).x + 26.0).collect();
    let total = widths.iter().sum::<f32>() + pad * 2.0;
    let (r, _) = ui.allocate_exact_size(egui::vec2(total, h + pad * 2.0), Sense::hover());
    let p = ui.painter().clone();
    p.rect_filled(r, 14.0, white(12));
    p.rect_stroke(r, 14.0, Stroke::new(1.0, white(22)), StrokeKind::Inside);
    let mut x = r.left() + pad;
    let mut changed = false;
    for (i, (val, label)) in options.iter().enumerate() {
        let seg = Rect::from_min_size(egui::pos2(x, r.top() + pad), egui::vec2(widths[i], h));
        let resp = ui.interact(seg, ui.scope_id().with(("seg", label.as_str())), Sense::click());
        let selected = *value == *val;
        if selected {
            paint_glossy(&p, seg, 10.0);
            p.text(seg.center(), Align2::CENTER_CENTER, label, f.clone(), Color32::from_rgb(10, 10, 10));
        } else {
            if resp.hovered() {
                p.rect_filled(seg, 10.0, white(14));
            }
            let c = if resp.hovered() { BONE } else { DIM };
            p.text(seg.center(), Align2::CENTER_CENTER, label, f.clone(), c);
        }
        if resp.clicked() && !selected {
            *value = *val;
            changed = true;
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        x += widths[i];
    }
    changed
}

/// iOS-style switch.
pub fn toggle(ui: &mut egui::Ui, on: &mut bool) -> Response {
    let size = egui::vec2(46.0, 26.0);
    let (r, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let p = ui.painter();
    let radius = r.height() / 2.0;
    if t > 0.01 {
        gradient_rrect(p, r, radius, [
            lerp_color(white(20), Color32::WHITE, t),
            lerp_color(white(20), BONE, t),
            lerp_color(white(20), Color32::from_rgb(189, 189, 184), t),
        ]);
    } else {
        p.rect_filled(r, radius, white(20));
    }
    p.rect_stroke(r, radius, Stroke::new(1.0, white(36)), StrokeKind::Inside);
    let kx = egui::lerp((r.left() + radius)..=(r.right() - radius), t);
    let c = egui::pos2(kx, r.center().y);
    p.circle_filled(c + egui::vec2(0.0, 1.0), radius - 2.5, Color32::from_black_alpha(90));
    p.circle_filled(c, radius - 3.0, lerp_color(Color32::from_rgb(230, 230, 226), Color32::from_rgb(18, 18, 18), t));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Rounded checkbox painted inside `r` (rows handle the click themselves).
pub fn paint_check(p: &egui::Painter, r: Rect, checked: bool, enabled: bool) {
    let b = Rect::from_center_size(r.center(), egui::vec2(18.0, 18.0));
    if checked {
        if enabled {
            paint_glossy(p, b, 5.5);
        } else {
            p.rect_filled(b, 5.5, white(60));
        }
        let ink = Color32::from_rgb(10, 10, 10);
        p.add(Shape::line(
            vec![b.lerp_inside(egui::vec2(0.25, 0.52)), b.lerp_inside(egui::vec2(0.43, 0.70)), b.lerp_inside(egui::vec2(0.76, 0.32))],
            Stroke::new(2.0, ink),
        ));
    } else {
        let c = if enabled { white(90) } else { white(35) };
        p.rect_stroke(b, 5.5, Stroke::new(1.5, c), StrokeKind::Inside);
    }
}

/// Status pill with a glowing dot ("● Pixel 7 · USB").
pub fn status_pill(ui: &mut egui::Ui, text: &str, color: Color32) -> Response {
    let f = font(13.0, W::Semi);
    let ts = text_size(ui, text, &f);
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ts.x + 40.0, 32.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 16.0, white(12));
    p.rect_stroke(r, 16.0, Stroke::new(1.0, white(24)), StrokeKind::Inside);
    let dot = egui::pos2(r.left() + 17.0, r.center().y);
    let pulse = (ui.input(|i| i.time) * 2.0).sin() as f32 * 0.5 + 0.5;
    p.circle_filled(dot, 6.5, color.gamma_multiply(0.15 + 0.15 * pulse));
    p.circle_filled(dot, 3.8, color);
    p.text(egui::pos2(r.left() + 29.0, r.center().y), Align2::LEFT_CENTER, text, f, BONE);
    resp
}

/// Thin progress bar with a glossy fill.
pub fn progress_bar(ui: &mut egui::Ui, fraction: f32) {
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 8.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 4.0, white(22));
    let fw = (r.width() * fraction.clamp(0.0, 1.0)).max(8.0);
    let fill = Rect::from_min_size(r.min, egui::vec2(fw, r.height()));
    paint_glossy(p, fill, 4.0);
}

/// Card container: faint fill, hairline border, generous radius.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<R> {
    egui::Frame::new()
        .fill(white(9))
        .stroke(Stroke::new(1.0, white(22)))
        .corner_radius(18)
        .inner_margin(egui::Margin::same(18))
        .show(ui, add)
}

/// Small mono caption above a control or section ("THIS PC", "Copy").
pub fn caption(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(font(11.5, W::MonoBold)).color(DIM));
}

/// Circle with an emoji/icon in it.
pub fn icon_badge(ui: &mut egui::Ui, icon: &str, tint: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(40.0, 40.0), Sense::hover());
    let p = ui.painter();
    p.circle_filled(r.center(), 20.0, tint.gamma_multiply(0.14));
    p.circle_stroke(r.center(), 20.0, Stroke::new(1.0, tint.gamma_multiply(0.4)));
    p.text(r.center(), Align2::CENTER_CENTER, icon, font(18.0, W::Medium), tint);
}

/// Single-line text cut off with "…" so it never exceeds `max_w`. `pos` is the left-centre point.
pub fn paint_text_trunc(p: &egui::Painter, pos: Pos2, text: &str, f: FontId, color: Color32, max_w: f32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), f, color);
    job.wrap.max_width = max_w.max(10.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let g = p.layout_job(job);
    let top = egui::pos2(pos.x, pos.y - g.size().y / 2.0);
    p.galley(top, g, color);
}

/// Chip drawn directly with a painter; returns its width. `pos` is the left-centre point.
pub fn paint_chip(p: &egui::Painter, pos: Pos2, text: &str, color: Color32) -> f32 {
    let f = font(10.5, W::MonoBold);
    let g = p.layout_no_wrap(text.to_string(), f, color);
    let r = Rect::from_min_size(
        egui::pos2(pos.x, pos.y - (g.size().y + 8.0) / 2.0),
        g.size() + egui::vec2(16.0, 8.0),
    );
    p.rect_filled(r, r.height() / 2.0, color.gamma_multiply(0.16));
    p.rect_stroke(r, r.height() / 2.0, Stroke::new(1.0, color.gamma_multiply(0.35)), StrokeKind::Inside);
    p.galley(r.min + egui::vec2(8.0, 4.0), g, color);
    r.width()
}

pub fn arrow(p: &egui::Painter, from: Pos2, to: Pos2, color: Color32, width: f32) {
    p.line_segment([from, to], Stroke::new(width, color));
    let dir = (to - from).normalized();
    let n = egui::vec2(-dir.y, dir.x);
    let tip = to + dir * 2.0;
    p.add(Shape::convex_polygon(
        vec![tip, to - dir * 8.0 + n * 5.0, to - dir * 8.0 - n * 5.0],
        color,
        Stroke::NONE,
    ));
}

pub fn dashed(p: &egui::Painter, from: Pos2, to: Pos2, color: Color32) {
    p.extend(Shape::dashed_line(&[from, to], Stroke::new(1.5, color), 5.0, 5.0));
}

pub fn human_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn human_duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
