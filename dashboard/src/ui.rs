//! The dashboard window (egui). Talks to the engine's JSON API; never blocks the UI thread on network.
use crate::icons::{self, Icon};
use crate::model::*;
use crate::util::*;
use eframe::egui::epaint::Mesh;
use eframe::egui::text::{TextFormat, TextWrapping};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Layout, Margin, Painter, Pos2,
    Rect, Response, RichText, Sense, Shape, Stroke, Ui, UiBuilder, pos2, vec2,
};
use serde_json::{Value, json};
use std::io::Read;
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ───────────── engine API client ─────────────

pub fn api(path: &str, body: Option<&Value>) -> Result<Value, String> {
    let url = format!("http://{API}{path}");
    let res = match body {
        Some(b) => ureq::post(&url).header("Content-Type", "application/json").send(b.to_string()),
        None => ureq::get(&url).call(),
    };
    let s = res.map_err(|e| e.to_string())?.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&s).map_err(|e| e.to_string())?;
    if v["ok"] == true { Ok(v["result"].clone()) } else { Err(v["error"].as_str().unwrap_or("error").to_string()) }
}

fn ensure_engine() {
    if let Ok(st) = api("/status", None) {
        // An engine from an older version, or from before it was installed: swap it for this version (never mid-loop).
        let me = std::env::current_exe().unwrap_or_default().display().to_string();
        let same = st["version"] == env!("CARGO_PKG_VERSION") && st["exe"].as_str().is_some_and(|e| e.eq_ignore_ascii_case(&me));
        if same || !st["run"].is_null() || std::env::args().any(|a| a == "--tour") { return; }
        let _ = api("/quit", Some(&json!({})));
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(100));
            if std::net::TcpStream::connect(API).is_err() { break; }
        }
    }
    spawn_self(&["--daemon"]);
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(100));
        if api("/status", None).is_ok() { return; }
    }
}

pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let tour_dir = args.iter().position(|a| a == "--tour").and_then(|i| args.get(i + 1)).map(std::path::PathBuf::from);
    // Single instance: if the dashboard is already open, ping it to come forward and exit.
    let lock = match std::net::TcpListener::bind(GUI_LOCK) {
        Ok(l) => l,
        Err(_) if tour_dir.is_some() => std::net::TcpListener::bind("127.0.0.1:0").expect("port"),
        Err(_) => { let _ = std::net::TcpStream::connect(GUI_LOCK); return; }
    };
    ensure_engine();
    let mut cfg = api("/config", None).ok().and_then(|v| serde_json::from_value::<Config>(v).ok())
        .unwrap_or_else(crate::engine::load_config); // never start from an empty list: saving it would wipe the real loops
    if tour_dir.is_some() { cfg = tour_config(cfg); }
    let mut vp = egui::ViewportBuilder::default();
    if tour_dir.is_some() && cfg!(windows) { vp = vp.with_position([-12000.0, -12000.0]); } // out of the way
    let options = eframe::NativeOptions {
        viewport: vp
            .with_title(TITLE)
            .with_app_id("spotify-loops")
            .with_inner_size([1200.0, 800.0])
            .with_min_inner_size([940.0, 620.0])
            .with_icon(Arc::new(app_icon(64))),
        ..Default::default()
    };
    let _ = eframe::run_native(TITLE, options, Box::new(move |cc| {
        let mut app = App::new(cc, cfg, lock);
        app.fake_run = std::env::args().any(|a| a == "--preview-run");
        if let Some(dir) = tour_dir { let _ = std::fs::create_dir_all(&dir); app.tour = Some(Tour { dir, step: 0, frames: 0, busy: Default::default() }); }
        Ok(Box::new(app))
    }));
}

pub const TITLE: &str = "Spotify Loops";

/// Window/taskbar icon, drawn in code: a green disc with an open loop ring.
pub fn app_icon(n: u32) -> egui::IconData {
    let k = n as f32 / 64.0; // designed on a 64-pixel grid
    let mut rgba = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = ((x as f32 + 0.5) / k - 32.0, (y as f32 + 0.5) / k - 32.0);
            let d = (dx * dx + dy * dy).sqrt();
            let a = dy.atan2(dx);
            let disc = ((31.5 - d) * k).clamp(0.0, 1.0);
            let gap = a > -1.75 && a < -0.95;
            let ring = if gap { 0.0 } else { ((d - 12.5).min(19.5 - d) * k + 0.5).clamp(0.0, 1.0) };
            // arrow tip at the end of the ring
            let (tx, ty) = (dx - 16.0 * (-0.95f32).cos(), dy - 16.0 * (-0.95f32).sin());
            let tip = if tx.abs() + ty.abs() < 7.0 && a > -1.3 && a < -0.6 { 1.0 } else { 0.0 };
            let dark = 1.0 - f32::max(ring, tip);
            let i = ((y * n + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&[(30.0 * dark) as u8, (215.0 * dark) as u8, (96.0 * dark) as u8, (disc * 255.0) as u8]);
        }
    }
    egui::IconData { rgba, width: n, height: n }
}

pub fn icon_png(n: u32) -> Vec<u8> {
    let mut png = std::io::Cursor::new(vec![]);
    if let Some(img) = image::RgbaImage::from_raw(n, n, app_icon(n).rgba) { let _ = img.write_to(&mut png, image::ImageFormat::Png); }
    png.into_inner()
}

// ───────────── state ─────────────

#[derive(Clone, Default)]
struct Remote {
    engine_ok: bool,
    connected: bool,
    /// Bridge install state from the engine: { status, restart_needed, error }.
    patch: Value,
    player: Value,
    run: Value,
    fetched: Option<Instant>,
    /// Last engine message already shown.
    alert_seen: u64,
}

type Toast = Arc<Mutex<Option<(String, Instant)>>>;

struct App {
    remote: Arc<Mutex<Remote>>,
    cfg: Config,
    pushed: Config,
    dirty_since: Option<Instant>,
    sel: usize,
    search: String,
    searched: String,
    search_edit_at: Option<Instant>,
    results: Arc<Mutex<Vec<Value>>>,
    searching: Arc<AtomicBool>,
    settings_open: bool,
    focus: Arc<AtomicBool>,
    toast: Toast,
    accent_applied: [u8; 3],
    vol_drag: Option<f32>,
    seek_drag: Option<f32>,
    /// Just-released slider values, shown until Spotify confirms (else the knob jumps back for a moment).
    vol_hold: Option<(f32, Instant)>,
    seek_hold: Option<(f32, Instant)>,
    vol_sent: Option<Instant>,
    /// Bumped per search so a slow old answer can't replace a newer one.
    search_seq: Arc<AtomicU64>,
    save_failed: Arc<AtomicBool>,
    last_vol: f32,
    confirm_delete: bool,
    confirm_uninstall: bool,
    title_styled: bool,
    renaming: bool,
    rename_started: bool,
    tour: Option<Tour>,
    fake_run: bool,
    tour_hover: Option<Pos2>,
    tour_click: Option<Pos2>,
    tour_scroll: Option<f32>,
}

// Palette (Spotify-like: black base, #121212 surfaces).
const BLACK: Color32 = Color32::BLACK;
const SURFACE: Color32 = Color32::from_rgb(18, 18, 18);
const GROUP: Color32 = Color32::from_rgb(26, 26, 26);
const MUTED: Color32 = Color32::from_rgb(179, 179, 179);
const FAINT: Color32 = Color32::from_rgb(120, 120, 120);
const DANGER: Color32 = Color32::from_rgb(241, 94, 108);
const R: u8 = 10; // panel corner radius

fn accent(c: &Config) -> Color32 { let [r, g, b] = c.settings.accent; Color32::from_rgb(r, g, b) }
fn bold(size: f32) -> FontId { FontId::new(size, FontFamily::Name("bold".into())) }
fn black(size: f32) -> FontId { FontId::new(size, FontFamily::Name("black".into())) }
fn white_a(a: u8) -> Color32 { Color32::from_white_alpha(a) }

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()), f(a.a(), b.a()))
}

/// Each loop gets its own cover color (like Spotify playlists).
fn hue(id: u64) -> Color32 {
    const P: [[u8; 3]; 8] = [[80, 155, 245], [232, 17, 91], [141, 103, 171], [39, 133, 106], [225, 51, 0], [71, 125, 149], [186, 93, 7], [30, 50, 100]];
    let [r, g, b] = P[(id as usize + 1) % P.len()];
    Color32::from_rgb(r, g, b)
}

fn setup_fonts(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    let want = fonts();
    let mut names: Vec<(Face, String)> = vec![];
    let mut load = |f: &mut FontDefinitions, faces: &[Face]| -> Vec<String> {
        faces.iter().filter_map(|face| {
            if let Some((_, n)) = names.iter().find(|(x, _)| x == face) { return Some(n.clone()); }
            let mut data = FontData::from_owned(std::fs::read(&face.path).ok()?);
            data.index = face.index;
            if let Some(w) = face.weight { data.tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", w)]); }
            let name = format!("sys{}", names.len());
            f.font_data.insert(name.clone(), Arc::new(data));
            names.push((face.clone(), name.clone()));
            Some(name)
        }).collect()
    };
    let (regular, bold, black, fallback) = (load(&mut f, &want.regular), load(&mut f, &want.bold), load(&mut f, &want.black), load(&mut f, &want.fallback));
    let builtin = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let base: Vec<String> = regular.into_iter().chain(builtin).chain(fallback).collect();
    for (fam, own) in [("bold", bold), ("black", black)] {
        f.families.insert(FontFamily::Name(fam.into()), own.into_iter().chain(base.iter().cloned()).collect());
    }
    f.families.insert(FontFamily::Proportional, base);
    ctx.set_fonts(f);
}

fn apply_theme(ctx: &egui::Context, acc: Color32) {
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut v = egui::Visuals::dark();
    v.panel_fill = BLACK;
    v.window_fill = Color32::from_rgb(40, 40, 40);
    v.extreme_bg_color = Color32::from_rgb(36, 36, 36);
    v.faint_bg_color = GROUP;
    v.selection.bg_fill = acc.gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.5, acc);
    v.hyperlink_color = acc;
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_stroke = Stroke::new(1.0, Color32::from_rgb(56, 56, 56));
    v.slider_trailing_fill = true;
    v.text_cursor.stroke = Stroke::new(2.0, Color32::WHITE);
    let ws = &mut v.widgets;
    for w in [&mut ws.noninteractive, &mut ws.inactive, &mut ws.hovered, &mut ws.active, &mut ws.open] {
        w.corner_radius = CornerRadius::same(6);
        w.bg_stroke = Stroke::NONE;
        w.expansion = 0.0;
    }
    ws.inactive.bg_fill = white_a(16);
    ws.inactive.weak_bg_fill = white_a(16);
    ws.hovered.bg_fill = white_a(28);
    ws.hovered.weak_bg_fill = white_a(28);
    ws.active.bg_fill = white_a(40);
    ws.active.weak_bg_fill = white_a(40);
    ws.inactive.fg_stroke.color = Color32::WHITE;
    ws.hovered.fg_stroke.color = Color32::WHITE;
    ws.noninteractive.fg_stroke.color = MUTED;
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.menu_margin = Margin::same(6);
        s.spacing.scroll.bar_width = 8.0;
        s.spacing.scroll.floating = true;
        use egui::TextStyle::*;
        s.text_styles.insert(Body, FontId::proportional(14.0));
        s.text_styles.insert(Button, FontId::proportional(14.0));
        s.text_styles.insert(Small, FontId::proportional(12.0));
        s.text_styles.insert(Heading, bold(22.0));
    });
}

// ───────────── painting helpers ─────────────

/// Single-line text cut off with "…" when wider than `max_w`. Returns where it went.
fn text(p: &Painter, pos: Pos2, align: Align2, s: &str, font: FontId, color: Color32, max_w: f32) -> Rect {
    let max_w = max_w.max(1.0);
    let g = if crate::bidi::has_rtl(s) {
        let fmt = TextFormat::simple(font, color);
        let fits = |t: &str| p.layout_job(crate::bidi::job(t, fmt.clone()));
        let mut g = fits(s);
        if g.size().x > max_w {
            let chars: Vec<char> = s.chars().collect();
            let (mut lo, mut hi) = (0usize, chars.len());
            while lo < hi {
                let mid = (lo + hi + 1) / 2;
                let t: String = chars[..mid].iter().collect::<String>().trim_end().to_string() + "…";
                if fits(&t).size().x <= max_w { lo = mid } else { hi = mid - 1 }
            }
            g = fits(&(chars[..lo].iter().collect::<String>().trim_end().to_string() + "…"));
        }
        g
    } else {
        let mut job = crate::bidi::job(s, TextFormat::simple(font, color));
        job.wrap = TextWrapping::truncate_at_width(max_w);
        p.layout_job(job)
    };
    let rect = align.anchor_size(pos, g.size());
    p.galley(rect.min, g, color);
    rect
}


/// Remember where a widget is (used by the `--tour` screenshot mode to aim the pointer).
fn mark(ui: &Ui, name: &str, rect: Rect) { ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(("mark", name)), rect)); }
fn marked(ctx: &egui::Context, name: &str) -> Option<Rect> { ctx.data(|d| d.get_temp(egui::Id::unique(("mark", name)))) }

