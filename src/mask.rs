use eframe::egui::{
    Color32, Pos2, Rect, Vec2,
    epaint::{Mesh, Vertex},
};

pub struct Cutout {
    pub outline: Vec<Pos2>,
    bounds: Rect,
}

impl Cutout {
    pub fn new(outline: Vec<Pos2>) -> Self {
        let bounds = Rect::from_points(&outline);
        Self { outline, bounds }
    }
}

pub fn subtract(mesh: Mesh, cuts: &[Cutout]) -> Mesh {
    let mut result = Mesh::with_texture(mesh.texture_id);
    for triangle in mesh.indices.as_chunks::<3>().0 {
        let vertices = [triangle[0], triangle[1], triangle[2]].map(|i| mesh.vertices[i as usize]);
        let bounds = Rect::from_points(&vertices.map(|vertex| vertex.pos));
        let mut relevant = cuts
            .iter()
            .filter(|cut| cut.bounds.intersects(bounds))
            .peekable();
        let polygons = if relevant.peek().is_none() {
            append(&mut result, &vertices);
            continue;
        } else {
            let mut polygons = vec![vertices.to_vec()];
            for cut in relevant {
                polygons = polygons
                    .into_iter()
                    .flat_map(|poly| cut_polygon(poly, cut))
                    .collect();
                if polygons.is_empty() {
                    break;
                }
            }
            polygons
        };
        for polygon in polygons {
            append(&mut result, &polygon);
        }
    }
    result
}

fn append(mesh: &mut Mesh, polygon: &[Vertex]) {
    if polygon.len() < 3 {
        return;
    }
    let offset = mesh.vertices.len() as u32;
    mesh.vertices.extend_from_slice(polygon);
    for i in 2..polygon.len() as u32 {
        mesh.indices
            .extend_from_slice(&[offset, offset + i - 1, offset + i]);
    }
}

fn cut_polygon(mut inside: Vec<Vertex>, cut: &Cutout) -> Vec<Vec<Vertex>> {
    if !cut.bounds.intersects(Rect::from_points(
        &inside.iter().map(|vertex| vertex.pos).collect::<Vec<_>>(),
    )) {
        return vec![inside];
    }
    let mut result = Vec::new();
    for (a, b) in cut.outline.iter().zip(cut.outline.iter().cycle().skip(1)) {
        let edge = *b - *a;
        let side = |point: Pos2| cross(edge, point - *a);
        let mut next = Vec::new();
        let mut outside = Vec::new();
        for (&from, &to) in inside.iter().zip(inside.iter().cycle().skip(1)) {
            let (start, end) = (side(from.pos), side(to.pos));
            let goes_in = start >= 0.0;
            if goes_in {
                next.push(from);
            } else {
                outside.push(from);
            }
            if goes_in != (end >= 0.0) {
                let vertex = interpolate(from, to, start / (start - end));
                next.push(vertex);
                outside.push(vertex);
            }
        }
        if outside.len() >= 3 {
            result.push(outside);
        }
        inside = next;
        if inside.len() < 3 {
            break;
        }
    }
    result
}

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

fn interpolate(a: Vertex, b: Vertex, t: f32) -> Vertex {
    let rgba = a.color.to_array();
    let other = b.color.to_array();
    let [r, g, blue, alpha] = std::array::from_fn(|n| {
        (f32::from(rgba[n]) + (f32::from(other[n]) - f32::from(rgba[n])) * t).round() as u8
    });
    Vertex {
        pos: a.pos + (b.pos - a.pos) * t,
        uv: a.uv + (b.uv - a.uv) * t,
        color: Color32::from_rgba_premultiplied(r, g, blue, alpha),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Rect, pos2};

    #[test]
    fn erasing_the_center_leaves_the_outer_shape() {
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(
            Rect::from_min_max(pos2(0.0, 0.0), pos2(10.0, 10.0)),
            Color32::WHITE,
        );
        let cut = Cutout::new(vec![
            pos2(4.0, 4.0),
            pos2(6.0, 4.0),
            pos2(6.0, 6.0),
            pos2(4.0, 6.0),
        ]);
        let result = subtract(mesh, &[cut]);
        let area: f32 = result
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|tri| {
                let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| result.vertices[i as usize].pos);
                cross(b - a, c - a).abs() * 0.5
            })
            .sum();
        assert!((area - 96.0).abs() < 0.01);
    }
}
