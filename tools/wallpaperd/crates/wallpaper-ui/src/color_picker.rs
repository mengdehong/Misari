use gpui::{Rgba, black};
use serde_json::Value;

pub struct Editor {
    pub key: String,
    pub hsv: [f32; 3],
}
impl Editor {
    pub fn new(key: String, value: &Value) -> Self {
        let c = color(value);
        let max = c.r.max(c.g).max(c.b);
        let min = c.r.min(c.g).min(c.b);
        let delta = max - min;
        let hue = if delta == 0.0 {
            0.0
        } else if max == c.r {
            ((c.g - c.b) / delta).rem_euclid(6.0)
        } else if max == c.g {
            (c.b - c.r) / delta + 2.0
        } else {
            (c.r - c.g) / delta + 4.0
        } / 6.0;
        Self {
            key,
            hsv: [hue, if max == 0.0 { 0.0 } else { delta / max }, max],
        }
    }
}

pub fn color(value: &Value) -> Rgba {
    let channels: Vec<f32> = if let Some(values) = value.as_array() {
        values
            .iter()
            .filter_map(|v| v.as_f64().map(|v| v as f32))
            .collect()
    } else {
        value
            .as_str()
            .unwrap_or("")
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect()
    };
    if channels.len() != 3 || channels.iter().any(|v| !v.is_finite()) {
        return black().into();
    }
    Rgba {
        r: channels[0].clamp(0.0, 1.0),
        g: channels[1].clamp(0.0, 1.0),
        b: channels[2].clamp(0.0, 1.0),
        a: 1.0,
    }
}

pub fn rgb([h, s, v]: [f32; 3]) -> [f32; 3] {
    let hue = h.rem_euclid(1.0) * 6.0;
    let chroma = v * s;
    let x = chroma * (1.0 - (hue.rem_euclid(2.0) - 1.0).abs());
    let [r, g, b] = match hue as u32 {
        0 => [chroma, x, 0.0],
        1 => [x, chroma, 0.0],
        2 => [0.0, chroma, x],
        3 => [0.0, x, chroma],
        4 => [x, 0.0, chroma],
        _ => [chroma, 0.0, x],
    };
    [r + v - chroma, g + v - chroma, b + v - chroma]
}
