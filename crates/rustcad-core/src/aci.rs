//! AutoCAD Color Index -> RGB (standard 1-9 exact, 10-255 approximated).

fn hsv(h: f64, s: f64, v: f64) -> (u8, u8, u8) {
    let c = v * s;
    let hp = (h / 60.0) % 6.0;
    let x = c * (1.0 - ((hp % 2.0) - 1.0).abs());
    let (r, g, b) = match hp as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let f = |t: f64| ((t + m) * 255.0).round() as u8;
    (f(r), f(g), f(b))
}

/// `dark_bg`: colour 7 renders white on dark backgrounds, black on light.
pub fn rgb(i: u8, dark_bg: bool) -> (u8, u8, u8) {
    match i {
        1 => (255, 0, 0),
        2 => (255, 255, 0),
        3 => (0, 255, 0),
        4 => (0, 255, 255),
        5 => (0, 0, 255),
        6 => (255, 0, 255),
        7 | 0 => {
            if dark_bg {
                (255, 255, 255)
            } else {
                (0, 0, 0)
            }
        }
        8 => (128, 128, 128),
        9 => (192, 192, 192),
        10..=249 => {
            let k = i - 10;
            let hue = (k / 10) as f64 * 15.0;
            let j = k % 10;
            let val = [1.0, 0.8, 0.6, 0.5, 0.3][(j / 2) as usize];
            let sat = if j.is_multiple_of(2) { 1.0 } else { 0.5 };
            hsv(hue, sat, val)
        }
        _ => {
            let g = [51, 91, 132, 173, 214, 255][(i - 250) as usize];
            (g, g, g)
        }
    }
}

pub fn hex(i: u8, dark_bg: bool) -> String {
    let (r, g, b) = rgb(i, dark_bg);
    format!("#{:02x}{:02x}{:02x}", r, g, b)
}
