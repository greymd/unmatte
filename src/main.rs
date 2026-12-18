//! unmatte: flood-select the background from seed points, grow the selection,
//! then apply Color to Alpha only inside it.
use std::{
    collections::VecDeque,
    env,
    fs::File,
    io::{BufReader, BufWriter, Read, Write},
    process::exit,
};

mod gui;

const USAGE: &str = "\
unmatte: cut a flat-colour background out of a PNG with clean anti-aliased edges

Usage: unmatte <in.png> <out.png> --seed X,Y [--seed X,Y ...] [options]
       unmatte --gui [--port N]

Options:
  --seed X,Y                  Flood-fill start point in pixels, origin top-left (repeatable)
  --threshold N               Colour tolerance for the selection, 0-255 [default: 15]
  --grow N                    Grow the selection by N px before Color to Alpha [default: 2]
  --color RRGGBB              Background colour [default: colour of the first seed pixel]
  --diagonal                  Let the flood fill cross diagonal gaps (8-connected)
  --classic                   Plain GIMP-style Color to Alpha in the grown edge (no local normalisation)
  --transparency-threshold N  Colour distance (0-255) at or below which a pixel is fully transparent [default: 0]
  --opacity-threshold N       Colour distance (0-255) at or above which a pixel stays fully opaque [default: 255]
  --preview FILE              Also write the result flattened onto a solid colour, for inspection
  --preview-bg RRGGBB         Colour used by --preview [default: ff00ff]
  --gui                       Serve a click-to-remove web UI on 127.0.0.1 instead of processing a file
  --port N                    Port for --gui [default: 8686]
  -h, --help                  Show this help
  -V, --version               Show version

Prints a one-line JSON summary to stdout. Exit status: 0 ok, 1 I/O error, 2 bad arguments.";

type Rgb = [u8; 3];
const EPS: f64 = 1e-9;

/// Contiguous selection: every pixel reachable from a seed through pixels whose
/// per-channel difference from `bg` is at most `threshold`.
fn select(px: &[u8], w: usize, h: usize, seeds: &[(usize, usize)], bg: Rgb, threshold: i32, diagonal: bool) -> Vec<bool> {
    let similar = |i: usize| (0..3).all(|c| (px[i * 4 + c] as i32 - bg[c] as i32).abs() <= threshold);
    let mut sel = vec![false; w * h];
    let mut q = VecDeque::new();
    for &(x, y) in seeds {
        let i = y * w + x;
        if similar(i) && !sel[i] {
            sel[i] = true;
            q.push_back(i);
        }
    }
    while let Some(i) = q.pop_front() {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        for dy in -1..=1i64 {
            for dx in -1..=1i64 {
                if (dx == 0 && dy == 0) || (!diagonal && dx != 0 && dy != 0) {
                    continue;
                }
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                    continue;
                }
                let j = ny as usize * w + nx as usize;
                if !sel[j] && similar(j) {
                    sel[j] = true;
                    q.push_back(j);
                }
            }
        }
    }
    sel
}

/// Grow the selection by a disc of radius `r`.
fn grow(sel: &mut [bool], w: usize, h: usize, r: i64) {
    if r <= 0 {
        return;
    }
    let src = sel.to_vec();
    for i in 0..w * h {
        if !src[i] {
            continue;
        }
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        // Only pixels on the selection boundary need to stamp the disc.
        let inner = x > 0 && y > 0 && x < w as i64 - 1 && y < h as i64 - 1 && src[i - 1] && src[i + 1] && src[i - w] && src[i + w];
        if inner {
            continue;
        }
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy > r * r + r {
                    continue;
                }
                let (nx, ny) = (x + dx, y + dy);
                if nx >= 0 && ny >= 0 && nx < w as i64 && ny < h as i64 {
                    sel[ny as usize * w + nx as usize] = true;
                }
            }
        }
    }
}

/// Raw Color to Alpha opacity of a colour, modelled on GEGL's `gegl:color-to-alpha`
/// (the filter behind GIMP's Colors > Color to Alpha). Returns `(alpha, dist)`
/// where `dist` is the channel distance that decided the alpha. `tt` / `ot` are
/// the transparency / opacity thresholds in 0..=1.
fn c2a_alpha(p: &[u8], bg: [f64; 3], tt: f64, ot: f64) -> (f64, f64) {
    let (mut alpha, mut dist) = (0f64, 0f64);
    for k in 0..3 {
        let c = p[k] as f64 / 255.0;
        let d = (c - bg[k]).abs();
        let a = if d < tt + EPS {
            0.0
        } else if d > ot - EPS {
            1.0
        } else {
            let room = if c < bg[k] { bg[k] } else { 1.0 - bg[k] };
            let den = ot.min(room) - tt;
            if den > EPS { ((d - tt) / den).min(1.0) } else { 1.0 }
        };
        if a > alpha {
            alpha = a;
            dist = d;
        }
    }
    (alpha, dist)
}

