use super::{Camera, Face, Stage};

const EMPTY: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct Cell {
    depth: f64,
    panel: u32,
    links: u8,
    contact: [f32; 2],
}

pub(super) struct Light {
    cells: Vec<Cell>,
    size: u32,
    samples: u32,
}

fn strength(rise: f64, radius: f64) -> f32 {
    if rise <= 0.0001 {
        return 0.;
    }
    let h = rise / radius;
    ((h / (h + 0.34)) / (1. + (h / 35.).powi(2))) as f32
}

fn spread(cells: &mut [Cell], size: usize, axis: usize, radius: f64, smooth: bool) {
    let stride = [1, size][axis];
    let mask = 1 << axis;
    let decay = (-1. / radius).exp() as f32;
    let blur = (-2.4 / radius).exp() as f32;
    let across = 1 - axis;
    for reverse in [false, true] {
        for step in stride..cells.len() {
            let i = if reverse {
                cells.len() - 1 - step
            } else {
                step
            };
            let j = if reverse { i + stride } else { i - stride };
            if cells[i.max(j)].links & mask != 0 {
                if smooth {
                    cells[i].contact[across] +=
                        (cells[j].contact[across] - cells[i].contact[across]) * blur;
                } else {
                    let previous = cells[j].contact[axis] * decay;
                    cells[i].contact[axis] = cells[i].contact[axis].max(previous);
                }
            }
        }
    }
}

impl Light {
    pub(super) fn new(stage: &Stage, camera: &Camera, faces: &[Face]) -> Self {
        let size = camera.size as usize;
        let d = camera.samples;
        let scale = f64::from(camera.size) / camera.span;
        let radius = (f64::from(camera.size) * 0.014).max(1.25);
        let mut cells = vec![
            Cell {
                depth: f64::NEG_INFINITY,
                panel: EMPTY,
                links: 0,
                contact: [0.; 2],
            };
            size * size
        ];
        let mut slopes = vec![[0.; 2]; stage.panels.len()];
        for face in faces {
            if !stage.panels[face.panel].opaque {
                continue;
            }
            slopes[face.panel] = [0, 1].map(|i| {
                let gradient = face.z[0] * face.edge[0][i]
                    + face.z[1] * face.edge[1][i]
                    + face.z[2] * face.edge[2][i];
                gradient * scale * f64::from(d) / face.det
            });
            let [[x0, x1], [y0, y1]] = face.bounds;
            for y in y0 / d..y1.div_ceil(d) {
                let sy = (f64::from(y) + 0.5) * f64::from(d);
                for x in x0 / d..x1.div_ceil(d) {
                    let sx = (f64::from(x) + 0.5) * f64::from(d);
                    let cell = &mut cells[y as usize * size + x as usize];
                    if let Some(hit) = face.sample(stage, sx, sy, cell.depth)
                        && hit.base[3] == 255
                    {
                        cell.depth = hit.depth;
                        cell.panel = face.panel as u32;
                    }
                }
            }
        }
        let weight = |depth: f64| 1. - camera.distance.map_or(0., |dist| depth / dist);
        for i in 0..cells.len() {
            let b = cells[i];
            if b.panel == EMPTY {
                continue;
            }
            for (axis, stride) in [1, size].into_iter().enumerate() {
                if i < stride || (axis == 0 && i.is_multiple_of(size)) {
                    continue;
                }
                let j = i - stride;
                let a = cells[j];
                if a.panel == EMPTY {
                    continue;
                }
                if a.panel == b.panel {
                    cells[i].links |= 1 << axis;
                    continue;
                }
                let wa = weight(a.depth);
                let wb = weight(b.depth);
                let step = (b.depth - a.depth) * scale;
                let ga = slopes[a.panel as usize].map(|v| v * wa);
                let gb = slopes[b.panel as usize].map(|v| v * wb);
                let left = step / wb - ga[axis];
                let right = gb[axis] - step / wa;
                if left.abs().max(right.abs()) <= 0.0001 {
                    cells[i].links |= 1 << axis;
                } else if left >= -0.0001 && right >= -0.0001 {
                    let bend = (ga[0] - gb[0]).hypot(ga[1] - gb[1]);
                    let dot = 1. + ga[0] * gb[0] + ga[1] * gb[1];
                    let length = |g: [f64; 2]| (1. + g[0] * g[0] + g[1] * g[1]).sqrt();
                    let angle = (1. - dot / (length(ga) * length(gb))).clamp(0., 1.);
                    let coverage = (ga[axis] - gb[axis]).abs() / bend.max(1e-8);
                    let crease = (0.54 * angle.sqrt() * coverage) as f32;
                    cells[j].contact[axis] = a.contact[axis].max(crease);
                    cells[i].contact[axis] = b.contact[axis].max(crease);
                } else {
                    cells[j].contact[axis] = a.contact[axis].max(strength(left, radius));
                    cells[i].contact[axis] = b.contact[axis].max(strength(right, radius));
                }
            }
        }
        for smooth in [false, true] {
            for axis in 0..2 {
                spread(&mut cells, size, axis, radius, smooth);
            }
        }
        for cell in &mut cells {
            let [x, y] = cell.contact;
            cell.contact[0] = 1. - 0.34 * (x + y - 0.7 * x * y);
        }
        Self {
            cells,
            size: camera.size,
            samples: camera.samples,
        }
    }

    pub(super) fn factor(&self, panel: usize, x: u32, y: u32) -> f64 {
        let col = x / self.samples;
        let row = y / self.samples;
        let cell = &self.cells[(row * self.size + col) as usize];
        if cell.panel == panel as u32 {
            return f64::from(cell.contact[0]);
        }
        let mut nearest = 1_f32;
        for dy in row.saturating_sub(1)..=(row + 1).min(self.size - 1) {
            for dx in col.saturating_sub(1)..=(col + 1).min(self.size - 1) {
                let neighbor = &self.cells[(dy * self.size + dx) as usize];
                if neighbor.panel == panel as u32 {
                    nearest = nearest.min(neighbor.contact[0]);
                }
            }
        }
        f64::from(nearest)
    }
}
