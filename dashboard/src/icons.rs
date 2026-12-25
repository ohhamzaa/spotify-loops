//! Vector icons painted with egui shapes: crisp at any size, no icon font, no image files.
use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use std::f32::consts::{PI, TAU};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Icon {
    Play, Pause, Next, Prev, Stop, Shuffle, Repeat, RepeatOne, Heart, HeartFill, Volume, VolumeLow, Mute,
    Plus, Close, Up, Down, Check, More, Search, Clock, Note, Loop, Reset, Gear, Pen,
}

fn arc(c: Pos2, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    let n = ((a1 - a0).abs() / TAU * 48.0).ceil().max(4.0) as usize;
    (0..=n).map(|i| { let a = a0 + (a1 - a0) * i as f32 / n as f32; pos2(c.x + r * a.cos(), c.y + r * a.sin()) }).collect()
}

/// Arrowhead at `tip`, pointing along `dir` (unit-ish vector).
fn head(p: &Painter, tip: Pos2, dir: eframe::egui::Vec2, len: f32, st: Stroke) {
    let d = dir.normalized();
    let n = vec2(-d.y, d.x);
    p.add(Shape::line(vec![tip - d * len + n * len * 0.8, tip, tip - d * len - n * len * 0.8], st));
}

pub fn paint(p: &Painter, r: Rect, icon: Icon, c: Color32) {
    use Icon::*;
    let s = r.width().min(r.height());
    let r = Rect::from_center_size(r.center(), vec2(s, s));
    let w = (s * 0.095).max(1.3);
    let st = Stroke::new(w, c);
    let at = |x: f32, y: f32| pos2(r.left() + x * s, r.top() + y * s);
    let tri = |pts: Vec<Pos2>| { p.add(Shape::convex_polygon(pts, c, Stroke::new(s * 0.03, c))); };
    match icon {
        Play => tri(vec![at(0.27, 0.15), at(0.85, 0.5), at(0.27, 0.85)]),
        Pause => {
            p.rect_filled(Rect::from_min_max(at(0.24, 0.16), at(0.42, 0.84)), s * 0.04, c);
            p.rect_filled(Rect::from_min_max(at(0.58, 0.16), at(0.76, 0.84)), s * 0.04, c);
        }
        Next => {
            tri(vec![at(0.18, 0.18), at(0.68, 0.5), at(0.18, 0.82)]);
            p.rect_filled(Rect::from_min_max(at(0.7, 0.18), at(0.82, 0.82)), s * 0.03, c);
        }
        Prev => {
            tri(vec![at(0.82, 0.18), at(0.32, 0.5), at(0.82, 0.82)]);
            p.rect_filled(Rect::from_min_max(at(0.18, 0.18), at(0.3, 0.82)), s * 0.03, c);
        }
        Stop => { p.rect_filled(Rect::from_min_max(at(0.22, 0.22), at(0.78, 0.78)), s * 0.08, c); }
        Shuffle => {
            p.add(Shape::line(vec![at(0.1, 0.3), at(0.32, 0.3), at(0.62, 0.7), at(0.86, 0.7)], st));
            p.add(Shape::line(vec![at(0.1, 0.7), at(0.32, 0.7), at(0.62, 0.3), at(0.86, 0.3)], st));
            head(p, at(0.88, 0.3), vec2(1.0, 0.0), s * 0.13, st);
            head(p, at(0.88, 0.7), vec2(1.0, 0.0), s * 0.13, st);
        }
        Repeat | RepeatOne => {
            p.add(Shape::line(vec![at(0.14, 0.6), at(0.14, 0.3), at(0.82, 0.3)], st));
            p.add(Shape::line(vec![at(0.86, 0.4), at(0.86, 0.7), at(0.18, 0.7)], st));
            head(p, at(0.84, 0.3), vec2(1.0, 0.0), s * 0.13, st);
            head(p, at(0.16, 0.7), vec2(-1.0, 0.0), s * 0.13, st);
            if icon == RepeatOne {
                p.circle_filled(at(0.5, 0.5), s * 0.17, c);
                p.add(Shape::line(vec![at(0.46, 0.45), at(0.52, 0.41), at(0.52, 0.6)], Stroke::new(w * 0.8, Color32::BLACK)));
            }
        }
        Heart | HeartFill => {
            // Classic heart curve, split into two convex halves for filling.
            let pt = |t: f32| {
                let x = 16.0 * t.sin().powi(3);
                let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
                pos2(r.center().x + x / 34.0 * s, r.center().y - y / 34.0 * s + s * 0.04)
            };
            let pts: Vec<Pos2> = (0..=64).map(|i| pt(i as f32 / 64.0 * TAU)).collect();
            if icon == HeartFill {
                let right: Vec<Pos2> = pts[0..=32].to_vec();
                let left: Vec<Pos2> = pts[32..=64].to_vec();
                p.add(Shape::convex_polygon(right, c, Stroke::NONE));
                p.add(Shape::convex_polygon(left, c, Stroke::NONE));
            } else {
                // Points bunch up at the notch and the tip, which makes the outline shoot out spikes there:
                // draw each half without the bunched points and join them with a round dot.
                for half in [&pts[0..=32], &pts[32..=64]] {
                    let (a, b) = (half[0], half[32]);
                    let mut l = vec![a];
                    l.extend(half.iter().filter(|q| q.distance(a) > s * 0.07 && q.distance(b) > s * 0.07));
                    l.push(b);
                    p.add(Shape::line(l, st));
                }
                for q in [pts[0], pts[32]] { p.circle_filled(q, w * 0.5, c); }
            }
        }
        Volume | VolumeLow | Mute => {
            tri(vec![at(0.1, 0.37), at(0.26, 0.37), at(0.46, 0.18), at(0.46, 0.82), at(0.26, 0.63), at(0.1, 0.63)]);
            match icon {
                Mute => {
                    p.line_segment([at(0.6, 0.38), at(0.84, 0.62)], st);
                    p.line_segment([at(0.84, 0.38), at(0.6, 0.62)], st);
                }
                _ => {
                    p.add(Shape::line(arc(at(0.46, 0.5), s * 0.17, -PI / 4.0, PI / 4.0), st));
                    if icon == Volume { p.add(Shape::line(arc(at(0.46, 0.5), s * 0.33, -PI / 3.5, PI / 3.5), st)); }
                }
            }
        }
        Plus => {
            p.line_segment([at(0.5, 0.2), at(0.5, 0.8)], st);
            p.line_segment([at(0.2, 0.5), at(0.8, 0.5)], st);
        }
        Close => {
            p.line_segment([at(0.26, 0.26), at(0.74, 0.74)], st);
            p.line_segment([at(0.74, 0.26), at(0.26, 0.74)], st);
        }
        Up => { p.add(Shape::line(vec![at(0.24, 0.64), at(0.5, 0.36), at(0.76, 0.64)], st)); }
        Down => { p.add(Shape::line(vec![at(0.24, 0.36), at(0.5, 0.64), at(0.76, 0.36)], st)); }
        Check => { p.add(Shape::line(vec![at(0.2, 0.52), at(0.42, 0.74), at(0.82, 0.28)], st)); }
        More => { for x in [0.22, 0.5, 0.78] { p.circle_filled(at(x, 0.5), s * 0.075, c); } }
        Search => {
            p.circle_stroke(at(0.43, 0.43), s * 0.25, st);
            p.line_segment([at(0.62, 0.62), at(0.85, 0.85)], Stroke::new(w * 1.2, c));
        }
        Clock => {
            p.circle_stroke(at(0.5, 0.5), s * 0.37, st);
            p.add(Shape::line(vec![at(0.5, 0.27), at(0.5, 0.5), at(0.67, 0.6)], st));
        }
        Note => {
            p.circle_filled(at(0.36, 0.72), s * 0.13, c);
            p.line_segment([at(0.48, 0.72), at(0.48, 0.18)], st);
            p.add(Shape::line(vec![at(0.48, 0.18), at(0.74, 0.28), at(0.74, 0.4)], st));
        }
        Loop | Reset => {
            let (a0, a1) = if icon == Loop { (-PI * 0.35, PI * 1.45) } else { (-PI * 0.85, PI * 0.85) };
            let pts = arc(at(0.5, 0.5), s * 0.32, a0, a1);
            let end = *pts.last().unwrap();
            let dir = vec2(-a1.sin(), a1.cos());
            p.add(Shape::line(pts, st));
            head(p, end, dir, s * 0.15, st);
        }
        Pen => {
            p.line_segment([at(0.3, 0.7), at(0.72, 0.28)], Stroke::new(w * 1.9, c));
            tri(vec![at(0.17, 0.83), at(0.22, 0.62), at(0.38, 0.78)]);
        }
        Gear => {
            for i in 0..8 {
                let a = i as f32 / 8.0 * TAU;
                let d = vec2(a.cos(), a.sin());
                p.line_segment([at(0.5, 0.5) + d * s * 0.28, at(0.5, 0.5) + d * s * 0.42], Stroke::new(w * 1.6, c));
            }
            p.circle_stroke(at(0.5, 0.5), s * 0.27, Stroke::new(w * 1.3, c));
            p.circle_stroke(at(0.5, 0.5), s * 0.1, st);
        }
    }
}

/// Three dancing bars (the "this is playing" marker). `t` = seconds.
pub fn eq(p: &Painter, r: Rect, c: Color32, t: f64) {
    let bw = r.width() / 5.0;
    for i in 0..3 {
        let ph = t * (5.0 + i as f64 * 1.7) + i as f64 * 1.9;
        let h = r.height() * (0.3 + 0.7 * (0.5 + 0.5 * ph.sin()) as f32);
        let x = r.left() + bw * (i as f32 * 2.0);
        p.rect_filled(Rect::from_min_max(pos2(x, r.bottom() - h), pos2(x + bw, r.bottom())), 1.0, c);
    }
}