/// Color to Alpha on one RGBA pixel. `scale` (0 < scale <= 1) is the raw alpha
/// that should count as fully opaque: 1.0 gives the classic GIMP result, a
/// smaller value (the alpha of the nearby solid foreground) keeps colours that
/// are not the exact opposite of the background from turning semi-transparent.
fn color_to_alpha(p: &mut [u8], bg: [f64; 3], tt: f64, ot: f64, scale: f64) {
    let (raw, dist) = c2a_alpha(p, bg, tt, ot);
    let alpha = (raw / scale).min(1.0);
    if alpha > EPS {
        let ratio = tt / dist;
        for k in 0..3 {
            let c = p[k] as f64 / 255.0;
            let base = bg[k] + (c - bg[k]) * ratio;
            let v = base + (c - base) / alpha;
            p[k] = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
    p[3] = (alpha * p[3] as f64 + 0.5) as u8;
}

/// Highest raw alpha among the pixels within `r` px of (x, y) that lie in
/// `near` (the edge zone): how opaque Color to Alpha rates the solid foreground
/// this edge pixel blends into. Restricting to the edge zone keeps colours from
/// deeper inside the subject out of the estimate.
#[allow(clippy::too_many_arguments)]
fn local_peak(px: &[u8], near: &[bool], w: usize, h: usize, x: usize, y: usize, r: i64, bg: [f64; 3], tt: f64, ot: f64) -> f64 {
    let mut peak = 0f64;
    for ny in (y as i64 - r).max(0)..=(y as i64 + r).min(h as i64 - 1) {
        for nx in (x as i64 - r).max(0)..=(x as i64 + r).min(w as i64 - 1) {
            let j = ny as usize * w + nx as usize;
            if near[j] {
                peak = peak.max(c2a_alpha(&px[j * 4..j * 4 + 4], bg, tt, ot).0);
            }
        }
    }
    peak
}

fn flatten(px: &[u8], onto: Rgb) -> Vec<u8> {
    let mut out = Vec::with_capacity(px.len() / 4 * 3);
    for p in px.chunks(4) {
        let a = p[3] as f64 / 255.0;
        for k in 0..3 {
            out.push((p[k] as f64 * a + onto[k] as f64 * (1.0 - a) + 0.5) as u8);
        }
    }
    out
}

fn fail(code: i32, msg: &str) -> ! {
    eprintln!("unmatte: {msg}");
    if code == 2 {
        eprintln!("Try 'unmatte --help'.");
    }
    exit(code)
}

fn decode(r: impl Read) -> Result<(usize, usize, Vec<u8>), String> {
    let err = |e: png::DecodingError| e.to_string();
    let mut d = png::Decoder::new(r);
    d.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = d.read_info().map_err(err)?;
    let mut buf = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).map_err(err)?;
    let src = &buf[..info.buffer_size()];
    let mut rgba = Vec::with_capacity(info.width as usize * info.height as usize * 4);
    match info.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(src),
        png::ColorType::Rgb => src.chunks(3).for_each(|p| rgba.extend_from_slice(&[p[0], p[1], p[2], 255])),
        png::ColorType::Grayscale => src.iter().for_each(|&g| rgba.extend_from_slice(&[g, g, g, 255])),
        png::ColorType::GrayscaleAlpha => src.chunks(2).for_each(|p| rgba.extend_from_slice(&[p[0], p[0], p[0], p[1]])),
        png::ColorType::Indexed => return Err("unsupported indexed PNG".into()),
    }
    Ok((info.width as usize, info.height as usize, rgba))
}

fn encode(out: impl Write, w: usize, h: usize, data: &[u8], color: png::ColorType) -> Result<(), String> {
    let err = |e: png::EncodingError| e.to_string();
    let mut e = png::Encoder::new(out, w as u32, h as u32);
    e.set_color(color);
    e.set_depth(png::BitDepth::Eight);
    let mut wr = e.write_header().map_err(err)?;
    wr.write_image_data(data).map_err(err)?;
    wr.finish().map_err(err)
}

