use super::*;
pub(super) fn push_clipped_rrect(
    p: &mut Painter<'_>,
    layer: usize,
    rect: [f32; 4],
    clip: [f32; 4],
    radius: f32,
    color: Rgba,
) {
    if let Some(c) = intersect_rect(rect, clip) {
        let r = if (c[0] - rect[0]).abs() < 0.01
            && (c[1] - rect[1]).abs() < 0.01
            && (c[2] - rect[2]).abs() < 0.01
            && (c[3] - rect[3]).abs() < 0.01
        {
            radius
        } else {
            0.0
        };
        p.rrect(layer, c[0], c[1], c[2], c[3], r, color);
    }
}

pub(super) fn intersect_rect(a: [f32; 4], b: [f32; 4]) -> Option<[f32; 4]> {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    if x1 > x0 && y1 > y0 {
        Some([x0, y0, x1 - x0, y1 - y0])
    } else {
        None
    }
}

pub(super) fn rect_intersects(a: [f32; 4], b: [f32; 4]) -> bool {
    intersect_rect(a, b).is_some()
}