fn vgradient(p: &Painter, r: Rect, top: Color32, bottom: Color32) {
    let mut m = Mesh::default();
    for (pt, c) in [(r.left_top(), top), (r.right_top(), top), (r.left_bottom(), bottom), (r.right_bottom(), bottom)] { m.colored_vertex(pt, c); }
    m.add_triangle(0, 1, 2);
    m.add_triangle(1, 3, 2);
    p.add(Shape::mesh(m));
}

fn hgradient(p: &Painter, r: Rect, left: Color32, right: Color32) {
    let mut m = Mesh::default();
    for (pt, c) in [(r.left_top(), left), (r.right_top(), right), (r.left_bottom(), left), (r.right_bottom(), right)] { m.colored_vertex(pt, c); }
    m.add_triangle(0, 1, 2);
    m.add_triangle(1, 3, 2);
    p.add(Shape::mesh(m));
}

/// Gradients/images are square; this paints `bg` over the bits outside the rounded corners.
fn mask_corners(p: &Painter, rect: Rect, r: f32, bg: Color32) {
    let corners = [
        (rect.left_top(), pos2(rect.left() + r, rect.top() + r), PI),
        (rect.right_top(), pos2(rect.right() - r, rect.top() + r), 1.5 * PI),
        (rect.right_bottom(), pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (rect.left_bottom(), pos2(rect.left() + r, rect.bottom() - r), 0.5 * PI),
    ];
    for (corner, c, a0) in corners {
        let pts: Vec<Pos2> = (0..=8).map(|i| { let a = a0 + i as f32 / 8.0 * FRAC_PI_2; pos2(c.x + r * a.cos(), c.y + r * a.sin()) }).collect();
        let mut m = Mesh::default();
        m.colored_vertex(corner, bg);
        for q in &pts { m.colored_vertex(*q, bg); }
        for i in 1..pts.len() as u32 { m.add_triangle(0, i, i + 1); }
        p.add(Shape::mesh(m));
        p.add(Shape::line(pts, Stroke::new(1.0, bg)));
    }
}

fn soft_shadow(p: &Painter, rect: Rect, r: f32) {
    for i in 1..=8 {
        let e = i as f32 * 2.0;
        p.rect_filled(rect.translate(vec2(0.0, 8.0)).expand(e), r + e, Color32::from_black_alpha(14));
    }
}

/// Spotify serves every cover at several sizes; the size is a code inside the image id
/// (album: 00004851 = 64 px, 00001e02 = 300 px, 0000b273 = 640 px). Saved songs carry the 64 px
/// thumbnail, so ask for the size that is actually drawn (in physical pixels) instead.
fn hires(url: &str, physical_px: f32) -> std::borrow::Cow<'_, str> {
    const SIZES: [[&str; 3]; 2] = [
        ["ab67616d00004851", "ab67616d00001e02", "ab67616d0000b273"], // albums
        ["ab6761610000f178", "ab67616100005174", "ab6761610000e5eb"], // artists
    ];
    let want = if physical_px <= 64.0 { 0 } else if physical_px <= 300.0 { 1 } else { 2 };
    for set in SIZES {
        for code in set {
            if url.contains(code) { return url.replace(code, set[want]).into(); }
        }
    }
    url.into()
}

/// Draw a remote image sharply: right-size source + mipmaps so shrinking it doesn't shimmer.
fn paint_img(ui: &Ui, rect: Rect, url: &str, r: impl Into<CornerRadius>, tint: Color32) {
    let px = rect.width().max(rect.height()) * ui.ctx().pixels_per_point();
    let opts = egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
    egui::Image::new(hires(url, px).into_owned()).texture_options(opts).corner_radius(r)
        .show_loading_spinner(false).tint(tint).paint_at(ui, rect);
}

/// Album cover (or a colored placeholder with a note).
fn art(ui: &Ui, rect: Rect, url: Option<&str>, r: u8, seed: u64, dim: f32) {
    match url.filter(|u| !u.is_empty()) {
        Some(u) => {
            ui.painter().rect_filled(rect, r, Color32::from_gray(40));
            paint_img(ui, rect, u, r, Color32::from_gray((255.0 * dim) as u8));
        }
        None => {
            ui.painter().rect_filled(rect, r, mix(hue(seed), Color32::from_gray(30), 0.55).gamma_multiply(dim));
            icons::paint(ui.painter(), Rect::from_center_size(rect.center(), rect.size() * 0.42), Icon::Note, white_a((150.0 * dim) as u8));
        }
    }
}

/// A loop's cover: 2×2 mosaic of its songs' art (like Spotify playlists), one cover, or a color tile.
fn cover(ui: &Ui, rect: Rect, set: &LoopSet, r: u8) {
    let mut arts: Vec<&str> = vec![];
    for it in &set.items {
        if let Some(a) = it.art.as_deref().filter(|a| !a.is_empty()) { if !arts.contains(&a) { arts.push(a); } }
    }
    if arts.len() >= 4 {
        let h = rect.size() / 2.0;
        let z = 0u8;
        let quads = [
            (rect.min, CornerRadius { nw: r, ne: z, sw: z, se: z }),
            (rect.min + vec2(h.x, 0.0), CornerRadius { nw: z, ne: r, sw: z, se: z }),
            (rect.min + vec2(0.0, h.y), CornerRadius { nw: z, ne: z, sw: r, se: z }),
            (rect.min + h, CornerRadius { nw: z, ne: z, sw: z, se: r }),
        ];
        ui.painter().rect_filled(rect, r, Color32::from_gray(40));
        for (i, (p0, cr)) in quads.into_iter().enumerate() {
            paint_img(ui, Rect::from_min_size(p0, h), arts[i], cr, Color32::WHITE);
        }
    } else if let Some(a) = arts.first() {
        art(ui, rect, Some(a), r, set.id, 1.0);
    } else {
        let c = hue(set.id);
        ui.painter().rect_filled(rect, r, mix(c, BLACK, 0.25));
        icons::paint(ui.painter(), Rect::from_center_size(rect.center(), rect.size() * 0.45), Icon::Loop, white_a(220));
    }
}

// ───────────── widgets ─────────────

fn paint_icon_btn(ui: &Ui, rect: Rect, resp: &Response, icon: Icon, color: Color32, enabled: bool) {
    let hv = ui.ctx().animate_bool_with_time(resp.id.with("hv"), enabled && resp.hovered(), 0.1);
    if hv > 0.0 { ui.painter().circle_filled(rect.center(), rect.width() * 0.5, white_a((18.0 * hv) as u8)); }
    let c = if enabled { mix(color, Color32::WHITE, 0.4 * hv) } else { color.gamma_multiply(0.3) };
    let k = if resp.is_pointer_button_down_on() { 0.44 } else { 0.5 };
    icons::paint(ui.painter(), Rect::from_center_size(rect.center(), rect.size() * k), icon, c);
}

fn icon_btn(ui: &mut Ui, size: f32, icon: Icon, color: Color32, tip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    paint_icon_btn(ui, rect, &resp, icon, color, true);
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

fn icon_at(ui: &mut Ui, rect: Rect, id: egui::Id, icon: Icon, color: Color32, tip: &str, enabled: bool) -> Response {
    let resp = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    paint_icon_btn(ui, rect, &resp, icon, color, enabled);
    let resp = if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp };
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

/// Rounded pill button with optional icon. Empty `label` = round icon-only button.
fn chip(ui: &mut Ui, icon: Option<Icon>, label: &str, fill: Color32, fg: Color32, h: f32) -> Response {
    let enabled = ui.is_enabled();
    let galley = ui.painter().layout_no_wrap(label.to_owned(), bold(13.0), fg);
    let is = (h * 0.42).round();
    let pad = (h * 0.48).round();
    let w = if label.is_empty() { h } else { pad * 2.0 + galley.size().x + if icon.is_some() { is + 6.0 } else { 0.0 } };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let hv = ui.ctx().animate_bool_with_time(resp.id, enabled && resp.hovered(), 0.1);
    let (fill, fg) = if enabled { (fill, fg) } else { (fill.gamma_multiply(0.5), fg.gamma_multiply(0.35)) };
    let rr = rect.expand(hv * 1.0);
    ui.painter().rect_filled(rr, h * 0.5, mix(fill, white_a(255), 0.08 * hv));
    let mut x = if label.is_empty() { rect.center().x - is / 2.0 } else { rect.left() + pad };
    if let Some(i) = icon {
        icons::paint(ui.painter(), Rect::from_min_size(pos2(x, rect.center().y - is / 2.0), vec2(is, is)), i, fg);
        x += is + 6.0;
    }
    if !label.is_empty() { ui.painter().galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg); }
    if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
}

/// iOS-style switch.
fn toggle(ui: &mut Ui, on: &mut bool, acc: Color32) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    if resp.clicked() { *on = !*on; resp.mark_changed(); }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let p = ui.painter();
    p.rect_filled(rect, 11.0, mix(Color32::from_gray(80), acc, t));
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    p.circle_filled(pos2(x, rect.center().y + 0.5), 8.5, Color32::from_black_alpha(60));
    p.circle_filled(pos2(x, rect.center().y), 8.0, Color32::WHITE);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Thin Spotify-style slider at `rect`. Returns the response + pointer fraction while pressed.
fn bar_at(ui: &mut Ui, rect: Rect, id: egui::Id, frac: f32, acc: Color32) -> (Response, Option<f32>) {
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), 4.0));
    let at = |x: f32| ((x - track.left()) / track.width()).clamp(0.0, 1.0);
    let ptr = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on() || resp.dragged()).map(|p| at(p.x));
    let f = ptr.unwrap_or(frac).clamp(0.0, 1.0);
    let hv = ui.ctx().animate_bool_with_time(id.with("hv"), resp.hovered() || resp.dragged(), 0.1);
    let p = ui.painter();
    p.rect_filled(track, 2.0, Color32::from_gray(77));
    let mut fill = track;
    fill.set_width(track.width() * f);
    p.rect_filled(fill, 2.0, mix(Color32::WHITE, acc, hv));
    if hv > 0.01 { p.circle_filled(pos2(fill.right(), track.center().y), 6.0 * hv, Color32::WHITE); }
    (resp.on_hover_cursor(CursorIcon::PointingHand), ptr)
}

/// Make DragValues inside `ui` look like pills (optionally outlined).
fn pill_style(ui: &mut Ui, outline: Option<Color32>) {
    let w = &mut ui.visuals_mut().widgets;
    for s in [&mut w.inactive, &mut w.hovered, &mut w.active] { s.corner_radius = CornerRadius::same(14); }
    if let Some(c) = outline {
        for s in [&mut w.inactive, &mut w.hovered, &mut w.active] { s.bg_stroke = Stroke::new(1.0, c); }
    }
}

fn segmented(ui: &mut Ui, value: &mut String, opts: &[(&str, &str)]) {
    egui::Frame::new().fill(white_a(14)).corner_radius(16).inner_margin(Margin::same(3)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.horizontal(|ui| {
            for (k, label) in opts {
                let on = value == k;
                let fill = if on { Color32::WHITE } else { Color32::TRANSPARENT };
                if chip(ui, None, label, fill, if on { BLACK } else { MUTED }, 26.0).clicked() { *value = k.to_string(); }
            }
        });
    });
}

/// One row of a settings group: title + description on the left, `control` on the right.
fn setting_row(ui: &mut Ui, title: &str, sub: &str, first: bool, control: impl FnOnce(&mut Ui)) {
    let w = ui.available_width();
    let h = if sub.is_empty() { 48.0 } else { 58.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    if !first { ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, white_a(12))); }
    let ctrl = Rect::from_min_max(pos2(rect.left() + rect.width() * 0.35, rect.top()), rect.max);
    let mut child = ui.new_child(UiBuilder::new().max_rect(ctrl).layout(Layout::right_to_left(Align::Center)));
    control(&mut child);
    let used = child.min_rect();
    let left_w = (used.left() - rect.left() - 20.0).max(80.0);
    if sub.is_empty() {
        text(ui.painter(), pos2(rect.left(), rect.center().y), Align2::LEFT_CENTER, title, bold(14.0), Color32::WHITE, left_w);
    } else {
        text(ui.painter(), pos2(rect.left(), rect.center().y - 1.0), Align2::LEFT_BOTTOM, title, bold(14.0), Color32::WHITE, left_w);
        text(ui.painter(), pos2(rect.left(), rect.center().y + 2.0), Align2::LEFT_TOP, sub, FontId::proportional(12.5), MUTED, left_w);
    }
}

