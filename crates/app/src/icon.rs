//! The icon of the program: a ring with a cross on a dark square. Drawn here, so that no
//! picture has to be shipped. `build.rs` uses this file too, for the icon of the exe, so it
//! depends on nothing.

pub const PANEL: [u8; 3] = [0x1b, 0x1e, 0x22];
pub const TEXT: [u8; 3] = [0xd8, 0xdc, 0xe0];
pub const ACCENT: [u8; 3] = [0x6c, 0xb0, 0xc4];

/// Points looked at in each pixel, in both directions.
const FINE: u32 = 4;

/// Red, green, blue and opacity of `size` rows with `size` pixels.
pub fn rgba(size: u32) -> Vec<u8> {
    let mut rgba = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut inside) = ([0; 3], 0);
            for i in 0..FINE * FINE {
                // The drawing is 64 wide, with the origin in its middle.
                let place = |pixel: u32, part: u32| {
                    let at = f64::from(pixel) + (f64::from(part) + 0.5) / f64::from(FINE);
                    at * 64.0 / f64::from(size) - 32.0
                };
                if let Some(color) = color(place(x, i % FINE), place(y, i / FINE)) {
                    inside += 1;
                    for (sum, c) in sum.iter_mut().zip(color) {
                        *sum += u32::from(c);
                    }
                }
            }
            rgba.extend(sum.map(|c| (c / inside.max(1)) as u8));
            rgba.push((inside * 255 / (FINE * FINE)) as u8);
        }
    }
    rgba
}

fn color(x: f64, y: f64) -> Option<[u8; 3]> {
    let r = x.hypot(y);
    let corner = (x.abs() - 23.0).max(0.0).hypot((y.abs() - 23.0).max(0.0)) > 8.5;
    let cross = x.abs().min(y.abs()) < 2.0 && (5.0..29.0).contains(&r);
    match () {
        () if corner => None,
        () if (15.0..19.5).contains(&r) => Some(TEXT),
        () if cross => Some(ACCENT),
        () => Some(PANEL),
    }
}