fn load(path: &str) -> (usize, usize, Vec<u8>) {
    let r = File::open(path).map_err(|e| e.to_string()).and_then(|f| decode(BufReader::new(f)));
    r.unwrap_or_else(|e| fail(1, &format!("{path}: {e}")))
}

fn save(path: &str, w: usize, h: usize, data: &[u8], color: png::ColorType) {
    let r = File::create(path).map_err(|e| e.to_string()).and_then(|f| encode(BufWriter::new(f), w, h, data, color));
    r.unwrap_or_else(|e| fail(1, &format!("{path}: {e}")))
}

struct Opts {
    threshold: i32,
    grow: i64,
    tt: i32,
    ot: i32,
    color: Option<Rgb>,
    diagonal: bool,
    classic: bool,
}

struct Stats {
    bg: Rgb,
    flooded: usize,
    selected: usize,
    cleared: usize,
}

/// The whole operation on an RGBA buffer, in place: select from the seeds, grow, Color to Alpha.
fn unmatte(px: &mut [u8], w: usize, h: usize, seeds: &[(usize, usize)], o: &Opts) -> Result<Stats, String> {
    for &(x, y) in seeds {
        if x >= w || y >= h {
            return Err(format!("seed {x},{y} is outside the {w}x{h} image"));
        }
    }
    let first = (seeds[0].1 * w + seeds[0].0) * 4;
    let bg = o.color.unwrap_or([px[first], px[first + 1], px[first + 2]]);

    let mut sel = select(px, w, h, seeds, bg, o.threshold, o.diagonal);
    let flooded = sel.iter().filter(|&&s| s).count();
    if flooded == 0 {
        return Err("no seed pixel matches the background colour within --threshold; nothing selected".into());
    }
    let flood = sel.clone();
    grow(&mut sel, w, h, o.grow);

    let bgf = bg.map(|c| c as f64 / 255.0);
    let (ttf, otf) = (o.tt as f64 / 255.0, o.ot as f64 / 255.0);
    let src = px.to_vec();
    // Edge zone: the grown selection plus the one pixel ring just outside it.
    let mut near = flood.clone();
    if !o.classic {
        grow(&mut near, w, h, o.grow + 1);
    }
    let (mut selected, mut cleared) = (0usize, 0usize);
    for i in (0..w * h).filter(|&i| sel[i]) {
        // Pixels added by --grow are the anti-aliased edge: rate them against the
        // solid foreground next to them. Flood-filled pixels are background (or
        // noise in it) and always get the plain conversion.
        let scale = if o.classic || flood[i] { 1.0 } else { local_peak(&src, &near, w, h, i % w, i / w, o.grow + 1, bgf, ttf, otf).max(EPS) };
        let p = &mut px[i * 4..i * 4 + 4];
        color_to_alpha(p, bgf, ttf, otf, scale);
        selected += 1;
        cleared += (p[3] == 0) as usize;
    }
    Ok(Stats { bg, flooded, selected, cleared })
}

fn parse_hex(s: &str) -> Option<Rgb> {
    let s = s.trim_start_matches('#');
    if s.len() != 6 || !s.is_ascii() {
        return None;
    }
    let b = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
    Some([b(0)?, b(2)?, b(4)?])
}