fn section(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    egui::Frame::new().inner_margin(Margin { left: 24, right: 24, top: 0, bottom: 0 }).show(ui, |ui| {
        ui.label(RichText::new(title).font(bold(20.0)).color(Color32::WHITE));
        ui.add_space(4.0);
        egui::Frame::new().fill(GROUP).corner_radius(10).inner_margin(Margin::symmetric(16, 2)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
    });
}

// ───────────── formatting ─────────────

fn total_minutes(s: &LoopSet) -> f64 { s.items.iter().map(|i| s.minutes_of(i)).sum() }

const DAY_MS: i64 = 86_400_000;
fn local_ms_of_day() -> i64 { let t = local_time(); (t.hour as i64 * 3600 + t.minute as i64 * 60 + t.second as i64) * 1000 + t.ms as i64 }
/// Wall-clock "HH:MM" for a future/past unix-ms timestamp.
fn clock(ms: u64) -> String {
    let tod = (local_ms_of_day() + (ms as i64 - now_ms() as i64) + 500).rem_euclid(DAY_MS); // +0.5 s so 23:00 never flickers to 22:59
    format!("{:02}:{:02}", tod / 3_600_000, (tod / 60_000) % 60)
}
/// How many times a song of `dur` ms plays in `minutes`.
fn plays(minutes: f64, dur: Option<u64>) -> Option<u64> {
    dur.filter(|d| *d > 0).map(|d| ((minutes * 60_000.0) / d as f64).ceil().max(1.0) as u64)
}

fn fmt_minutes(m: f64) -> String {
    if m > 0.0 && m < 1.0 { return format!("{} s", (m * 60.0).round()); }
    let m = m.round() as u64;
    if m >= 60 { if m % 60 == 0 { format!("{} h", m / 60) } else { format!("{} h {} m", m / 60, m % 60) } } else { format!("{m} min") }
}

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn schedule_text(s: &Schedule) -> String {
    let days: Vec<&str> = (0..7).filter(|&i| s.days[i]).map(|i| DAYS[i]).collect();
    let when = match days.len() {
        7 => "Every day".to_string(),
        0 => "No days picked".to_string(),
        _ if s.days == [true, true, true, true, true, false, false] => "Weekdays".into(),
        _ if s.days == [false, false, false, false, false, true, true] => "Weekends".into(),
        _ => days.join(", "),
    };
    format!("{when} at {}", s.time.trim())
}

/// "Tonight at 23:00 · in 3 h 12 m"
fn next_run(s: &Schedule) -> Option<String> {
    let (h, m) = parse_hhmm(&s.time)?;
    let t = local_time();
    let now = t.hour as i64 * 60 + t.minute as i64;
    let at = h as i64 * 60 + m as i64;
    for i in 0..8usize {
        let d = (t.weekday_mon0 + i) % 7;
        if !s.days[d] || (i == 0 && at <= now) { continue; }
        let mins = i as i64 * 1440 + at - now;
        let day = match i { 0 if h >= 18 => "Tonight".to_string(), 0 => "Today".into(), 1 => "Tomorrow".into(), _ => DAYS[d].into() };
        return Some(format!("{day} at {h:02}:{m:02}  ·  in {}", fmt_minutes(mins as f64)));
    }
    None
}

enum Act {
    /// None = from the top (or a random song when shuffling).
    Start(Option<usize>),
    Stop,
    Remove(usize),
    Up(usize),
    Down(usize),
}

/// Track-list columns. "Starts" only shows when there are start times (running or scheduled).
struct Cols { idx: f32, art: f32, title: f32, starts_r: Option<f32>, plays_r: Option<f32>, title_end: f32, time_l: f32, time_r: f32 }
fn cols(l: f32, r: f32, has_starts: bool) -> Cols {
    let title = l + 84.0;
    let time_l = r - 96.0;
    let mut plays_r = Some(time_l - 18.0);
    let mut starts_r = has_starts.then_some(time_l - 76.0);
    let end = |s: Option<f32>, p: Option<f32>| s.map(|x| x - 52.0).or(p.map(|x| x - 56.0)).unwrap_or(time_l - 16.0);
    if end(starts_r, plays_r) - title < 150.0 { starts_r = None; }
    if end(starts_r, plays_r) - title < 130.0 { plays_r = None; }
    Cols { idx: l + 12.0, art: l + 32.0, title, starts_r, plays_r, title_end: end(starts_r, plays_r), time_l, time_r: r }
}

/// Why Spotify isn't connected, in plain words.
fn not_connected_reason(r: &Remote) -> &'static str {
    match r.patch["status"].as_str() {
        Some("no_spotify") => "Get Spotify for desktop",
        Some("unsupported") => UNSUPPORTED,
        _ if r.patch["no_access"] == true => NO_ACCESS,
        _ if r.patch["restart_needed"] == true => "Restart Spotify to connect",
        Some("needed") if r.patch["running"] == true => "Setting up Spotify…",
        _ if r.patch["running"] == false => "Spotify is closed. Open it",
        _ if r.patch["stuck"] == true => "Sign in to Spotify, or restart it",
        _ => "Connecting to Spotify…",
    }
}

fn songs(n: usize) -> String { if n == 1 { "1 song".into() } else { format!("{n} songs") } }

impl App {
    fn new(cc: &eframe::CreationContext, cfg: Config, lock: std::net::TcpListener) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        setup_fonts(&cc.egui_ctx);
        apply_theme(&cc.egui_ctx, accent(&cfg));

