use super::{Camera, Face, Fragment, Stage, Tint};
use anyhow::{Context, Result, ensure};
use image::RgbImage;

mod contact;

#[derive(Clone, Copy)]
struct Pixel {
    depth: f64,
    rgb: Tint,
    glow: Tint,
    count: u16,
    head: u32,
}
struct Layer {
    depth: f64,
    rgba: [u8; 4],
    next: u32,
}
struct Band {
    start: u32,
    end: u32,
    dim: u32,
    pixels: Vec<Pixel>,
    layers: Vec<Layer>,
}
impl Pixel {
    fn color(&self, layers: &[Layer]) -> Tint {
        let mut color = self.rgb;
        let mut cursor = self.head;
        while cursor != 0 {
            let layer = &layers[(cursor - 1) as usize];
            let alpha = u32::from(layer.rgba[3]);
            color = std::array::from_fn(|i| {
                ((u32::from(color[i]) * (255 - alpha) + u32::from(layer.rgba[i]) * alpha + 127)
                    / 255) as u8
            });
            cursor = layer.next;
        }
        std::array::from_fn(|i| color[i].saturating_add(self.glow[i]))
    }
    fn put(&mut self, layers: &mut Vec<Layer>, f: &Fragment, shade: f64, gain: f64) -> Result<()> {
        let light = f.light(gain);
        let alpha = f.base[3];
        if alpha == 255 {
            self.depth = f.depth;
            self.rgb = std::array::from_fn(|i| (shade * f64::from(f.base[i]) + 0.5) as u8);
            self.glow = light;
            return Ok(());
        }
        for (c, m) in self.glow.iter_mut().zip(light) {
            *c = c.saturating_add(m);
        }
        if alpha == 0 {
            return Ok(());
        }
        ensure!(layers.len() < 2_000_000, "Excessive translucent area");
        let index = layers.len() as u32 + 1;
        let mut next = self.head;
        let mut previous = 0;
        ensure!(self.count < 256, "Excessive overlapping glass");
        self.count += 1;
        while next != 0 {
            let prev = &layers[(next - 1) as usize];
            if prev.depth > f.depth {
                break;
            }
            previous = next;
            next = prev.next;
        }
        let mut rgba = f.base;
        for c in &mut rgba[..3] {
            *c = (shade * f64::from(*c) + 0.5) as u8;
        }
        if previous == 0 {
            self.head = index;
        } else {
            layers[(previous - 1) as usize].next = index;
        }
        layers.push(Layer {
            depth: f.depth,
            next,
            rgba,
        });
        Ok(())
    }
}
impl Band {
    fn paint(
        &mut self,
        face: &Face,
        stage: &Stage,
        gain: f64,
        opaque: bool,
        shade: impl Fn(u32, u32) -> f64,
    ) -> Result<()> {
        let [[x0, x1], [y0, y1]] = face.bounds;
        for row in y0.max(self.start)..y1.min(self.end) {
            let start = ((row - self.start) * self.dim) as usize;
            for x in x0..x1 {
                let pixel = &mut self.pixels[start + x as usize];
                let Some(f) =
                    face.sample(stage, f64::from(x) + 0.5, f64::from(row) + 0.5, pixel.depth)
                else {
                    continue;
                };
                if (f.base[3] == 255) == opaque {
                    pixel.put(&mut self.layers, &f, shade(x, row), gain)?;
                }
            }
        }
        Ok(())
    }
    fn resolve(&self, camera: &Camera, image: &mut RgbImage, margin: &mut u32) {
        let d = camera.samples;
        for row in self.start / d..self.end / d {
            for col in 0..camera.size {
                let mut sum = [0_u32; 3];
                for dy in 0..d {
                    let start = ((row * d + dy - self.start) * self.dim + col * d) as usize;
                    for p in &self.pixels[start..start + d as usize] {
                        for (dst, c) in sum.iter_mut().zip(p.color(&self.layers)) {
                            *dst += u32::from(c);
                        }
                    }
                }
                let rgb = sum.map(|s| ((s + d * d / 2) / (d * d)) as u8);
                if rgb != camera.background {
                    *margin = (*margin).min(row.min(col).min(camera.size - 1 - row.max(col)));
                }
                image.put_pixel(col, row, image::Rgb(rgb));
            }
        }
    }
}
impl Stage {
    pub(super) fn raster(&self, time: f64, camera: &Camera) -> Result<(RgbImage, Option<u32>)> {
        let poses = self.scene.pose(time)?;
        let world = self.scene.vertices(&poses)?;
        let faces = self.faces(camera, &world, &poses);
        let dim = camera.size * camera.samples;
        let rows = camera.samples * 24;
        let mut budget = 1_000_000_000_u64.min(128 * u64::from(dim) * u64::from(dim) + 16_000_000);
        let mut bins = vec![vec![]; dim.div_ceil(rows) as usize];
        let mut clay = false;
        for face in &faces {
            let [[x0, x1], [y0, y1]] = face.bounds;
            let mat = &self.panels[face.panel];
            clay |= mat.is_clay() && self.scene.cubes[mat.cube].shade;
            let cost =
                u64::from((x1 - x0) * (y1 - y0)) * (u64::from(mat.opaque) + u64::from(mat.blend));
            budget = budget
                .checked_sub(cost)
                .context("Too many overlapping faces for this render")?;
            for i in y0 / rows..=(y1 - 1) / rows {
                bins[i as usize].push(face);
            }
        }
        let light = clay.then(|| contact::Light::new(self, camera, &faces));
        let mut image = RgbImage::new(camera.size, camera.size);
        let mut margin = camera.size;
        let blank = Pixel {
            depth: f64::NEG_INFINITY,
            rgb: camera.background,
            glow: [0; 3],
            head: 0,
            count: 0,
        };
        let mut band = Band {
            start: 0,
            end: 0,
            dim,
            pixels: vec![blank; (dim * rows) as usize],
            layers: vec![],
        };
        for (i, bin) in bins.iter().enumerate() {
            band.start = i as u32 * rows;
            band.end = (band.start + rows).min(dim);
            band.layers.clear();
            band.pixels.fill(blank);
            for &face in bin {
                let material = &self.panels[face.panel];
                if material.opaque {
                    if let Some(map) = &light
                        && material.is_clay()
                        && self.scene.cubes[material.cube].shade
                    {
                        band.paint(face, self, camera.gain, true, |x, y| {
                            face.shade * map.factor(face.panel, x, y)
                        })?;
                    } else {
                        band.paint(face, self, camera.gain, true, |_, _| face.shade)?;
                    }
                }
            }
            for &face in bin {
                if self.panels[face.panel].blend {
                    band.paint(face, self, camera.gain, false, |_, _| face.shade)?;
                }
            }
            band.resolve(camera, &mut image, &mut margin);
        }
        Ok((image, (margin < camera.size).then_some(margin)))
    }
}