fn main() {
    let (mut pos, mut seeds) = (Vec::new(), Vec::new());
    let (mut threshold, mut grow_px, mut tt, mut ot) = (15i32, 2i64, 0i32, 255i32);
    let (mut color, mut diagonal, mut preview, mut preview_bg) = (None, false, None, [255, 0, 255]);
    let (mut classic, mut gui, mut port) = (false, false, 8686u16);
    let mut it = env::args().skip(1);
    while let Some(a) = it.next() {
        let mut val = || it.next().unwrap_or_else(|| fail(2, &format!("{a} needs a value")));
        let bad = |v: &str| -> ! { fail(2, &format!("invalid value '{v}' for {a}")) };
        let num = |v: String, lo: i64, hi: i64| -> i64 {
            match v.parse::<i64>() {
                Ok(n) if (lo..=hi).contains(&n) => n,
                _ => bad(&v),
            }
        };
        match a.as_str() {
            "-h" | "--help" => return println!("{USAGE}"),
            "-V" | "--version" => return println!("unmatte {}", env!("CARGO_PKG_VERSION")),
            "--seed" => {
                let v = val();
                let xy: Vec<usize> = v.split(',').map(|s| s.trim().parse().unwrap_or_else(|_| bad(&v))).collect();
                if xy.len() != 2 {
                    bad(&v)
                }
                seeds.push((xy[0], xy[1]));
            }
            "--threshold" => threshold = num(val(), 0, 255) as i32,
            "--grow" => grow_px = num(val(), 0, 1000),
            "--transparency-threshold" => tt = num(val(), 0, 255) as i32,
            "--opacity-threshold" => ot = num(val(), 0, 255) as i32,
            "--diagonal" => diagonal = true,
            "--classic" => classic = true,
            "--gui" => gui = true,
            "--port" => port = num(val(), 0, 65535) as u16,
            "--color" => {
                let v = val();
                color = Some(parse_hex(&v).unwrap_or_else(|| bad(&v)))
            }
            "--preview" => preview = Some(val()),
            "--preview-bg" => {
                let v = val();
                preview_bg = parse_hex(&v).unwrap_or_else(|| bad(&v))
            }
            s if s.starts_with('-') && s.len() > 1 => fail(2, &format!("unknown option {s}")),
            _ => pos.push(a),
        }
    }
    if gui {
        gui::serve(port)
    }
    if pos.len() != 2 {
        fail(2, "expected <in.png> <out.png>");
    }
    if seeds.is_empty() {
        fail(2, "at least one --seed X,Y is required");
    }
    if tt >= ot {
        fail(2, "--transparency-threshold must be lower than --opacity-threshold");
    }

    let (w, h, mut px) = load(&pos[0]);
    let o = Opts { threshold, grow: grow_px, tt, ot, color, diagonal, classic };
    let Stats { bg, flooded, selected, cleared } = unmatte(&mut px, w, h, &seeds, &o).unwrap_or_else(|e| fail(2, &e));

    save(&pos[1], w, h, &px, png::ColorType::Rgba);
    if let Some(path) = &preview {
        save(path, w, h, &flatten(&px, preview_bg), png::ColorType::Rgb);
    }
    println!(
        "{{\"width\":{w},\"height\":{h},\"background\":\"{:02x}{:02x}{:02x}\",\"flooded_px\":{flooded},\"selected_px\":{selected},\"transparent_px\":{cleared},\"selected_ratio\":{:.4}}}",
        bg[0],
        bg[1],
        bg[2],
        selected as f64 / (w * h) as f64
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> Rgb) -> Vec<u8> {
        (0..w * h).flat_map(|i| { let c = f(i % w, i / w); [c[0], c[1], c[2], 255] }).collect()
    }

    const WHITE: Rgb = [255, 255, 255];
    const BLACK: Rgb = [0, 0, 0];

    #[test]
    fn select_stops_at_a_closed_outline() {
        // 7x7 white, black square outline at 2..=4, white pixel at the centre (3,3).
        let px = image(7, 7, |x, y| if (2..=4).contains(&x) && (2..=4).contains(&y) && (x, y) != (3, 3) { BLACK } else { WHITE });
        let sel = select(&px, 7, 7, &[(0, 0)], WHITE, 10, false);
        assert!(sel[0] && sel[6 * 7 + 6]);
        assert!(!sel[3 * 7 + 3], "enclosed hole must not be selected");
        let sel = select(&px, 7, 7, &[(0, 0), (3, 3)], WHITE, 10, false);
        assert!(sel[3 * 7 + 3], "a second seed selects the hole");
    }

    #[test]
    fn diagonal_gap_only_leaks_when_asked() {
        // Checkerboard: white squares are connected only diagonally.
        let px = image(4, 4, |x, y| if (x + y) % 2 == 0 { WHITE } else { BLACK });
        assert!(!select(&px, 4, 4, &[(0, 0)], WHITE, 0, false)[4 + 1]);
        assert!(select(&px, 4, 4, &[(0, 0)], WHITE, 0, true)[4 + 1]);
    }

    #[test]
    fn threshold_is_inclusive() {
        let px = image(2, 1, |x, _| if x == 0 { WHITE } else { [240, 255, 255] });
        assert!(select(&px, 2, 1, &[(0, 0)], WHITE, 15, false)[1]);
        assert!(!select(&px, 2, 1, &[(0, 0)], WHITE, 14, false)[1]);
    }

    #[test]
    fn grow_expands_by_radius() {
        let mut sel = vec![false; 9 * 9];
        sel[4 * 9 + 4] = true;
        grow(&mut sel, 9, 9, 2);
        assert!(sel[4 * 9 + 6] && sel[2 * 9 + 4] && sel[3 * 9 + 6]);
        assert!(!sel[4 * 9 + 7] && !sel[2 * 9 + 2]);
    }

    #[test]
    fn color_to_alpha_extremes() {
        let bg = [1.0, 1.0, 1.0];
        let mut p = [255, 255, 255, 255];
        color_to_alpha(&mut p, bg, 0.0, 1.0, 1.0);
        assert_eq!(p[3], 0, "background becomes fully transparent");
        let mut p = [0, 0, 0, 255];
        color_to_alpha(&mut p, bg, 0.0, 1.0, 1.0);
        assert_eq!(p, [0, 0, 0, 255], "opposite colour is untouched");
    }

    #[test]
    fn color_to_alpha_recovers_an_antialiased_edge() {
        // Black ink at 0..=100% coverage over several backgrounds: recovered alpha must equal coverage.
        for bg in [[255u8, 255, 255], [0, 255, 0], [0, 0, 255]] {
            let bgf = bg.map(|c| c as f64 / 255.0);
            for cov in [0.0, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0] {
                let ink = [bg[0] ^ 255, bg[1] ^ 255, bg[2] ^ 255]; // colour opposite the background
                let mix = |k: usize| (ink[k] as f64 * cov + bg[k] as f64 * (1.0 - cov) + 0.5) as u8;
                let mut p = [mix(0), mix(1), mix(2), 255];
                color_to_alpha(&mut p, bgf, 0.0, 1.0, 1.0);
                assert!((p[3] as f64 / 255.0 - cov).abs() < 0.01, "bg {bg:?} cov {cov} -> alpha {}", p[3]);
                if cov >= 0.25 {
                    for k in 0..3 {
                        assert!((p[k] as i32 - ink[k] as i32).abs() <= 3, "bg {bg:?} cov {cov} -> {p:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn recompositing_on_the_same_background_is_lossless() {
        let bg = [30u8, 200, 90];
        let bgf = bg.map(|c| c as f64 / 255.0);
        for c in [[12u8, 34, 56], [250, 220, 200], [40, 190, 100], [128, 128, 128]] {
            let mut p = [c[0], c[1], c[2], 255];
            color_to_alpha(&mut p, bgf, 0.0, 1.0, 1.0);
            let back = flatten(&p, bg);
            for k in 0..3 {
                assert!((back[k] as i32 - c[k] as i32).abs() <= 1, "{c:?} -> {p:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn opacity_threshold_keeps_dark_ink_opaque() {
        let bg = [1.0, 1.0, 1.0];
        let mut p = [40, 30, 30, 255];
        color_to_alpha(&mut p, bg, 0.0, 1.0, 1.0);
        assert!(p[3] < 255);
        let mut p = [40, 30, 30, 255];
        color_to_alpha(&mut p, bg, 0.0, 200.0 / 255.0, 1.0);
        assert_eq!(p, [40, 30, 30, 255]);
    }

    #[test]
    fn local_scale_keeps_ink_colour_and_recovers_coverage() {
        // Dark brown ink on a green screen: plain Color to Alpha would strip the green out of it.
        let (bg, ink) = ([0u8, 255, 0], [40u8, 30, 30]);
        let bgf = bg.map(|c| c as f64 / 255.0);
        let scale = c2a_alpha(&[ink[0], ink[1], ink[2], 255], bgf, 0.0, 1.0).0;
        let mut p = [ink[0], ink[1], ink[2], 255];
        color_to_alpha(&mut p, bgf, 0.0, 1.0, scale);
        assert_eq!(p, [40, 30, 30, 255]);
        for cov in [0.2, 0.5, 0.8] {
            let mix = |k: usize| (ink[k] as f64 * cov + bg[k] as f64 * (1.0 - cov) + 0.5) as u8;
            let mut p = [mix(0), mix(1), mix(2), 255];
            color_to_alpha(&mut p, bgf, 0.0, 1.0, scale);
            assert!((p[3] as f64 / 255.0 - cov).abs() < 0.02, "cov {cov} -> {p:?}");
            for k in 0..3 {
                assert!((p[k] as i32 - ink[k] as i32).abs() <= 6, "cov {cov} -> {p:?}");
            }
        }
    }

    #[test]
    fn hex_colours() {
        assert_eq!(parse_hex("#00ff7F"), Some([0, 255, 127]));
        assert_eq!(parse_hex("fff"), None);
    }
}