        let remote = Arc::new(Mutex::new(Remote::default()));
        let toast: Toast = Default::default();
        {
            let (remote, ctx, toast) = (remote.clone(), cc.egui_ctx.clone(), toast.clone());
            let (mut down, mut first) = (0u32, true);
            std::thread::spawn(move || loop {
                let r = api("/status", None);
                {
                    let mut m = remote.lock().unwrap();
                    match r {
                        Ok(v) => {
                            m.engine_ok = true;
                            down = 0;
                            let id = v["alert"][0].as_u64().unwrap_or(0);
                            if id != m.alert_seen {
                                m.alert_seen = id;
                                // Skip old news from before this window opened.
                                if !first || now_ms().saturating_sub(id) < 5_000 {
                                    *toast.lock().unwrap() = Some((v["alert"][1].as_str().unwrap_or("").to_string(), Instant::now()));
                                }
                            }
                            first = false;
                            m.connected = v["connected"] == true;
                            m.player = v["player"].clone();
                            m.patch = v["patch"].clone();
                            m.run = v["run"].clone();
                            m.fetched = Some(Instant::now());
                        }
                        Err(_) => {
                            m.engine_ok = false;
                            m.connected = false;
                            m.run = Value::Null;
                            // The engine died: bring it back.
                            down += 1;
                            if down % 20 == 5 { spawn_self(&["--daemon"]); }
                        }
                    }
                }
                ctx.request_repaint();
                std::thread::sleep(Duration::from_millis(400));
            });
        }
        let focus = Arc::new(AtomicBool::new(false));
        {
            let (focus, ctx) = (focus.clone(), cc.egui_ctx.clone());
            std::thread::spawn(move || {
                for s in lock.incoming().flatten() {
                    let mut b = [0u8; 1];
                    let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
                    if (&s).read(&mut b).is_ok_and(|n| n == 1) && b == CLOSE_PLEASE { ctx.send_viewport_cmd(egui::ViewportCommand::Close); }
                    else { focus.store(true, Ordering::SeqCst); }
                    ctx.request_repaint();
                }
            });
        }
        Self {
            remote, pushed: cfg.clone(), accent_applied: cfg.settings.accent, cfg, dirty_since: None, sel: 0,
            search: String::new(), searched: String::new(), search_edit_at: None, results: Default::default(),
            searching: Default::default(), settings_open: false, focus, toast, vol_drag: None,
            vol_hold: None, seek_hold: None, vol_sent: None, search_seq: Default::default(), save_failed: Default::default(),
            seek_drag: None, last_vol: 50.0, confirm_delete: false, confirm_uninstall: false, title_styled: false,
            renaming: false, rename_started: false, tour: None, fake_run: false, tour_hover: None, tour_click: None, tour_scroll: None,
        }
    }

    /// Fire-and-forget POST on a background thread; errors show as a toast.
    fn post(&self, path: &'static str, body: Value) {
        let toast = self.toast.clone();
        std::thread::spawn(move || {
            if let Err(e) = api(path, Some(&body)) { *toast.lock().unwrap() = Some((e, Instant::now())); }
        });
    }
    /// Start a loop. Saves pending edits first, so the engine never starts an outdated version.
    fn start_loop(&mut self, set_id: u64, from: Option<usize>) {
        if self.tour.is_some() { return; }
        self.pushed = self.cfg.clone();
        self.dirty_since = None;
        let (toast, cfg) = (self.toast.clone(), serde_json::to_value(&self.cfg).unwrap_or(Value::Null));
        std::thread::spawn(move || {
            let r = api("/config", Some(&cfg)).and_then(|_| api("/run", Some(&json!({ "action": "start", "set_id": set_id, "from": from }))));
            if let Err(e) = r { *toast.lock().unwrap() = Some((e, Instant::now())); }
        });
    }
    fn cmd(&self, cmd: &str, args: Value) {
        let (toast, remote, body) = (self.toast.clone(), self.remote.clone(), json!({ "cmd": cmd, "args": args }));
        std::thread::spawn(move || match api("/cmd", Some(&body)) {
            // The answer is the new player state: show it now instead of at the next poll.
            Ok(v) => if v["playing"].is_boolean() && v["uri"].is_string() {
                let mut m = remote.lock().unwrap();
                m.player = v;
                m.fetched = Some(Instant::now());
            },
            Err(e) => *toast.lock().unwrap() = Some((e, Instant::now())),
        });
    }
    fn say(&self, msg: impl Into<String>) { *self.toast.lock().unwrap() = Some((msg.into(), Instant::now())); }

    fn run_search(&mut self) {
        let q = self.search.trim().to_string();
        self.search_edit_at = None;
        if q.is_empty() || q == self.searched { return; }
        self.searched = q.clone();
        let (results, searching, toast) = (self.results.clone(), self.searching.clone(), self.toast.clone());
        let (seq, mine) = (self.search_seq.clone(), self.search_seq.fetch_add(1, Ordering::SeqCst) + 1);
        searching.store(true, Ordering::SeqCst);
        std::thread::spawn(move || {
            let r = api("/cmd", Some(&json!({ "cmd": "search", "args": { "query": q, "type": "track", "limit": 20 } })));
            if seq.load(Ordering::SeqCst) != mine { return; }
            match r {
                Ok(Value::Array(a)) => *results.lock().unwrap() = a,
                Ok(_) => results.lock().unwrap().clear(),
                Err(e) => {
                    results.lock().unwrap().clear();
                    // Spotify's technical details go to nobody's benefit in a toast.
                    let msg = if e.starts_with("Search failed") { "No results from Spotify. Try again in a moment.".into() } else { e };
                    *toast.lock().unwrap() = Some((msg, Instant::now()));
                }
            }
            searching.store(false, Ordering::SeqCst);
        });
    }

    fn sync_config(&mut self) {
        if self.tour.is_some() { return; } // tour edits are for screenshots only
        let retry = self.save_failed.load(Ordering::SeqCst) && self.remote.lock().unwrap().engine_ok;
        if retry { self.save_failed.store(false, Ordering::SeqCst); }
        if self.cfg == self.pushed && !retry { self.dirty_since = None; return; }
        let since = *self.dirty_since.get_or_insert_with(Instant::now);
        if since.elapsed() > Duration::from_millis(350) {
            self.pushed = self.cfg.clone();
            self.dirty_since = None;
            let (failed, body) = (self.save_failed.clone(), serde_json::to_value(&self.cfg).unwrap_or(Value::Null));
            std::thread::spawn(move || { if api("/config", Some(&body)).is_err() { failed.store(true, Ordering::SeqCst); } });
        }
    }

    fn new_loop(&mut self) {
        let id = self.cfg.next_id();
        self.cfg.sets.push(LoopSet { id, name: format!("Loop {id}"), ..Default::default() });
        self.sel = self.cfg.sets.len() - 1;
    }

    // ───────────── sidebar ─────────────
    fn sidebar(&mut self, ui: &mut Ui, r: &Remote) {
        let acc = accent(&self.cfg);
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, R, SURFACE);
        let t = ui.input(|i| i.time);
        let mut new_loop = false;
        let mut open_settings = false;
        let mut restart_spotify = false;
        let mut get_access = false;
        let compact = rect.width() < 140.0;
        ui.scope_builder(UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 10.0))), |ui| {
            // header
            if compact {
                ui.vertical_centered(|ui| { if icon_btn(ui, 36.0, Icon::Plus, MUTED, "New loop").clicked() { new_loop = true; } });
            } else { ui.horizontal(|ui| {
                ui.add_space(8.0);
                let (ir, _) = ui.allocate_exact_size(vec2(22.0, 32.0), Sense::hover());
                icons::paint(ui.painter(), Rect::from_center_size(ir.center(), vec2(20.0, 20.0)), Icon::Loop, MUTED);
                ui.label(RichText::new("Your Loops").font(bold(15.0)).color(MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_btn(ui, 32.0, Icon::Plus, MUTED, "New loop").clicked() { new_loop = true; }
                });
            }); }
            ui.add_space(6.0);

            let running_id = r.run["set_id"].as_u64();
            let playing = r.player["playing"] == true;
            let list_h = (ui.available_height() - 52.0).max(60.0);
            egui::ScrollArea::vertical().id_salt("sets").auto_shrink([false, false]).max_height(list_h).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for i in 0..self.cfg.sets.len() {
                    let s = &self.cfg.sets[i];
                    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::click());
                    mark(ui, &format!("set{i}"), row);
                    let selected = i == self.sel;
                    let hv = ui.ctx().animate_bool_with_time(resp.id.with("hv"), resp.hovered(), 0.1);
                    let fill = if selected { white_a(22) } else { white_a((12.0 * hv) as u8) };
                    ui.painter().rect_filled(row, 6, fill);
                    let running = running_id == Some(s.id);
                    if compact {
                        let cv = Rect::from_center_size(row.center(), vec2(48.0, 48.0));
                        cover(ui, cv, s, 4);
                        if running {
                            ui.painter().rect_stroke(cv.expand(3.0), 6.0, Stroke::new(2.0, acc), egui::StrokeKind::Outside);
                        } else if s.schedule.enabled {
                            let b = pos2(cv.right() - 2.0, cv.top() + 2.0);
                            ui.painter().circle_filled(b, 8.0, SURFACE);
                            icons::paint(ui.painter(), Rect::from_center_size(b, vec2(11.0, 11.0)), Icon::Clock, MUTED);
                        }
                        let tip = format!("{}\n{}  ·  {}", s.name, songs(s.items.len()), fmt_minutes(total_minutes(s)));
                        if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked() { self.sel = i; }
                        continue;
                    }
                    let cv = Rect::from_min_size(pos2(row.left() + 8.0, row.center().y - 24.0), vec2(48.0, 48.0));
                    cover(ui, cv, s, 4);
                    let right_w = if running || s.schedule.enabled { 62.0 } else { 8.0 };
                    let tw = row.right() - right_w - (cv.right() + 12.0);
                    let p = ui.painter();
                    text(p, pos2(cv.right() + 12.0, row.center().y - 1.0), Align2::LEFT_BOTTOM, &s.name, bold(14.5), if running { acc } else { Color32::WHITE }, tw);
                    let sub = format!("{}  ·  {}", songs(s.items.len()), fmt_minutes(total_minutes(s)));
                    text(p, pos2(cv.right() + 12.0, row.center().y + 2.0), Align2::LEFT_TOP, &sub, FontId::proportional(12.5), MUTED, tw);
                    if running {
                        let er = Rect::from_center_size(pos2(row.right() - 20.0, row.center().y), vec2(14.0, 14.0));
                        if playing { icons::eq(p, er, acc, t) } else { icons::paint(p, er, Icon::Pause, acc) }
                    } else if s.schedule.enabled {
                        icons::paint(p, Rect::from_center_size(pos2(row.right() - 50.0, row.center().y), vec2(13.0, 13.0)), Icon::Clock, MUTED);
                        text(p, pos2(row.right() - 10.0, row.center().y), Align2::RIGHT_CENTER, s.schedule.time.trim(), FontId::proportional(12.0), MUTED, 40.0);
                    }
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() { self.sel = i; }
                }
                if self.cfg.sets.is_empty() {
                    ui.add_space(12.0);
                    ui.vertical_centered(|ui| { ui.label(RichText::new("No loops yet").color(MUTED)); });
                }
            });

            // footer: connection status + settings
            let foot = Rect::from_min_max(pos2(rect.left() + 8.0, rect.bottom() - 52.0), pos2(rect.right() - 8.0, rect.bottom() - 6.0));
            ui.painter().hline(foot.x_range(), foot.top(), Stroke::new(1.0, white_a(12)));
            let (dot, label) = match (r.engine_ok, r.connected) {
                (false, _) => (Color32::from_rgb(230, 170, 50), "Starting up…"),
                (true, false) => (Color32::from_rgb(230, 170, 50), not_connected_reason(r)),
                (true, true) => (acc, "Connected to Spotify"),
            };
            let gr = if compact {
                ui.painter().circle_filled(pos2(foot.left() + 8.0, foot.center().y), 4.0, dot);
                ui.interact(Rect::from_center_size(pos2(foot.left() + 8.0, foot.center().y), vec2(14.0, 14.0)), egui::Id::unique("status_dot"), Sense::hover()).on_hover_text(label);
                Rect::from_center_size(pos2(foot.right() - 22.0, foot.center().y), vec2(32.0, 32.0))
            } else {
                ui.painter().circle_filled(pos2(foot.left() + 14.0, foot.center().y), 4.0, dot);
                let installed = !matches!(r.patch["status"].as_str(), Some("no_spotify" | "unsupported"));
                let no_access = r.patch["no_access"] == true;
                let closed = r.patch["running"] == false && !no_access;
                let restart = r.engine_ok && !r.connected && self.cfg.settings.spotify_bridge && (!installed || no_access || closed || r.patch["restart_needed"] == true || r.patch["stuck"] == true);
                let lr = text(ui.painter(), pos2(foot.left() + 26.0, foot.center().y), Align2::LEFT_CENTER, label, FontId::proportional(12.5), if restart { Color32::WHITE } else { MUTED }, foot.width() - 70.0);
                if restart {
                    let resp = ui.interact(lr.expand(4.0), egui::Id::unique("restart_spotify"), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(if !installed { "Opens the download page. Spotify Loops connects by itself once it's installed." } else if no_access { NO_ACCESS_HELP } else if closed { "Open Spotify" } else { "Restart Spotify now to connect (your music stops for a few seconds)" });
                    if resp.hovered() { ui.painter().hline(lr.x_range(), lr.bottom() + 1.0, Stroke::new(1.0, Color32::WHITE)); }
                    if resp.clicked() { if !installed { open_path(SPOTIFY_DOWNLOAD); } else if no_access { get_access = true; } else if closed { open_spotify(); } else { restart_spotify = true; } }
                }
                Rect::from_center_size(pos2(foot.right() - 18.0, foot.center().y), vec2(32.0, 32.0))
            };
            if icon_at(ui, gr, egui::Id::unique("gear"), Icon::Gear, MUTED, "Settings", true).clicked() { open_settings = true; }
        });
        if new_loop { self.new_loop(); }
        if open_settings { self.settings_open = true; }
        if get_access { self.post("/patch", json!({ "action": "access" })); }
        if restart_spotify { self.post("/patch", json!({ "action": "apply" })); }
    }

    // ───────────── main editor ─────────────
    fn editor(&mut self, ui: &mut Ui, r: &Remote) {
        let acc = accent(&self.cfg);
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, R, SURFACE);
        if self.cfg.sets.is_empty() {
            let mut make = false;
            ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                ui.add_space(rect.height() * 0.35);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Make your first loop").font(bold(22.0)).color(Color32::WHITE));
                    ui.label(RichText::new("Pick songs, set how long each one repeats, and let it run.").color(MUTED));
                    ui.add_space(10.0);
                    if chip(ui, Some(Icon::Plus), "New loop", Color32::WHITE, BLACK, 40.0).clicked() { make = true; }
                });
            });
            if make { self.new_loop(); }
            return;
        }
        self.sel = self.sel.min(self.cfg.sets.len() - 1);
        let sel = self.sel;
        let running_id = r.run["set_id"].as_u64();
        let current_idx = r.run["item_index"].as_u64().map(|x| x as usize);
        let (run_started, run_ends, run_stop) = (r.run["started_ms"].as_u64(), r.run["ends_at_ms"].as_u64(), r.run["stop_at_ms"].as_u64());
        let player = r.player.clone();
        let playing = player["playing"] == true;
        let t = ui.input(|i| i.time);
        let mut acts: Vec<Act> = vec![];
        let mut delete = false;
        let mut duplicate = false;

        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            let mut area = egui::ScrollArea::vertical().id_salt("editor").auto_shrink([false, false]);
            if let Some(y) = self.tour_scroll { area = area.vertical_scroll_offset(y); }
            area.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let set = &mut self.cfg.sets[sel];
                let is_running = running_id == Some(set.id);
                let col = hue(set.id);
                let w = ui.available_width();
                let top = ui.cursor().min;
                vgradient(ui.painter(), Rect::from_min_size(top, vec2(w, 470.0)), mix(col, BLACK, 0.3), SURFACE);

                // ── hero: cover + name + stats ──
                let cs = (w * 0.3).clamp(128.0, 184.0);
                let (hero, _) = ui.allocate_exact_size(vec2(w, cs + 52.0), Sense::hover());
                let cv = Rect::from_min_size(pos2(hero.left() + 24.0, hero.bottom() - cs), vec2(cs, cs));
                soft_shadow(ui.painter(), cv, 6.0);
                cover(ui, cv, set, 6);
                let text_area = Rect::from_min_max(pos2(cv.right() + 24.0, hero.top() + 16.0), pos2(hero.right() - 24.0, cv.bottom()));
                let mut size = if text_area.width() < 320.0 { 52.0 } else { 72.0 };
                let gw = ui.painter().layout_no_wrap(set.name.clone(), black(size), Color32::WHITE).size().x;
                if gw > text_area.width() - 8.0 { size = (size * (text_area.width() - 8.0) / gw).max(30.0); }
                ui.scope_builder(UiBuilder::new().max_rect(text_area).layout(Layout::bottom_up(Align::Min)), |ui| {
                    let mut stats = format!("{}  ·  {}", songs(set.items.len()), fmt_minutes(total_minutes(set)));
                    if set.schedule.enabled { stats += &format!("  ·  {}", schedule_text(&set.schedule)); }
                    ui.add(egui::Label::new(RichText::new(stats).size(13.5).color(Color32::from_gray(225))).truncate());
                    ui.add_space(6.0);
                    let name_h = size * 1.3;
                    if self.renaming {
                        let te = ui.add(egui::TextEdit::singleline(&mut set.name).id(egui::Id::unique("rename")).font(black(size)).text_color(Color32::WHITE)
                            .frame(egui::Frame::NONE).desired_width(text_area.width()).margin(Margin::ZERO));
                        if !te.has_focus() && !self.rename_started { self.renaming = false; }
                        if self.rename_started { te.request_focus(); self.rename_started = false; }
                        if te.lost_focus() { self.renaming = false; if set.name.trim().is_empty() { set.name = "Untitled loop".into(); } }
                    } else {
                        let (nr, nresp) = ui.allocate_exact_size(vec2(text_area.width(), name_h), Sense::click());
                        let tr = text(ui.painter(), pos2(nr.left(), nr.center().y), Align2::LEFT_CENTER, &set.name, black(size), Color32::WHITE, nr.width());
                        let nresp = nresp.on_hover_cursor(CursorIcon::Text).on_hover_text("Click to rename");
                        if nresp.hovered() {
                            icons::paint(ui.painter(), Rect::from_center_size(pos2((tr.right() + 22.0).min(nr.right() - 10.0), nr.center().y), vec2(18.0, 18.0)), Icon::Pen, MUTED);
                        }
                        if nresp.clicked() { self.renaming = true; self.rename_started = true; }
                        mark(ui, "name", nr);
                    }
                    ui.add_space(2.0);
                    ui.add(egui::Label::new(RichText::new(if is_running { "NOW LOOPING" } else { "LOOP" }).font(bold(12.5)).color(Color32::WHITE)).truncate());
                });

                // ── action row ──
                ui.add_space(20.0);
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    let (pr, presp) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::click());
                    mark(ui, "bigplay", pr);
                    let hv = ui.ctx().animate_bool_with_time(presp.id, presp.hovered(), 0.1);
                    ui.painter().circle_filled(pr.center() + vec2(0.0, 3.0), 28.0 + hv * 1.5, Color32::from_black_alpha(70));
                    ui.painter().circle_filled(pr.center(), 28.0 + hv * 1.5, mix(acc, Color32::WHITE, 0.12 * hv));
                    icons::paint(ui.painter(), Rect::from_center_size(pr.center() + vec2(if is_running { 0.0 } else { 1.5 }, 0.0), vec2(22.0, 22.0)),
                        if is_running { Icon::Stop } else { Icon::Play }, BLACK);
                    let presp = presp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(if is_running { "Stop looping (the song keeps playing)" } else { "Start the loop" });
                    if presp.clicked() { acts.push(if is_running { Act::Stop } else { Act::Start(None) }); }
                    ui.add_space(12.0);
                    let more = icon_btn(ui, 40.0, Icon::More, MUTED, "More options");
                    mark(ui, "more", more.rect);
                    egui::Popup::menu(&more).show(|ui| {
                        ui.set_min_width(170.0);
                        if ui.button("Duplicate loop").clicked() { duplicate = true; }
                        if ui.button(RichText::new("Delete loop").color(DANGER)).clicked() { delete = true; }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(24.0);
                        let has_track = player["uri"].as_str().is_some_and(|u| u.starts_with("spotify:track:"));
                        let already = set.items.iter().any(|i| player["uri"] == i.uri.as_str());
                        let label = if already { "Playing song is in this loop" } else { "Add what's playing" };
                        let add = ui.add_enabled_ui(has_track && !already, |ui| chip(ui, Some(if already { Icon::Check } else { Icon::Plus }), label, white_a(24), Color32::WHITE, 34.0)).inner;
                        let add = add.on_hover_text(player["title"].as_str().map(|t| format!("Now playing: {t}")).unwrap_or_else(|| "Nothing playing".into()));
                        if add.clicked() {
                            set.items.push(Item {
                                uri: player["uri"].as_str().unwrap_or_default().into(),
                                name: player["title"].as_str().unwrap_or_default().into(),
                                artist: player["artist"].as_str().unwrap_or_default().into(),
                                minutes: None,
                                duration_ms: player["duration_ms"].as_u64(),
                                art: player["art"].as_str().map(Into::into),
                            });
                        }
                    });
                });
                ui.add_space(20.0);

                // ── track list ──
                let n = set.items.len();
                let default_min = set.default_minutes;
                // When does each song start? From the running loop, or from the next scheduled start.
                let min_ms = |s: &LoopSet, i: usize| (s.minutes_of(&s.items[i]) * 60_000.0) as u64;
                let mut starts: Vec<Option<u64>> = vec![None; n];
                let mut stop_at: Option<u64> = None;
                if is_running && !set.shuffle_order {
                    if let (Some(cur), Some(st), Some(end)) = (current_idx, run_started, run_ends) {
                        if cur < n {
                            starts[cur] = Some(st);
                            let mut tt = end;
                            for (i, slot) in starts.iter_mut().enumerate().skip(cur + 1) { *slot = Some(tt); tt += min_ms(set, i); }
                            // The list starts over, so songs before this one get their next turn.
                            if set.repeat_list { for i in 0..cur { starts[i] = Some(tt); tt += min_ms(set, i); } }
                        }
                    }
                    stop_at = run_stop;
                } else if !is_running && set.schedule.enabled {
                    if let Some((h, m)) = parse_hhmm(&set.schedule.time) {
                        let base = now_ms() as i64 + ((h as i64 * 60 + m as i64) * 60_000 - local_ms_of_day()).rem_euclid(DAY_MS);
                        let mut tt = base as u64;
                        for (i, slot) in starts.iter_mut().enumerate() { *slot = Some(tt); tt += min_ms(set, i); }
                        stop_at = set.stop_after_hours.map(|hrs| base as u64 + (hrs * 3_600_000.0) as u64);
                    }
                }

                // header row
                let (hr, _) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
                let inner = hr.shrink2(vec2(28.0, 0.0));
                let c = cols(inner.left(), inner.right(), starts.iter().any(Option::is_some));
                let hp = ui.painter();
                let hf = FontId::proportional(12.5);
                let hy = hr.center().y;
                let has_songs = !set.items.is_empty();
                let cr = Rect::from_center_size(pos2((c.time_l + c.time_r) / 2.0, hy), vec2(15.0, 15.0));
                if has_songs {
                text(hp, pos2(c.idx, hy), Align2::CENTER_CENTER, "#", hf.clone(), MUTED, 20.0);
                text(hp, pos2(c.title, hy), Align2::LEFT_CENTER, "Title", hf.clone(), MUTED, 100.0);
                if let Some(sr) = c.starts_r { text(hp, pos2(sr, hy), Align2::RIGHT_CENTER, "Starts", hf.clone(), MUTED, 60.0); }
                if let Some(pr) = c.plays_r { text(hp, pos2(pr, hy), Align2::RIGHT_CENTER, "Plays", hf.clone(), MUTED, 60.0); }
                icons::paint(hp, cr, Icon::Clock, MUTED);
                hp.hline((hr.left() + 16.0)..=(hr.right() - 16.0), hr.bottom() - 1.0, Stroke::new(1.0, white_a(22)));
                }
                if has_songs {
                    ui.interact(cr.expand(6.0), egui::Id::unique("time_hdr"), Sense::hover()).on_hover_text("How long each song repeats");
                }
                ui.add_space(8.0);

                if n == 0 {
                    // First use: say exactly what to do.
                    ui.add_space(8.0);
                    let steps = [
                        ("Add a song", "Search on the right, then press + next to it"),
                        ("Choose how long it repeats", "Each song repeats for 60 minutes. Click its time to change it"),
                        ("Press the green play button", "Songs play in order, each one on repeat until its time is up"),
                    ];
                    for (k, (title, sub)) in steps.into_iter().enumerate() {
                        let (er, _) = ui.allocate_exact_size(vec2(w, 54.0), Sense::hover());
                        let p = ui.painter();
                        let cc = pos2(er.left() + 42.0, er.center().y);
                        p.circle_filled(cc, 14.0, white_a(22));
                        text(p, cc, Align2::CENTER_CENTER, &(k + 1).to_string(), bold(13.5), Color32::WHITE, 28.0);
                        let tw = er.right() - 24.0 - (cc.x + 28.0);
                        text(p, pos2(cc.x + 28.0, cc.y - 1.0), Align2::LEFT_BOTTOM, title, bold(14.5), Color32::WHITE, tw);
                        text(p, pos2(cc.x + 28.0, cc.y + 2.0), Align2::LEFT_TOP, sub, FontId::proportional(13.0), MUTED, tw);
                    }
                }

                for i in 0..n {
                    let current = is_running && current_idx == Some(i);
                    let after_sleep = matches!((starts[i], stop_at), (Some(s), Some(e)) if s >= e);
                    let (row, resp) = ui.allocate_exact_size(vec2(w, 58.0), Sense::click());
                    let bg = row.shrink2(vec2(16.0, 1.0));
                    mark(ui, &format!("row{i}"), bg);
                    let hovered = ui.rect_contains_pointer(bg);
                    let hv = ui.ctx().animate_bool_with_time(resp.id.with("hv"), hovered, 0.1);
                    let fill = if current { white_a((20.0 + 8.0 * hv) as u8) } else { white_a((14.0 * hv) as u8) };
                    ui.painter().rect_filled(bg, 6, fill);
                    let dim = if after_sleep && !hovered { 0.4 } else { 1.0 };
                    let k = |c: Color32| c.gamma_multiply(dim);
                    let cy = row.center().y;
                    let def = default_min;
                    let it = &mut set.items[i];
                    if it.duration_ms.is_none() && player["uri"] == it.uri.as_str() { it.duration_ms = player["duration_ms"].as_u64(); }
                    if it.art.is_none() && player["uri"] == it.uri.as_str() { it.art = player["art"].as_str().map(Into::into); }
                    let mins = it.minutes.unwrap_or(def);
                    let rid = ui.scope_id().with(("row", i));

                    // index / play-from-here / equalizer
                    let ir = Rect::from_center_size(pos2(c.idx, cy), vec2(30.0, 30.0));
                    if hovered {
                        if icon_at(ui, ir, rid.with("play"), Icon::Play, Color32::WHITE, "Start the loop from this song", true).clicked() { acts.push(Act::Start(Some(i))); }
                    } else if current && playing {
                        icons::eq(ui.painter(), Rect::from_center_size(ir.center(), vec2(14.0, 14.0)), acc, t);
                    } else {
                        text(ui.painter(), ir.center(), Align2::CENTER_CENTER, &format!("{}", i + 1), FontId::proportional(14.5), k(if current { acc } else { MUTED }), 30.0);
                    }
                    art(ui, Rect::from_min_size(pos2(c.art, cy - 20.0), vec2(40.0, 40.0)), it.art.as_deref(), 4, i as u64, dim);
                    let title_w = c.title_end - c.title;
                    let p = ui.painter();
                    text(p, pos2(c.title, cy - 1.0), Align2::LEFT_BOTTOM, &it.name, bold(14.5), k(if current { acc } else { Color32::WHITE }), title_w);
                    text(p, pos2(c.title, cy + 2.0), Align2::LEFT_TOP, &it.artist, FontId::proportional(13.0), k(MUTED), title_w);

                    let custom = it.minutes.is_some();
                    if hovered {
                        // actions replace the starts/plays columns while hovered
                        let mut x = c.time_l - 14.0;
                        let mut slot = |ui: &mut Ui, icon: Icon, tip: &str, enabled: bool, key: &str| {
                            let r = Rect::from_center_size(pos2(x - 15.0, cy), vec2(30.0, 30.0));
                            x -= 32.0;
                            icon_at(ui, r, rid.with(key), icon, MUTED, tip, enabled).clicked()
                        };
                        if slot(ui, Icon::Close, "Remove from loop", true, "rm") { acts.push(Act::Remove(i)); }
                        if slot(ui, Icon::Down, "Move down", i + 1 < n, "dn") { acts.push(Act::Down(i)); }
                        if slot(ui, Icon::Up, "Move up", i > 0, "up") { acts.push(Act::Up(i)); }
                        if custom && slot(ui, Icon::Reset, "Use the loop's default time", true, "reset") { it.minutes = None; }
                    } else {
                        let p = ui.painter();
                        if let Some(sr) = c.starts_r {
                            let st = if after_sleep { "after sleep".to_string() } else { starts[i].map(clock).unwrap_or_else(|| if is_running { "played".into() } else { String::new() }) };
                            text(p, pos2(sr, cy), Align2::RIGHT_CENTER, &st, FontId::proportional(13.0), k(if current { acc } else { MUTED }), 80.0);
                        }
                        if let Some(pr) = c.plays_r {
                            let pl = plays(mins, it.duration_ms).map(|p| format!("× {p}")).unwrap_or_else(|| "—".into());
                            text(p, pos2(pr, cy), Align2::RIGHT_CENTER, &pl, FontId::proportional(13.0), k(MUTED), 60.0);
                        }
                    }

                    // minutes pill
                    let tr = Rect::from_min_max(pos2(c.time_l, cy - 14.0), pos2(c.time_r, cy + 14.0));
                    let mut m = mins;
                    let resp_m = ui.scope(|ui| {
                        pill_style(ui, custom.then_some(acc));
                        ui.put(tr, egui::DragValue::new(&mut m).range(0.5..=1440.0).speed(1.0).max_decimals(1).suffix(" min"))
                    }).inner;
                    let tip = match plays(mins, it.duration_ms) {
                        Some(p) => format!("{} song, repeats about {p}× in {}.\nDrag or type to change.{}", fmt_ms(it.duration_ms.unwrap_or(0)), fmt_minutes(mins),
                            if custom { "" } else { "\n(Using the loop's default time.)" }),
                        None => "How long this song repeats. Drag or type to change.".into(),
                    };
                    if resp_m.on_hover_text(tip).changed() { it.minutes = Some(m); }
                    if resp.double_clicked() { acts.push(Act::Start(Some(i))); }
                }
                ui.add_space(36.0);

                // ── settings groups ──
                section(ui, "Playback", |ui| {
                    setting_row(ui, "Time per song", "How long each song repeats, unless it has its own time", true, |ui| {
                        pill_style(ui, None);
                        ui.add_sized([96.0, 28.0], egui::DragValue::new(&mut set.default_minutes).range(0.5..=1440.0).speed(1.0).max_decimals(1).suffix(" min"));
                    });
                    setting_row(ui, "Repeat the list", "Start again from the first song after the last one", false, |ui| { toggle(ui, &mut set.repeat_list, acc); });
                    setting_row(ui, "Shuffle order", "Play the songs in a random order", false, |ui| { toggle(ui, &mut set.shuffle_order, acc); });
                    setting_row(ui, "When it's over", "What Spotify does after the loop ends", false, |ui| {
                        segmented(ui, &mut set.end_action, &[("continue", "Keep playing"), ("pause", "Pause")]);
                    });
                    setting_row(ui, "Fade out", "Lower the volume slowly before stopping", false, |ui| { toggle(ui, &mut set.fade_out, acc); });
                    setting_row(ui, "Volume", "Set Spotify's volume when the loop starts", false, |ui| {
                        let mut on = set.volume.is_some();
                        if toggle(ui, &mut on, acc).changed() { set.volume = on.then_some(40); }
                        if let Some(v) = set.volume.as_mut() {
                            ui.label(RichText::new(format!("{v}%")).color(MUTED));
                            let (br, _) = ui.allocate_exact_size(vec2(120.0, 20.0), Sense::hover());
                            let (_, ptr) = bar_at(ui, br, egui::Id::unique("loopvol"), *v as f32 / 100.0, acc);
                            if let Some(f) = ptr { *v = (f * 100.0).round() as u8; }
                        }
                    });
                    setting_row(ui, "Sleep timer", "Stop the loop after this long", false, |ui| {
                        let mut on = set.stop_after_hours.is_some();
                        if toggle(ui, &mut on, acc).changed() { set.stop_after_hours = on.then_some(8.0); }
                        if let Some(h) = set.stop_after_hours.as_mut() {
                            pill_style(ui, None);
                            ui.add_sized([80.0, 28.0], egui::DragValue::new(h).range(0.25..=48.0).speed(0.25).max_decimals(2)
                                .custom_formatter(|v, _| format!("{}", (v * 100.0).round() / 100.0)).suffix(" h"));
                        }
                    });
                });
                ui.add_space(28.0);

                section(ui, "Schedule", |ui| {
                    let sub = if set.schedule.enabled {
                        next_run(&set.schedule).map(|s| format!("Next: {s}")).unwrap_or_else(|| "Pick a time and at least one day".into())
                    } else { "Start this loop by itself at a set time".into() };
                    setting_row(ui, "Start automatically", &sub, true, |ui| { toggle(ui, &mut set.schedule.enabled, acc); });
                    if set.schedule.enabled {
                        setting_row(ui, "Time", "24-hour clock, like 23:00", false, |ui| {
                            let ok = parse_hhmm(&set.schedule.time).is_some();
                            egui::Frame::new().fill(white_a(16)).corner_radius(14).inner_margin(Margin::symmetric(12, 4))
                                .stroke(if ok { Stroke::NONE } else { Stroke::new(1.0, DANGER) })
                                .show(ui, |ui| {
                                    ui.add_sized([46.0, 22.0], egui::TextEdit::singleline(&mut set.schedule.time).font(bold(15.0)).frame(egui::Frame::NONE)
                                        .align(Align2::CENTER_CENTER).text_color(if ok { Color32::WHITE } else { DANGER }));
                                });
                        });
                        setting_row(ui, "Days", &schedule_text(&set.schedule), false, |ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            for i in (0..7).rev() {
                                let on = set.schedule.days[i];
                                let (dr, dresp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
                                let hv = ui.ctx().animate_bool_with_time(dresp.id, dresp.hovered(), 0.1);
                                let fill = if on { mix(acc, Color32::WHITE, 0.1 * hv) } else { white_a((16.0 + 14.0 * hv) as u8) };
                                ui.painter().circle_filled(dr.center(), 15.0, fill);
                                text(ui.painter(), dr.center(), Align2::CENTER_CENTER, &DAYS[i][..1], bold(12.5), if on { BLACK } else { MUTED }, 30.0);
                                if dresp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(DAYS[i]).clicked() { set.schedule.days[i] = !on; }
                            }
                        });
                        setting_row(ui, "Quick pick", "", false, |ui| {
                            for (label, days) in [("Weekends", [false, false, false, false, false, true, true]), ("Weekdays", [true, true, true, true, true, false, false]), ("Every day", [true; 7])] {
                                let on = set.schedule.days == days;
                                if chip(ui, None, label, if on { Color32::WHITE } else { white_a(16) }, if on { BLACK } else { Color32::WHITE }, 28.0).clicked() {
                                    set.schedule.days = days;
                                }
                            }
                        });
                    }
                });
                ui.add_space(10.0);
                egui::Frame::new().inner_margin(Margin::symmetric(28, 0)).show(ui, |ui| {
                    ui.label(RichText::new(format!("Spotify opens by itself if it's closed, and schedules still work after a restart. Your {COMPUTER} has to be on and awake at that time; it won't fall asleep while a loop runs.")).color(FAINT).size(12.0));
                });
                ui.add_space(32.0);
            });
        });
        mask_corners(ui.painter(), rect, R as f32, BLACK);

        let set_id = self.cfg.sets[sel].id;
        for a in acts {
            match a {
                Act::Stop => self.post("/run", json!({ "action": "stop" })),
                Act::Start(from) => self.start_loop(set_id, from),
                Act::Remove(i) => { self.cfg.sets[sel].items.remove(i); }
                Act::Up(i) => self.cfg.sets[sel].items.swap(i, i - 1),
                Act::Down(i) => self.cfg.sets[sel].items.swap(i, i + 1),
            }
        }
        if duplicate {
            let mut copy = self.cfg.sets[sel].clone();
            copy.id = self.cfg.next_id();
            copy.name += " copy";
            copy.schedule.enabled = false;
            self.cfg.sets.push(copy);
            self.sel = self.cfg.sets.len() - 1;
            self.say("Loop duplicated");
        }
        if delete { self.confirm_delete = true; }
    }

    // ───────────── search panel ─────────────
    fn search_panel(&mut self, ui: &mut Ui) {
        let acc = accent(&self.cfg);
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, R, SURFACE);
        if self.cfg.sets.is_empty() { return; }
        let sel = self.sel.min(self.cfg.sets.len() - 1);
        let mut play: Option<String> = None;
        let mut go = false;
        ui.scope_builder(UiBuilder::new().max_rect(rect.shrink2(vec2(16.0, 18.0))), |ui| {
            ui.label(RichText::new("Add songs").font(bold(20.0)).color(Color32::WHITE));
            let (lr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
            text(ui.painter(), lr.left_center(), Align2::LEFT_CENTER, &format!("to {}", self.cfg.sets[sel].name), FontId::proportional(13.0), MUTED, lr.width());
            ui.add_space(10.0);

            // search field
            let (fr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
            let id = egui::Id::unique("search_box");
            let focused = ui.memory(|m| m.has_focus(id));
            let hov = ui.rect_contains_pointer(fr);
            ui.painter().rect_filled(fr, 21.0, Color32::from_rgb(36, 36, 36));
            if focused || hov { ui.painter().rect_stroke(fr, 21.0, Stroke::new(if focused { 2.0 } else { 1.0 }, if focused { Color32::WHITE } else { white_a(60) }), egui::StrokeKind::Inside); }
            icons::paint(ui.painter(), Rect::from_center_size(pos2(fr.left() + 22.0, fr.center().y), vec2(18.0, 18.0)), Icon::Search, if focused { Color32::WHITE } else { MUTED });
            let te_rect = Rect::from_min_max(pos2(fr.left() + 40.0, fr.center().y - 10.0), pos2(fr.right() - 36.0, fr.center().y + 10.0));
            let te = ui.put(te_rect, egui::TextEdit::singleline(&mut self.search).id(id).hint_text("What do you want to loop?").frame(egui::Frame::NONE).margin(Margin::ZERO));
            if !self.search.is_empty() {
                let xr = Rect::from_center_size(pos2(fr.right() - 20.0, fr.center().y), vec2(26.0, 26.0));
                if icon_at(ui, xr, egui::Id::unique("clear_search"), Icon::Close, MUTED, "Clear", true).clicked() {
                    self.search.clear();
                    self.searched.clear();
                    self.results.lock().unwrap().clear();
                    self.search_seq.fetch_add(1, Ordering::SeqCst); // forget a search still in flight
                    self.searching.store(false, Ordering::SeqCst);
                    self.search_edit_at = None;
                }
            }
            if te.changed() { self.search_edit_at = Some(Instant::now()); }
            if te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) { go = true; }
            ui.add_space(12.0);

            let results = self.results.lock().unwrap().clone();
            let searching = self.searching.load(Ordering::SeqCst) || (self.search_edit_at.is_some() && self.search.trim().chars().count() >= 2);
            if self.search.trim().is_empty() || (results.is_empty() && !searching && self.searched.is_empty()) {
                let (er, _) = ui.allocate_exact_size(vec2(ui.available_width(), 200.0), Sense::hover());
                let p = ui.painter();
                icons::paint(p, Rect::from_center_size(er.center() - vec2(0.0, 40.0), vec2(44.0, 44.0)), Icon::Search, Color32::from_gray(90));
                text(p, er.center() + vec2(0.0, 8.0), Align2::CENTER_CENTER, "Find songs to loop", bold(15.0), Color32::WHITE, er.width());
                text(p, er.center() + vec2(0.0, 30.0), Align2::CENTER_CENTER, "Type a song or artist, then press +", FontId::proportional(13.0), MUTED, er.width());
                return;
            }
            if searching && results.is_empty() {
                ui.vertical_centered(|ui| { ui.add_space(30.0); ui.add(egui::Spinner::new().size(22.0).color(MUTED)); });
                return;
            }
            if results.is_empty() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("No songs found").font(bold(15.0)).color(Color32::WHITE));
                    ui.label(RichText::new("Check the spelling, or try fewer words.").color(MUTED).size(13.0));
                });
                return;
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Songs").font(bold(15.0)).color(Color32::WHITE));
                if searching { ui.add(egui::Spinner::new().size(12.0).color(MUTED)); }
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt("results").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (ri, h) in results.iter().enumerate() {
                    let uri = h["uri"].as_str().unwrap_or_default().to_string();
                    let already = self.cfg.sets[sel].items.iter().any(|i| i.uri == uri);
                    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::click());
                    mark(ui, &format!("res{ri}"), row);
                    let hovered = ui.rect_contains_pointer(row);
                    let hv = ui.ctx().animate_bool_with_time(resp.id.with("hv"), hovered, 0.1);
                    ui.painter().rect_filled(row, 6, white_a((14.0 * hv) as u8));
                    let cy = row.center().y;
                    let ar = Rect::from_min_size(pos2(row.left() + 6.0, cy - 21.0), vec2(42.0, 42.0));
                    art(ui, ar, h["art"].as_str(), 4, ri as u64, 1.0);
                    let rid = egui::Id::unique(("res", &uri));
                    if hovered {
                        ui.painter().rect_filled(ar, 4, Color32::from_black_alpha(130));
                        if icon_at(ui, ar, rid.with("pv"), Icon::Play, Color32::WHITE, "Play now (preview)", true).clicked() { play = Some(uri.clone()); }
                    }
                    let tx = ar.right() + 10.0;
                    let tw = row.right() - 92.0 - tx;
                    let p = ui.painter();
                    text(p, pos2(tx, cy - 1.0), Align2::LEFT_BOTTOM, h["name"].as_str().unwrap_or_default(), bold(14.0), if already { acc } else { Color32::WHITE }, tw);
                    text(p, pos2(tx, cy + 2.0), Align2::LEFT_TOP, h["by"].as_str().unwrap_or_default(), FontId::proportional(12.5), MUTED, tw);
                    if let Some(d) = h["duration_ms"].as_u64() {
                        text(p, pos2(row.right() - 46.0, cy), Align2::RIGHT_CENTER, &fmt_ms(d), FontId::proportional(12.5), MUTED, 50.0);
                    }
                    let br = Rect::from_center_size(pos2(row.right() - 22.0, cy), vec2(30.0, 30.0));
                    let bresp = ui.interact(br, rid.with("add"), if already { Sense::hover() } else { Sense::click() });
                    let bh = ui.ctx().animate_bool_with_time(bresp.id, bresp.hovered(), 0.1);
                    if already {
                        ui.painter().circle_filled(br.center(), 12.0, acc);
                        icons::paint(ui.painter(), Rect::from_center_size(br.center(), vec2(12.0, 12.0)), Icon::Check, BLACK);
                    } else {
                        ui.painter().circle_stroke(br.center(), 11.5 + bh, Stroke::new(1.5, mix(MUTED, Color32::WHITE, bh)));
                        icons::paint(ui.painter(), Rect::from_center_size(br.center(), vec2(11.0, 11.0)), Icon::Plus, mix(MUTED, Color32::WHITE, bh));
                    }
                    let bresp = bresp.on_hover_text(if already { "Already in this loop" } else { "Add to this loop" });
                    if bresp.clicked() || (resp.double_clicked() && !already) {
                        self.cfg.sets[sel].items.push(Item {
                            uri: uri.clone(),
                            name: h["name"].as_str().unwrap_or_default().into(),
                            artist: h["by"].as_str().unwrap_or_default().into(),
                            minutes: None,
                            duration_ms: h["duration_ms"].as_u64(),
                            art: h["art"].as_str().map(Into::into),
                        });
                    }
                }
            });
        });
        if go { self.searched.clear(); self.run_search(); }
        if let Some(u) = play { self.cmd("play", json!({ "uri": u })); }
    }

    // ───────────── now-looping strip ─────────────
    fn run_strip(&mut self, ui: &mut Ui, r: &Remote) {
        let acc = accent(&self.cfg);
        let rect = ui.max_rect();
        let run = &r.run;
        let now = now_ms();
        let col = hue(run["set_id"].as_u64().unwrap_or(0));
        let p = ui.painter().clone();
        hgradient(&p, rect, mix(col, BLACK, 0.35), Color32::from_rgb(24, 24, 24));
        mask_corners(&p, rect, R as f32, BLACK);

        let (start, end) = (run["started_ms"].as_u64().unwrap_or(now), run["ends_at_ms"].as_u64().unwrap_or(now));
        let left = end.saturating_sub(now);
        let frac = if end > start { now.saturating_sub(start) as f32 / (end - start) as f32 } else { 0.0 };
        let dur = run["item"]["duration_ms"].as_u64()
            .or_else(|| (r.player["uri"] == run["item"]["uri"]).then(|| r.player["duration_ms"].as_u64()).flatten())
            .filter(|d| *d > 0);

        // progress ring with "play N of M" inside
        let rc = pos2(rect.left() + 36.0, rect.center().y);
        p.circle_stroke(rc, 20.0, Stroke::new(4.0, white_a(36)));
        let a0 = -FRAC_PI_2;
        let a1 = a0 + TAU * frac.clamp(0.0, 1.0);
        let steps = ((a1 - a0) / TAU * 64.0).ceil().max(1.0) as usize;
        let pts: Vec<Pos2> = (0..=steps).map(|i| { let a = a0 + (a1 - a0) * i as f32 / steps as f32; rc + vec2(a.cos(), a.sin()) * 20.0 }).collect();
        p.add(Shape::line(pts, Stroke::new(4.0, acc)));
        match dur {
            Some(d) => {
                let total = end.saturating_sub(start).div_ceil(d).max(1);
                let nth = (now.saturating_sub(start) / d + 1).min(total);
                text(&p, rc, Align2::CENTER_CENTER, &format!("{nth}/{total}"), bold(if total >= 100 { 9.5 } else { 11.0 }), Color32::WHITE, 36.0);
            }
            None => icons::paint(&p, Rect::from_center_size(rc, vec2(16.0, 16.0)), Icon::Loop, Color32::WHITE),
        }

        // right side: time left + controls
        let mut right_l = rect.right();
        ui.scope_builder(UiBuilder::new().max_rect(rect.shrink2(vec2(14.0, 0.0))).layout(Layout::right_to_left(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if chip(ui, Some(Icon::Stop), "Stop", Color32::WHITE, BLACK, 32.0).on_hover_text("Stop looping (the song keeps playing)").clicked() { self.post("/run", json!({ "action": "stop" })); }
            if chip(ui, Some(Icon::Next), "Next song", white_a(26), Color32::WHITE, 32.0).on_hover_text("Skip to the next song in the loop").clicked() { self.post("/run", json!({ "action": "skip" })); }
            if chip(ui, None, "+30 min", white_a(26), Color32::WHITE, 32.0).on_hover_text("Keep this song going 30 minutes longer").clicked() { self.post("/run", json!({ "action": "extend", "minutes": 30 })); }
            if chip(ui, None, "+10 min", white_a(26), Color32::WHITE, 32.0).on_hover_text("Keep this song going 10 minutes longer").clicked() { self.post("/run", json!({ "action": "extend", "minutes": 10 })); }
            ui.add_space(14.0);
            let (tr, _) = ui.allocate_exact_size(vec2(130.0, 44.0), Sense::hover());
            let big = text(ui.painter(), pos2(tr.right() - 30.0, tr.center().y - 1.0), Align2::RIGHT_BOTTOM, &fmt_ms(left), bold(19.0), Color32::WHITE, 100.0);
            text(ui.painter(), pos2(tr.right(), big.bottom() - 3.0), Align2::RIGHT_BOTTOM, "left", FontId::proportional(12.0), MUTED, 30.0);
            let (line2, c2) = if let Some(n) = run["note"].as_str().filter(|n| !n.is_empty()) {
                (n.to_string(), if n.ends_with('…') { MUTED } else { DANGER })
            } else if run["paused"] == true {
                ("Paused".into(), MUTED)
            } else if let Some(stop) = run["stop_at_ms"].as_u64() {
                (format!("Sleep timer {}", fmt_ms(stop.saturating_sub(now))), MUTED)
            } else {
                ("on this song".into(), MUTED)
            };
            text(ui.painter(), pos2(tr.right(), tr.center().y + 2.0), Align2::RIGHT_TOP, &line2, FontId::proportional(12.0), c2, 160.0);
            right_l = ui.min_rect().left();
        });

        // left text
        let tx = rect.left() + 70.0;
        let tw = (right_l - 20.0 - tx).max(60.0);
        let top = format!("{}  ·  song {} of {}", run["set_name"].as_str().unwrap_or(""), run["pos"].as_u64().unwrap_or(0) + 1, run["total"].as_u64().unwrap_or(0));
        let l1 = text(&p, pos2(tx, rect.center().y - 2.0), Align2::LEFT_BOTTOM, "LOOPING", bold(11.0), acc, 80.0);
        text(&p, pos2(l1.right() + 8.0, rect.center().y - 2.0), Align2::LEFT_BOTTOM, &top, FontId::proportional(12.5), MUTED, tw - l1.width() - 8.0);
        text(&p, pos2(tx, rect.center().y + 1.0), Align2::LEFT_TOP, run["item"]["name"].as_str().unwrap_or(""), bold(15.5), Color32::WHITE, tw);
    }

    // ───────────── player bar ─────────────
    fn player_bar(&mut self, ui: &mut Ui, r: &Remote) {
        let acc = accent(&self.cfg);
        let rect = ui.max_rect();
        ui.allocate_rect(rect, Sense::hover());
        let p = &r.player;
        let playing = p["playing"] == true;
        let side = (rect.width() * 0.3).clamp(240.0, 400.0);
        let cy = rect.center().y;

        // left: art + title + like
        let ar = Rect::from_min_size(pos2(rect.left(), cy - 28.0), vec2(56.0, 56.0));
        art(ui, ar, p["art"].as_str(), 4, 0, 1.0);
        let tx = ar.right() + 14.0;
        let tw = side - (tx - rect.left()) - 44.0;
        let title = p["title"].as_str().unwrap_or(if r.connected { "Nothing playing" } else { "Spotify not connected" });
        let pt = ui.painter().clone();
        let t1 = text(&pt, pos2(tx, cy - 1.0), Align2::LEFT_BOTTOM, title, bold(14.0), Color32::WHITE, tw);
        let t2 = text(&pt, pos2(tx, cy + 2.0), Align2::LEFT_TOP, p["artist"].as_str().unwrap_or(""), FontId::proportional(12.5), MUTED, tw);
        if p["uri"].as_str().is_some() {
            let liked = p["liked"] == true;
            let hr = Rect::from_center_size(pos2(t1.right().max(t2.right()) + 24.0, cy), vec2(30.0, 30.0));
            if icon_at(ui, hr, egui::Id::unique("like"), if liked { Icon::HeartFill } else { Icon::Heart }, if liked { acc } else { MUTED },
                if liked { "Remove from Liked Songs" } else { "Save to Liked Songs" }, true).clicked() {
                self.cmd("like", json!({ "on": !liked }));
            }
        }

        // middle: transport + seek bar
        let cx = rect.center().x;
        let by = cy - 12.0;
        let shuffle = p["shuffle"] == true;
        let sr = Rect::from_center_size(pos2(cx - 92.0, by), vec2(32.0, 32.0));
        if icon_at(ui, sr, egui::Id::unique("shuf"), Icon::Shuffle, if shuffle { acc } else { MUTED }, "Shuffle", true).clicked() { self.cmd("shuffle", json!({ "on": !shuffle })); }
        if shuffle { ui.painter().circle_filled(pos2(sr.center().x, sr.bottom() + 1.0), 2.0, acc); }
        if icon_at(ui, Rect::from_center_size(pos2(cx - 46.0, by), vec2(32.0, 32.0)), egui::Id::unique("prev"), Icon::Prev, MUTED, "Previous", true).clicked() { self.cmd("previous", json!({})); }
        let pr = Rect::from_center_size(pos2(cx, by), vec2(36.0, 36.0));
        let presp = ui.interact(pr, egui::Id::unique("pp"), Sense::click());
        let hv = ui.ctx().animate_bool_with_time(presp.id, presp.hovered(), 0.1);
        ui.painter().circle_filled(pr.center(), 17.0 + hv, Color32::WHITE);
        icons::paint(ui.painter(), Rect::from_center_size(pr.center() + vec2(if playing { 0.0 } else { 1.0 }, 0.0), vec2(15.0, 15.0)), if playing { Icon::Pause } else { Icon::Play }, BLACK);
        if presp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(if playing { "Pause (Space)" } else { "Play (Space)" }).clicked() { self.cmd("toggle", json!({})); }
        if icon_at(ui, Rect::from_center_size(pos2(cx + 46.0, by), vec2(32.0, 32.0)), egui::Id::unique("next"), Icon::Next, MUTED, "Next", true).clicked() { self.cmd("next", json!({})); }
        let rep = p["repeat"].as_str().unwrap_or("off").to_string();
        let (ri, rc, next, tip) = match rep.as_str() {
            "track" => (Icon::RepeatOne, acc, "off", "Repeat: this song"),
            "context" => (Icon::Repeat, acc, "track", "Repeat: on"),
            _ => (Icon::Repeat, MUTED, "context", "Repeat: off"),
        };
        let rr = Rect::from_center_size(pos2(cx + 92.0, by), vec2(32.0, 32.0));
        if icon_at(ui, rr, egui::Id::unique("rep"), ri, rc, tip, true).clicked() { self.cmd("repeat", json!({ "mode": next })); }
        if rep != "off" { ui.painter().circle_filled(pos2(rr.center().x, rr.bottom() + 1.0), 2.0, acc); }

        let dur = p["duration_ms"].as_f64().unwrap_or(0.0) as f32;
        let mut pos = p["position_ms"].as_f64().unwrap_or(0.0) as f32;
        if let Some((ms, at)) = self.seek_hold {
            if at.elapsed() > Duration::from_millis(2500) || (pos - ms).abs() < 2500.0 { self.seek_hold = None; } else { pos = ms; }
        }
        if playing { if let Some(t) = r.fetched { pos += t.elapsed().as_millis() as f32; } }
        pos = pos.min(dur);
        let sw = (rect.width() - side * 2.0 - 100.0).clamp(160.0, 620.0);
        let sy = cy + 18.0;
        let srect = Rect::from_center_size(pos2(cx, sy), vec2(sw, 14.0));
        let (sresp, ptr) = bar_at(ui, srect, egui::Id::unique("seek"), if dur > 0.0 { pos / dur } else { 0.0 }, acc);
        if let Some(f) = ptr { self.seek_drag = Some(f * dur); }
        if sresp.drag_stopped() || sresp.clicked() {
            if let Some(ms) = self.seek_drag.take() { self.seek_hold = Some((ms, Instant::now())); self.cmd("seek", json!({ "seconds": ms / 1000.0 })); }
        }
        let shown = self.seek_drag.unwrap_or(pos);
        let tf = FontId::proportional(11.5);
        text(ui.painter(), pos2(srect.left() - 10.0, sy), Align2::RIGHT_CENTER, &fmt_ms(shown as u64), tf.clone(), MUTED, 50.0);
        text(ui.painter(), pos2(srect.right() + 10.0, sy), Align2::LEFT_CENTER, &fmt_ms(dur as u64), tf, MUTED, 50.0);

        // right: volume
        let mut vol = p["volume"].as_f64().unwrap_or(0.0) as f32;
        if let Some((v, at)) = self.vol_hold {
            if at.elapsed() > Duration::from_millis(2500) || (vol - v).abs() < 1.5 { self.vol_hold = None; } else { vol = v; }
        }
        vol = self.vol_drag.unwrap_or(vol);
        let vr = Rect::from_min_max(pos2(rect.right() - 110.0, cy - 8.0), pos2(rect.right() - 4.0, cy + 8.0));
        let (vresp, vptr) = bar_at(ui, vr, egui::Id::unique("vol"), vol / 100.0, acc);
        if let Some(f) = vptr {
            let v = f * 100.0;
            // Hear the change while dragging, not only after letting go.
            if self.vol_drag.is_some_and(|o| (o - v).abs() >= 1.0) && self.vol_sent.is_none_or(|t| t.elapsed() > Duration::from_millis(150)) {
                self.vol_sent = Some(Instant::now());
                self.cmd("volume", json!({ "percent": v.round() }));
            }
            self.vol_drag = Some(v);
        }
        if vresp.drag_stopped() || vresp.clicked() {
            if let Some(v) = self.vol_drag.take() { self.vol_hold = Some((v, Instant::now())); self.cmd("volume", json!({ "percent": v.round() })); }
        }
        let vi = if vol < 1.0 { Icon::Mute } else if vol < 50.0 { Icon::VolumeLow } else { Icon::Volume };
        let vir = Rect::from_center_size(pos2(vr.left() - 20.0, cy), vec2(30.0, 30.0));
        if icon_at(ui, vir, egui::Id::unique("mute"), vi, MUTED, if vol < 1.0 { "Unmute" } else { "Mute" }, true).clicked() {
            if vol >= 1.0 { self.last_vol = vol; self.cmd("volume", json!({ "percent": 0 })); } else { self.cmd("volume", json!({ "percent": self.last_vol.round() })); }
        }
    }

    // ───────────── dialogs ─────────────
    fn dialog_frame() -> egui::Frame {
        egui::Frame::new().fill(Color32::from_rgb(34, 34, 34)).corner_radius(12).inner_margin(Margin::same(24)).stroke(Stroke::new(1.0, white_a(14)))
    }

    fn settings_modal(&mut self, ctx: &egui::Context, r: &Remote) {
        let acc = accent(&self.cfg);
        let mut close = false;
        let mut quit = false;
        let mut uninstall = false;
        let resp = egui::Modal::new(egui::Id::unique("settings")).frame(Self::dialog_frame()).backdrop_color(Color32::from_black_alpha(170)).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Settings").font(bold(22.0)).color(Color32::WHITE));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| { if icon_btn(ui, 32.0, Icon::Close, MUTED, "Close").clicked() { close = true; } });
            });
            ui.add_space(8.0);
            let s = &mut self.cfg.settings;
            setting_row(ui, "Open with Spotify", "Show this window when Spotify starts", true, |ui| { toggle(ui, &mut s.open_with_spotify, acc); });
            setting_row(ui, AUTOSTART_LABEL, "Keeps schedules working after a restart", false, |ui| { toggle(ui, &mut s.start_with_windows, acc); });
            setting_row(ui, "Accent color", "", false, |ui| {
                ui.scope(|ui| {
                    ui.spacing_mut().interact_size = vec2(22.0, 22.0);
                    let ws = &mut ui.visuals_mut().widgets;
                    ws.inactive.corner_radius = CornerRadius::same(11);
                    ws.hovered.corner_radius = CornerRadius::same(11);
                    ui.color_edit_button_srgb(&mut s.accent).on_hover_text("Pick any color");
                });
                ui.label(RichText::new("Custom").color(MUTED).size(12.5));
                for c in [[234, 179, 8], [249, 115, 22], [236, 72, 153], [59, 130, 246], [168, 85, 247], [30, 215, 96]] {
                    let (rect, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                    ui.painter().circle_filled(rect.center(), 9.5, Color32::from_rgb(c[0], c[1], c[2]));
                    if s.accent == c { ui.painter().circle_stroke(rect.center(), 11.5, Stroke::new(2.0, Color32::WHITE)); }
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() { s.accent = c; }
                }
            });
            let was_on = s.spotify_bridge;
            let sub = if r.connected { "Connected".to_string() } else if !s.spotify_bridge { "Off. Loops can't play until this is on".to_string() } else { not_connected_reason(r).to_string() };
            setting_row(ui, "Connect to Spotify", &sub, false, |ui| { toggle(ui, &mut s.spotify_bridge, acc); });
            let now_on = s.spotify_bridge;
            if was_on != now_on {
                // Turning it off takes the script back out of Spotify (Spotify restarts once).
                self.post("/patch", json!({ "action": if now_on { "apply" } else { "remove" } }));
            }
            if let Some(e) = r.patch["error"].as_str() {
                ui.label(RichText::new(format!("Couldn't set up Spotify: {e}")).color(DANGER).size(12.5));
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(concat!("Version ", env!("CARGO_PKG_VERSION"), "  ·  Free and open source")).color(MUTED).size(12.5));
                if ui.link(RichText::new("See the code and help").size(12.5)).on_hover_text("Opens github.com/ohhamzaa/spotify-loops").clicked() {
                    open_path("https://github.com/ohhamzaa/spotify-loops");
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if chip(ui, None, "Open saved loops folder", white_a(20), Color32::WHITE, 32.0).clicked() { open_path(data_dir()); }
                if chip(ui, None, "Quit completely", white_a(10), DANGER, 32.0)
                    .on_hover_text("Closing the window keeps loops and schedules going. This stops everything until you open the app again.").clicked() { quit = true; }
                if chip(ui, None, "Uninstall", white_a(10), MUTED, 32.0).clicked() { uninstall = true; }
            });
        });
        if close || resp.should_close() { self.settings_open = false; }
        if uninstall { self.confirm_uninstall = true; self.settings_open = false; }
        if quit {
            let _ = api("/quit", Some(&json!({})));
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn uninstall_modal(&mut self, ctx: &egui::Context) {
        let (mut close, mut go) = (false, false);
        let resp = egui::Modal::new(egui::Id::unique("uninstall")).frame(Self::dialog_frame()).backdrop_color(Color32::from_black_alpha(170)).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(RichText::new("Uninstall Spotify Loops?").font(bold(20.0)).color(Color32::WHITE));
            ui.add_space(4.0);
            ui.label(RichText::new("Spotify goes back to normal (it restarts if it's open). Your saved loops are kept in case you reinstall.").color(MUTED));
            ui.add_space(18.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if chip(ui, None, "Uninstall", DANGER, BLACK, 36.0).clicked() { go = true; }
                if chip(ui, None, "Cancel", Color32::TRANSPARENT, Color32::WHITE, 36.0).clicked() { close = true; }
            });
        });
        if go { spawn_self(&["--uninstall", "--yes"]); }
        if go || close || resp.should_close() { self.confirm_uninstall = false; }
    }

    fn delete_modal(&mut self, ctx: &egui::Context) {
        let Some(set) = self.cfg.sets.get(self.sel) else { self.confirm_delete = false; return; };
        let name = set.name.clone();
        let mut close = false;
        let mut confirm = false;
        let resp = egui::Modal::new(egui::Id::unique("delete")).frame(Self::dialog_frame()).backdrop_color(Color32::from_black_alpha(170)).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(RichText::new(format!("Delete “{name}”?")).font(bold(20.0)).color(Color32::WHITE));
            ui.add_space(4.0);
            ui.label(RichText::new("This removes the loop and its song list. Your Spotify library isn't touched.").color(MUTED));
            ui.add_space(18.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if chip(ui, None, "Delete", DANGER, BLACK, 36.0).clicked() { confirm = true; }
                if chip(ui, None, "Cancel", Color32::TRANSPARENT, Color32::WHITE, 36.0).clicked() { close = true; }
            });
        });
        if confirm {
            self.cfg.sets.remove(self.sel);
            self.sel = self.sel.saturating_sub(1);
            self.say(format!("Deleted “{name}”"));
        }
        if confirm || close || resp.should_close() { self.confirm_delete = false; }
    }
}

