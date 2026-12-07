//! Shared, resolution-independent RgMail artwork for the EXE, window and tray.
fn rounded(x: f32, y: f32, left: f32, top: f32, right: f32, bottom: f32, radius: f32) -> bool {
    let dx = (x - (left + right) * 0.5).abs() - (right - left) * 0.5 + radius;
    let dy = (y - (top + bottom) * 0.5).abs() - (bottom - top) * 0.5 + radius;
    dx.max(0.0).powi(2) + dy.max(0.0).powi(2) <= radius * radius && dx.min(0.0) + dy.min(0.0) <= 0.0
}

fn line(x: f32, y: f32, a: (f32, f32), b: (f32, f32), width: f32) -> bool {
    let t = (((x - a.0) * (b.0 - a.0) + (y - a.1) * (b.1 - a.1))
        / ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)))
    .clamp(0.0, 1.0);
    (x - a.0 - t * (b.0 - a.0)).powi(2) + (y - a.1 - t * (b.1 - a.1)).powi(2)
        <= (width * 0.5).powi(2)
}

fn sample(x: f32, y: f32) -> [u8; 4] {
    if !rounded(x, y, 3.0, 3.0, 61.0, 61.0, 14.0) {
        return [0, 0, 0, 0];
    }
    let t = ((y - 3.0) / 58.0).clamp(0.0, 1.0);
    let mut color = [
        (27.0 + 8.0 * t) as u8,
        (63.0 + 48.0 * t) as u8,
        (156.0 + 68.0 * t) as u8,
        255,
    ];
    if rounded(x, y, 12.0, 21.0, 52.0, 46.0, 5.0) {
        color = [248, 252, 255, 255];
        if line(x, y, (15.0, 43.0), (27.0, 33.0), 1.4)
            || line(x, y, (49.0, 43.0), (37.0, 33.0), 1.4)
        {
            color = [190, 212, 244, 255];
        }
        if line(x, y, (15.0, 25.0), (32.0, 36.0), 2.4)
            || line(x, y, (32.0, 36.0), (49.0, 25.0), 2.4)
        {
            color = [32, 82, 177, 255];
        }
    }
    let distance = (x - 51.0).powi(2) + (y - 16.0).powi(2);
    if distance < 10.0 * 10.0 {
        color = [248, 252, 255, 255];
    }
    if distance < 8.0 * 8.0 {
        color = [18, 173, 150, 255];
        if line(x, y, (47.0, 16.0), (50.0, 19.0), 2.0)
            || line(x, y, (50.0, 19.0), (55.0, 13.0), 2.0)
        {
            color = [255, 255, 255, 255];
        }
    }
    color
}

pub fn rgba(size: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let mut sums = [0u32; 4];
            for sy in 0..4 {
                for sx in 0..4 {
                    let c = sample(
                        (x as f32 + (sx as f32 + 0.5) / 4.0) * 64.0 / size as f32,
                        (y as f32 + (sy as f32 + 0.5) / 4.0) * 64.0 / size as f32,
                    );
                    for i in 0..3 {
                        sums[i] += c[i] as u32 * c[3] as u32;
                    }
                    sums[3] += c[3] as u32;
                }
            }
            let alpha = sums[3];
            pixels.extend([
                sums[0].checked_div(alpha).unwrap_or(0) as u8,
                sums[1].checked_div(alpha).unwrap_or(0) as u8,
                sums[2].checked_div(alpha).unwrap_or(0) as u8,
                (alpha / 16) as u8,
            ]);
        }
    }
    pixels
}