impl eframe::App for App {
    /// Closing the window right after an edit must not lose it.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let unsaved = self.cfg != self.pushed || self.save_failed.load(Ordering::SeqCst);
        if self.tour.is_none() && unsaved { let _ = api("/config", Some(&serde_json::to_value(&self.cfg).unwrap_or(Value::Null))); }
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.tour.is_none() { return; }
        raw.focused = true;
        if let Some(p) = self.tour_click.take() {
            for pressed in [true, false] {
                raw.events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
            }
        }
        if let Some(p) = self.tour_hover { raw.events.push(egui::Event::PointerMoved(p)); }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        if !self.title_styled { self.title_styled = style_title_bar(TITLE); }
        if self.focus.swap(false, Ordering::SeqCst) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if self.cfg.settings.accent != self.accent_applied {
            apply_theme(ctx, accent(&self.cfg));
            self.accent_applied = self.cfg.settings.accent;
        }
        if self.search_edit_at.is_some_and(|t| t.elapsed() > Duration::from_millis(450)) && self.search.trim().chars().count() >= 2 {
            self.run_search();
        }
        let mut r = self.remote.lock().unwrap().clone();
        if self.fake_run {
            if let Some(s) = self.cfg.sets.first() {
                let now = now_ms();
                let i = 1.min(s.items.len().saturating_sub(1));
                r.run = json!({ "set_id": s.id, "set_name": s.name, "item_index": i, "pos": i, "total": s.items.len(),
                    "item": s.items.get(i), "started_ms": now - 1_234_000, "ends_at_ms": now + 2_366_000, "stop_at_ms": now + 25_000_000 });
                r.player["playing"] = json!(true);
            }
        }
        let running = !r.run.is_null();
        if self.tour.is_none() && !self.settings_open && !self.confirm_delete && ctx.memory(|m| m.focused().is_none()) && ctx.input(|i| i.key_pressed(egui::Key::Space)) {
            self.cmd("toggle", json!({}));
        }

        egui::Panel::bottom("player").exact_size(84.0).frame(egui::Frame::new().fill(BLACK).inner_margin(Margin::symmetric(16, 8))).show(ui, |ui| self.player_bar(ui, &r));
        if running {
            egui::Panel::bottom("run").exact_size(68.0).frame(egui::Frame::new().fill(BLACK).inner_margin(Margin { left: 8, right: 8, top: 0, bottom: 0 }))
                .show(ui, |ui| self.run_strip(ui, &r));
        }
        let win_w = ctx.content_rect().width();
        egui::Panel::left("sets").resizable(false).exact_size(if win_w < 1100.0 { 88.0 } else { 288.0 })
            .frame(egui::Frame::new().fill(BLACK).inner_margin(Margin { left: 8, right: 0, top: 8, bottom: 8 })).show(ui, |ui| self.sidebar(ui, &r));
        egui::Panel::right("search").resizable(false).exact_size(if win_w < 1100.0 { 300.0 } else { 330.0 })
            .frame(egui::Frame::new().fill(BLACK).inner_margin(Margin { left: 0, right: 8, top: 8, bottom: 8 })).show(ui, |ui| self.search_panel(ui));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BLACK).inner_margin(Margin::same(8))).show(ui, |ui| self.editor(ui, &r));

        if self.settings_open { self.settings_modal(ctx, &r); }
        if self.confirm_delete { self.delete_modal(ctx); }
        if self.confirm_uninstall { self.uninstall_modal(ctx); }

        // toast (fades in/out)
        let toast = self.toast.lock().unwrap().clone();
        let mut toast_live = false;
        if let Some((msg, at)) = toast {
            let e = at.elapsed().as_secs_f32();
            if e < 4.0 {
                toast_live = true;
                let a = (e / 0.15).min(1.0).min((4.0 - e) / 0.4);
                let lift = if running { 84.0 + 68.0 } else { 84.0 };
                egui::Area::new(egui::Id::unique("toast")).order(egui::Order::Foreground).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -lift - 16.0)).show(ctx, |ui| {
                    ui.set_opacity(a);
                    egui::Frame::new().fill(Color32::WHITE).corner_radius(20).inner_margin(Margin::symmetric(18, 10)).show(ui, |ui| {
                        ui.label(RichText::new(msg).font(bold(13.5)).color(BLACK));
                    });
                });
            } else {
                *self.toast.lock().unwrap() = None;
            }
        }

        self.sync_config();
        if self.tour.is_some() { self.tour_tick(ctx); ctx.request_repaint(); }
        let focused = ctx.input(|i| i.focused);
        let playing = r.player["playing"] == true;
        let ms = if toast_live { 16 } else if focused && running && playing { 66 } else if playing || running { 250 } else { 1000 };
        ctx.request_repaint_after(Duration::from_millis(ms));
    }
}

// ───────────── --tour <dir>: drive the UI through every state and screenshot each one ─────────────
// Used to check the design without touching the real mouse. Nothing is saved or sent to Spotify.

struct Tour { dir: std::path::PathBuf, step: usize, frames: u32, busy: Arc<AtomicBool> }

#[derive(Clone, Copy)]
enum Poke { Nothing, Hover(&'static str), Click(&'static str) }

const TOUR: &[(&str, Poke)] = &[
    ("overview", Poke::Nothing),
    ("row_hover", Poke::Hover("row1")),
    ("row_custom_hover", Poke::Hover("row2")),
    ("running", Poke::Nothing),
    ("running_row_hover", Poke::Hover("row1")),
    ("sidebar_hover", Poke::Hover("set1")),
    ("play_hover", Poke::Hover("bigplay")),
    ("more_menu", Poke::Click("more")),
    ("name_hover", Poke::Hover("name")),
    ("rename", Poke::Nothing),
    ("search", Poke::Hover("res1")),
    ("scrolled_mid", Poke::Nothing),
    ("scrolled_bottom", Poke::Nothing),
    ("settings", Poke::Nothing),
    ("delete", Poke::Nothing),
    ("empty_loop", Poke::Nothing),
    ("toast", Poke::Nothing),
    ("narrow", Poke::Nothing),
    ("narrow_scrolled", Poke::Nothing),
];

/// Demo loops built from real search results (so art + Arabic titles show up).
fn tour_config(mut cfg: Config) -> Config {
    let find = |q: &str, n: usize| -> Vec<Item> {
        api("/cmd", Some(&json!({ "cmd": "search", "args": { "query": q, "type": "track", "limit": n } }))).ok()
            .and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().map(|h| Item {
                uri: h["uri"].as_str().unwrap_or_default().into(), name: h["name"].as_str().unwrap_or_default().into(),
                artist: h["by"].as_str().unwrap_or_default().into(), minutes: None, duration_ms: h["duration_ms"].as_u64(),
                art: h["art"].as_str().map(Into::into),
            }).collect()
    };
    let mut night = find("Karim Osama", 4);
    night.extend(find("Mousv", 3));
    if night.len() < 3 { return cfg; }
    night[2].minutes = Some(90.0);
    let mut sched = Schedule { enabled: true, time: "23:00".into(), ..Default::default() };
    sched.days = [true, true, true, true, true, false, false];
    cfg.sets = vec![
        LoopSet { id: 1, name: "Night".into(), items: night, schedule: sched, stop_after_hours: Some(8.0), volume: Some(40), ..Default::default() },
        LoopSet { id: 2, name: "Gym — heavy rotation".into(), items: find("Husayn", 3), ..Default::default() },
        LoopSet { id: 3, name: "مذاكرة Study".into(), ..Default::default() },
    ];
    cfg
}

impl App {
    fn tour_tick(&mut self, ctx: &egui::Context) {
        let Some(t) = self.tour.as_mut() else { return };
        if t.busy.load(Ordering::SeqCst) { return; }
        let Some(&(name, poke)) = TOUR.get(t.step) else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        t.frames += 1;
        let (step, frames) = (t.step, t.frames);
        if frames == 1 {
            // reset, then set up this step's state
            egui::Popup::close_all(ctx);
            self.settings_open = false;
            self.confirm_delete = false;
            self.renaming = false;
            self.fake_run = false;
            self.tour_scroll = Some(0.0);
            self.tour_hover = Some(pos2(-50.0, -50.0));
            self.sel = 0;
            let size = if name.starts_with("narrow") { vec2(940.0, 620.0) } else { vec2(1200.0, 800.0) };
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            match name {
                "running" | "running_row_hover" | "toast" | "narrow" | "narrow_scrolled" => self.fake_run = true,
                "rename" => { self.renaming = true; self.rename_started = true; }
                "search" => { self.search = "Karim Osama".into(); self.searched.clear(); self.run_search(); }
                "scrolled_mid" => self.tour_scroll = Some(420.0),
                "scrolled_bottom" => self.tour_scroll = Some(980.0),
                "settings" => self.settings_open = true,
                "delete" => self.confirm_delete = true,
                "empty_loop" => self.sel = 2,
                _ => {}
            }
            if name == "narrow_scrolled" { self.tour_scroll = Some(420.0); }
            if name == "toast" { self.say("Loop duplicated"); }
            if name != "search" { self.search.clear(); self.searched.clear(); self.results.lock().unwrap().clear(); }
        }
        if frames == if name == "search" { 300 } else { 4 } {
            match poke {
                Poke::Hover(m) => self.tour_hover = marked(ctx, m).map(|r| r.center()),
                Poke::Click(m) => { self.tour_click = marked(ctx, m).map(|r| r.center()); self.tour_hover = self.tour_click; }
                Poke::Nothing => {}
            }
        }
        let wait = if step == 0 { 150 } else if name == "search" { 330 } else { 45 };
        if frames >= wait {
            let t = self.tour.as_mut().unwrap();
            let path = t.dir.join(format!("{step:02}_{name}.png"));
            let busy = t.busy.clone();
            busy.store(true, Ordering::SeqCst);
            t.step += 1;
            t.frames = 0;
            let ctx2 = ctx.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                let buf: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
                let _ = image::save_buffer(&path, &buf, img.resolution()[0] as u32, img.resolution()[1] as u32, image::ExtendedColorType::Rgba8);
                busy.store(false, Ordering::SeqCst);
                ctx2.request_repaint();
            })));
        }
    }
}
