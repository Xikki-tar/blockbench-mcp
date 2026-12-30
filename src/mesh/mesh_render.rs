use crate::{
    App,
    mesh::{self, MeshScene},
    render::offline::encode_frame,
    render::render_frames::validate_camera,
    scene::{Vertex, add, cross, dot, sub},
    texture, uv,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{Rgb, RgbImage};
use serde_json::{Value, json};

const NEAR: f64 = 1e-5;
const EMPTY: u32 = u32::MAX;

struct Camera {
    size: u32,
    samples: u32,
    center: Vertex,
    span: f64,
    distance: Option<f64>,
    right: Vertex,
    up: Vertex,
    front: Vertex,
    faceted: bool,
    translucent: bool,
    additive: bool,
    sample_weight: u16,
    key: Vertex,
    highlight: Vertex,
    background: [u8; 3],
    ambient: f64,
    gain: f64,
}

#[derive(Clone, Copy)]
struct Projected {
    screen: Vertex,
    depth: f64,
}

struct Triangle {
    bounds: [u32; 4],
    barycentric: [Vertex; 3],
    depth: Vertex,
    u: Vertex,
    v: Vertex,
    limits: [[u32; 2]; 2],
    shade: Vertex,
    plane: Vertex,
}

#[derive(Clone, Copy)]
struct Sample {
    depth: f64,
    triangle: u32,
    head: u32,
    base: [u8; 3],
    light: [u8; 3],
    count: u8,
}

struct Layer {
    depth: f64,
    next: u32,
    rgba: [u8; 4],
}

struct Layers {
    colors: Vec<Layer>,
    glow: Option<Vec<[u8; 3]>>,
}

#[derive(Clone, Copy)]
struct Pixel {
    triangle: u32,
    base: [u16; 3],
    light: [u16; 3],
    links: u8,
    shadow: [f32; 2],
}

fn unit(v: Vertex) -> Vertex {
    let length = dot(v, v).sqrt();
    if length > 0. {
        v.map(|x| x / length)
    } else {
        [0.; 3]
    }
}

impl Camera {
    fn read(scene: &MeshScene, args: &Value) -> Result<Self> {
        validate_camera(args)?;
        let faceted = match args.get("lighting") {
            None => false,
            Some(mode) if mode == "studio" => false,
            Some(mode) if mode == "faceted" => true,
            _ => anyhow::bail!("Expected lighting 'studio' or 'faceted'"),
        };
        let translucent = match args.get("translucent") {
            None => false,
            Some(value) => value.as_bool().context("Expected boolean translucent")?,
        };
        let additive = match args.get("additive") {
            None => false,
            Some(value) => value.as_bool().context("Expected boolean additive")?,
        };
        ensure!(
            !additive || translucent,
            "Use translucent=true with additive=true"
        );
        let size = args["size"].as_u64().unwrap_or(512);
        let samples = args["samples"].as_u64().unwrap_or(1);
        ensure!(
            (64..=1536).contains(&size) && (1..=4).contains(&samples) && size * samples <= 4608,
            "Expected size 64..1536 and samples 1..4, size * samples <= 4608"
        );
        let vertices = || scene.meshes.iter().flat_map(|mesh| mesh.vertices.iter());
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        for p in vertices() {
            for i in 0..3 {
                ensure!(p[i].abs() <= 1e9, "Invalid mesh position");
                low[i] = low[i].min(p[i]);
                high[i] = high[i].max(p[i]);
            }
        }
        ensure!(low[0].is_finite(), "Empty mesh scene");
        let center = args
            .get("center")
            .map(uv::vector)
            .transpose()?
            .unwrap_or_else(|| std::array::from_fn(|i| (low[i] + high[i]) * 0.5));
        ensure!(
            center.iter().all(|n| n.abs() <= 65536.),
            "Invalid fitted center"
        );
        let distance = args["distance"].as_f64();
        let span = if let Some(span) = args["span"].as_f64() {
            span
        } else {
            let mut radius = vertices()
                .map(|&p| {
                    let v = sub(p, center);
                    dot(v, v)
                })
                .fold(0., f64::max)
                .sqrt()
                .max(0.001);
            if let Some(d) = distance {
                ensure!(
                    d > radius,
                    "Set span explicitly for a close perspective view"
                );
                radius /= (1. - (radius / d).powi(2)).sqrt();
            }
            2.14 * radius
        };
        ensure!((0.001..=131072.).contains(&span), "Invalid fitted span");
        let (sy, cy) = args["yaw"]
            .as_f64()
            .unwrap_or(0.)
            .rem_euclid(360.)
            .to_radians()
            .sin_cos();
        let (sp, cp) = args["pitch"].as_f64().unwrap_or(0.).to_radians().sin_cos();
        let right = [cy, 0., -sy];
        let up = [-sp * sy, cp, -sp * cy];
        let front = [cp * sy, sp, cp * cy];
        let key = unit(add(
            [0., 0.42, 0.],
            std::array::from_fn(|i| front[i] * 0.56 + up[i] * 0.44 - right[i] * 0.58),
        ));
        let highlight = unit([sy - 0.57 * cy, 0.15, cy + 0.57 * sy]);
        let [r, g, b, _] = texture::color(args["background"].as_str().unwrap_or("100e1b"))?.0;
        Ok(Self {
            size: size as u32,
            samples: samples as u32,
            center,
            span,
            distance,
            right,
            up,
            front,
            faceted,
            translucent,
            additive: additive && scene.emission.is_some(),
            sample_weight: if translucent {
                (256 / (samples * samples)) as u16 - 1
            } else {
                1
            },
            key,
            highlight,
            background: [r, g, b],
            ambient: args["ambient"].as_f64().unwrap_or(1.),
            gain: args["gain"].as_f64().unwrap_or(1.),
        })
    }

    fn project(&self, point: Vertex) -> Projected {
        let v = sub(point, self.center);
        let size = f64::from(self.size * self.samples);
        let depth = dot(v, self.front);
        let w = 1. - self.distance.map_or(0., |d| depth / d);
        let screen = [
            size * (0.5 * w + dot(v, self.right) / self.span),
            size * (0.5 * w - dot(v, self.up) / self.span),
            w,
        ];
        Projected { screen, depth }
    }

    fn shade(&self, n: Vertex) -> f64 {
        if self.faceted {
            let vertical = if n[1] < 0. { 0.55 } else { 1. };
            return self.ambient * dot(n.map(|v| v * v), [0.71, vertical, 0.88]);
        }
        let diffuse = 0.56 + 0.42 * dot(n, self.key).max(0.) + 0.08 * n[1];
        let sheen = 0.13 * dot(n, self.highlight).max(0.).powi(14);
        let rim = 0.06 * (1. - dot(n, self.front).abs()).powi(2);
        (diffuse + sheen + rim).min(1.05) * self.ambient
    }
}

fn bounds(vertices: [Vertex; 3], dim: u32) -> Option<[u32; 4]> {
    let mut low = [f64::from(dim); 2];
    let mut high = [0_f64; 2];
    let mut include = |v: Vertex| {
        for i in 0..2 {
            let x = v[i] / v[2];
            low[i] = low[i].min(x);
            high[i] = high[i].max(x);
        }
    };
    for i in 0..3 {
        let a = vertices[i];
        let b = vertices[(i + 1) % 3];
        if a[2] >= NEAR {
            include(a);
        }
        if (a[2] >= NEAR) != (b[2] >= NEAR) {
            let t = (NEAR - a[2]) / (b[2] - a[2]);
            include([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), NEAR]);
        }
    }
    let [x0, y0] = low.map(|x| x.floor() as u32);
    let [x1, y1] = high.map(|x| (x.ceil() as u32).min(dim));
    (x0 < x1 && y0 < y1).then_some([x0, y0, x1, y1])
}

impl Triangle {
    fn project(
        points: [Projected; 3],
        uv: [[f64; 2]; 3],
        limits: [[u32; 2]; 2],
        shade: Vertex,
        camera: &Camera,
    ) -> Option<Self> {
        let [a, b, c] = points.map(|p| p.screen);
        let edges = [cross(b, c), cross(c, a), cross(a, b)];
        let det = dot(a, edges[0]);
        if det >= -1e-10 {
            return None;
        }
        let bounds = bounds([a, b, c], camera.size * camera.samples)?;
        let barycentric = edges.map(|edge| edge.map(|v| v / det));
        let depth = points.map(|p| p.depth);
        let plane = std::array::from_fn(|i| {
            let gradient = dot(depth, barycentric.map(|row| row[i]));
            let factor = if i == 2 {
                1.
            } else {
                f64::from(camera.samples)
            };
            gradient * factor * f64::from(camera.size) / camera.span
        });
        Some(Self {
            bounds,
            barycentric,
            depth,
            u: uv.map(|p| p[0]),
            v: uv.map(|p| p[1]),
            limits,
            shade,
            plane,
        })
    }

    fn paint(
        &self,
        scene: &MeshScene,
        camera: &Camera,
        id: u32,
        row: u32,
        buffer: &mut [Sample],
        layers: &mut Layers,
    ) -> Result<()> {
        let [x0, _, x1, _] = self.bounds;
        let y = f64::from(row) + 0.5;
        for (x, pixel) in (x0..x1).zip(&mut buffer[x0 as usize..x1 as usize]) {
            let position = [f64::from(x) + 0.5, y, 1.];
            let lambda = self.barycentric.map(|edge| dot(edge, position));
            let sum = lambda[0] + lambda[1] + lambda[2];
            if sum <= 0. || sum > 1. / NEAR || lambda.iter().any(|&v| v < -sum * 1e-9) {
                continue;
            }
            let w = 1. / sum;
            let depth = dot(self.depth, lambda) * w;
            if depth <= pixel.depth {
                continue;
            }
            let texel = |axis: Vertex, [low, high]: [u32; 2]| {
                ((dot(axis, lambda) * w + 1e-8) as u32).clamp(low, high)
            };
            let u = texel(self.u, self.limits[0]);
            let v = texel(self.v, self.limits[1]);
            let albedo = scene.texture.get_pixel(u, v).0;
            let alpha = albedo[3];
            if (alpha == 0 && !camera.additive) || (!camera.translucent && alpha < 128) {
                continue;
            }
            let blend = camera.translucent && alpha < 255;
            if blend
                && (0..3).any(|i| {
                    let [a, b, _] = self.barycentric[i];
                    lambda[i] <= sum * 1e-9 && (a < 0. || (a == 0. && b < 0.))
                })
            {
                continue;
            }
            let light = scene.emission.as_ref().map_or([0; 3], |map| {
                let c = map.get_pixel(u, v).0;
                let gain = camera.gain * f64::from(c[3]) / 255.;
                std::array::from_fn(|i| (gain * f64::from(c[i]) + 0.5) as u8)
            });
            if alpha == 0 && light == [0; 3] {
                continue;
            }
            let shade = if camera.faceted {
                self.shade[0]
            } else {
                dot(self.shade, lambda) * w
            };
            let base = std::array::from_fn(|i| {
                let lit = (shade * f64::from(albedo[i])).min(255.);
                if camera.additive {
                    (lit + 0.5) as u8
                } else {
                    (lit * (1. - f64::from(light[i]) / 255.) + 0.5) as u8
                }
            });
            if blend {
                let [r, g, b] = if camera.additive {
                    base
                } else {
                    [0, 1, 2].map(|i| base[i].saturating_add(light[i]))
                };
                pixel.insert(layers, depth, [r, g, b, alpha], light)?;
            } else {
                pixel.depth = depth;
                pixel.triangle = id;
                pixel.base = base;
                pixel.light = light;
            }
        }
        Ok(())
    }
}

impl Sample {
    fn insert(
        &mut self,
        layers: &mut Layers,
        depth: f64,
        rgba: [u8; 4],
        light: [u8; 3],
    ) -> Result<()> {
        ensure!(
            layers.colors.len() < 1_048_576,
            "Excessive translucent area in mesh band"
        );
        ensure!(
            self.count < 64,
            "Too many overlapping translucent mesh faces"
        );
        let index = layers.colors.len() as u32;
        let mut previous = EMPTY;
        let mut next = self.head;
        while next != EMPTY && layers.colors[next as usize].depth > depth {
            previous = next;
            next = layers.colors[next as usize].next;
        }
        if previous == EMPTY {
            self.head = index;
        } else {
            layers.colors[previous as usize].next = index;
        }
        layers.colors.push(Layer { depth, next, rgba });
        if let Some(glow) = &mut layers.glow {
            glow.push(light);
        }
        self.count += 1;
        Ok(())
    }

    fn accumulate(&self, pixel: &mut Pixel, layers: &Layers, weight: u16) {
        if self.head == EMPTY {
            for i in 0..3 {
                let base = self.base[i].min(255 - self.light[i]);
                pixel.base[i] += u16::from(base) * weight;
                pixel.light[i] += u16::from(self.light[i]) * weight;
            }
            return;
        }
        let mut cursor = self.head;
        let mut through = 1.;
        let mut front = [0.; 3];
        let emissive = layers.glow.is_some() && self.triangle != EMPTY;
        let mut glow = if emissive { self.light } else { [0; 3] };
        while cursor != EMPTY {
            let layer = &layers.colors[cursor as usize];
            if layer.depth <= self.depth {
                break;
            }
            if let Some(lights) = &layers.glow {
                for (value, extra) in glow.iter_mut().zip(lights[cursor as usize]) {
                    *value = value.saturating_add(extra);
                }
            }
            let opacity = f64::from(layer.rgba[3]) / 255.;
            for (dst, color) in front.iter_mut().zip(layer.rgba) {
                *dst += through * opacity * f64::from(color);
            }
            through *= 1. - opacity;
            cursor = layer.next;
        }
        for (i, layer) in front.into_iter().enumerate() {
            let behind = if emissive {
                0.
            } else {
                through * f64::from(self.light[i])
            };
            let light = (layer + behind + f64::from(glow[i])).min(255.);
            let base = (through * f64::from(self.base[i])).min(255. - light);
            let fixed = (base * f64::from(weight) + 0.5) as u16;
            pixel.base[i] += fixed;
            pixel.light[i] += ((base + light) * f64::from(weight) + 0.5) as u16 - fixed;
        }
    }
}

fn triangles(scene: &MeshScene, camera: &Camera) -> Result<Vec<Triangle>> {
    let dims = [scene.texture.width(), scene.texture.height()];
    ensure!(
        dims.iter().all(|&n| n > 0)
            && scene
                .emission
                .as_ref()
                .is_none_or(|m| m.dimensions() == scene.texture.dimensions()),
        "Invalid mesh texture dimensions"
    );
    let dim = u64::from(camera.size * camera.samples);
    let mut budget = 800_000_000u64.min(128 * dim * dim + 16_000_000);
    let mut result = Vec::new();
    for mesh in &scene.meshes {
        let screen: Vec<_> = mesh.vertices.iter().map(|&p| camera.project(p)).collect();
        let mut adjacent = (!camera.faceted).then(|| vec![Vec::new(); mesh.vertices.len()]);
        let mut normals = Vec::with_capacity(mesh.faces.len());
        for face in &mesh.faces {
            let ids = &face.indices;
            ensure!(
                (3..=4).contains(&ids.len())
                    && face.uv.len() == ids.len()
                    && ids.iter().all(|&i| i < mesh.vertices.len()),
                "Invalid polygon in {}",
                mesh.name
            );
            ensure!(
                face.uv
                    .iter()
                    .all(|p| (0..2).all(|i| p[i] >= -1e-6 && p[i] <= f64::from(dims[i]) + 1e-6)),
                "UV outside mesh atlas in {}",
                mesh.name
            );
            let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[ids[i]]);
            let normal = unit(cross(sub(b, a), sub(c, a)));
            if let Some(neighbors) = &mut adjacent {
                for &i in ids {
                    neighbors[i].push(normal);
                }
            }
            normals.push(normal);
        }
        for (face, normal) in mesh.faces.iter().zip(normals) {
            let limits = [0, 1].map(|i| {
                let lo = face.uv.iter().map(|uv| uv[i]).fold(f64::INFINITY, f64::min);
                let hi = face
                    .uv
                    .iter()
                    .map(|uv| uv[i])
                    .fold(f64::NEG_INFINITY, f64::max);
                let first = (lo.floor() as u32).min(dims[i] - 1);
                let end = (hi.ceil() as u32).clamp(first + 1, dims[i]);
                [first, end - 1]
            });
            let mut shade = [0.; 4];
            if let Some(neighbors) = &adjacent {
                for (slot, &id) in face.indices.iter().enumerate() {
                    let normals = &neighbors[id];
                    let average = if normals.len() > 32 {
                        normal
                    } else {
                        unit(
                            normals
                                .iter()
                                .copied()
                                .filter(|&v| dot(v, normal) >= 0.94)
                                .fold([0.; 3], add),
                        )
                    };
                    shade[slot] = camera.shade(average);
                }
            } else {
                shade.fill(camera.shade(normal));
            }
            for last in 2..face.indices.len() {
                let ids = [0, last - 1, last];
                if let Some(triangle) = Triangle::project(
                    ids.map(|i| screen[face.indices[i]]),
                    ids.map(|i| face.uv[i]),
                    limits,
                    ids.map(|i| shade[i]),
                    camera,
                ) {
                    let [x0, y0, x1, y1] = triangle.bounds;
                    budget = budget
                        .checked_sub(u64::from(x1 - x0) * u64::from(y1 - y0))
                        .context("Excessive overlapping triangles, reduce size or samples")?;
                    ensure!(result.len() < 131_072, "Too many visible triangles");
                    result.push(triangle);
                }
            }
        }
    }
    Ok(result)
}

fn footprint(scene: &MeshScene, camera: &Camera, faces: &[Triangle]) -> Result<Vec<Pixel>> {
    let d = camera.samples;
    let size = camera.size;
    let dim = size * d;
    let rows = if camera.translucent {
        (65_536 / (dim * d)).min(24) * d
    } else {
        24 * d
    };
    let empty = Sample {
        depth: f64::NEG_INFINITY,
        triangle: EMPTY,
        head: EMPTY,
        base: [0; 3],
        light: camera.background,
        count: 0,
    };
    let mut layers = Layers {
        colors: Vec::new(),
        glow: camera.additive.then(Vec::new),
    };
    let mut buffer = vec![empty; (rows * dim) as usize];
    let mut pixels = Vec::with_capacity((size * size) as usize);
    for start in (0..dim).step_by(rows as usize) {
        let end = (start + rows).min(dim);
        buffer.fill(empty);
        layers.colors.clear();
        if let Some(glow) = &mut layers.glow {
            glow.clear();
        }
        for (index, triangle) in faces.iter().enumerate() {
            let [_, first, _, last] = triangle.bounds;
            for y in first.max(start)..last.min(end) {
                let row = ((y - start) * dim) as usize;
                triangle.paint(
                    scene,
                    camera,
                    index as u32,
                    y,
                    &mut buffer[row..row + dim as usize],
                    &mut layers,
                )?;
            }
        }
        for y in (0..end - start).step_by(d as usize) {
            for x in (0..dim).step_by(d as usize) {
                let mut best = u32::MAX;
                let mut pixel = Pixel {
                    triangle: EMPTY,
                    base: [0; 3],
                    light: [0; 3],
                    links: 0,
                    shadow: [0.; 2],
                };
                for dy in 0..d {
                    let i = ((y + dy) * dim + x) as usize;
                    for (dx, s) in (0..d).zip(&buffer[i..i + d as usize]) {
                        let cost =
                            (2 * dx + 1).abs_diff(d).pow(2) + (2 * dy + 1).abs_diff(d).pow(2);
                        if s.triangle != EMPTY && cost < best {
                            pixel.triangle = s.triangle;
                            best = cost;
                        }
                        s.accumulate(&mut pixel, &layers, camera.sample_weight);
                    }
                }
                pixels.push(pixel);
            }
        }
    }
    Ok(pixels)
}

fn contacts(pixels: &mut [Pixel], faces: &[Triangle], camera: &Camera) {
    let size = camera.size as usize;
    let radius = (size as f64 * 0.012).max(1.25);
    for i in 0..pixels.len() {
        let b = pixels[i].triangle;
        if b == EMPTY {
            continue;
        }
        let x = i % size;
        let y = i / size;
        for (axis, stride) in [1, size].into_iter().enumerate() {
            if i < stride || (axis == 0 && x == 0) {
                continue;
            }
            let j = i - stride;
            let a = pixels[j].triangle;
            if a == EMPTY {
                continue;
            }
            if a == b {
                pixels[i].links |= 1 << axis;
                continue;
            }
            let first = faces[a as usize].plane;
            let second = faces[b as usize].plane;
            let mut mid = [x as f64 + 0.5, y as f64 + 0.5, 1.];
            mid[axis] -= 0.5;
            let diff = sub(second, first);
            let jump = dot(diff, mid);
            let turn = diff[axis];
            if jump.abs() <= 1e-5 + 1.1 * turn.abs() {
                let normal = |p: Vertex| unit([p[0], p[1], 1.]);
                let cos = dot(normal(first), normal(second));
                if cos > 0.94 {
                    pixels[i].links |= 1 << axis;
                } else if turn > 0. {
                    let weight = turn / diff[0].hypot(diff[1]);
                    let crease = (0.50 * (1. - cos).clamp(0., 1.).sqrt() * weight) as f32;
                    pixels[i].shadow[axis] = pixels[i].shadow[axis].max(crease);
                    pixels[j].shadow[axis] = pixels[j].shadow[axis].max(crease);
                }
            } else {
                let (back, plane) = if jump > 0. { (j, first) } else { (i, second) };
                let perspective = camera.distance.map_or(1., |d| {
                    (1. + dot(plane, mid) * camera.span / (d * size as f64)).max(1e-5)
                });
                let height = jump.abs() / (perspective * radius);
                let shade = (height / (height + 0.45) / (1. + (height / 32.).powi(2))) as f32;
                pixels[back].shadow[axis] = pixels[back].shadow[axis].max(shade);
            }
        }
    }
    let decay = (-1. / radius).exp() as f32;
    let blur = (-2.4 / radius).exp() as f32;
    for smooth in [false, true] {
        for (axis, stride) in [1, size].into_iter().enumerate() {
            for reverse in [false, true] {
                for step in stride..pixels.len() {
                    let i = if reverse {
                        pixels.len() - 1 - step
                    } else {
                        step
                    };
                    let j = if reverse { i + stride } else { i - stride };
                    if pixels[i.max(j)].links & (1 << axis) == 0 {
                        continue;
                    }
                    if smooth {
                        let k = 1 - axis;
                        pixels[i].shadow[k] += (pixels[j].shadow[k] - pixels[i].shadow[k]) * blur;
                    } else {
                        pixels[i].shadow[axis] =
                            pixels[i].shadow[axis].max(pixels[j].shadow[axis] * decay);
                    }
                }
            }
        }
    }
}

pub(crate) fn render(scene: &MeshScene, args: &Value) -> Result<(RgbImage, Option<u32>)> {
    let camera = Camera::read(scene, args)?;
    let faces = triangles(scene, &camera)?;
    let mut pixels = footprint(scene, &camera, &faces)?;
    if camera.ambient > 0. && faces.len() > 1 {
        contacts(&mut pixels, &faces, &camera);
    }
    let size = camera.size;
    let samples = (camera.samples * camera.samples * u32::from(camera.sample_weight)) as f32;
    let mut margin = size;
    let mut image = RgbImage::new(size, size);
    for ((x, y, target), p) in image.enumerate_pixels_mut().zip(pixels) {
        let [a, b] = p.shadow;
        let ratio = 1. - 0.28 * (a + b - 0.7 * a * b);
        let color = std::array::from_fn(|i| {
            ((f32::from(p.base[i]) * ratio + f32::from(p.light[i])) / samples + 0.5) as u8
        });
        if color != camera.background {
            margin = margin.min(x.min(y).min(size - 1 - x.max(y)));
        }
        *target = Rgb(color);
    }
    Ok((image, (margin < size).then_some(margin)))
}

impl App {
    pub(crate) fn mesh_render(&self, args: &Value) -> Result<Value> {
        let time = crate::mesh::mesh_movie::sample_time(args, args.get("time"))?;
        let motion = mesh::MotionScene::read(self, args)?;
        let scene = motion.pose(time)?;
        let (image, margin) = render(&scene, args)?;
        let mut result = json!({"width":image.width(),"height":image.height(),"margin":margin,"blank":margin.is_none()});
        if let Some(clip) = args.get("animation") {
            result["animation"] = clip.clone();
            result["time"] = json!(time);
            result["clip_length"] = json!(motion.duration());
        }
        let png = encode_frame(&image)?;
        if let Some(path) = args["out"].as_str() {
            self.write(path, &["png"], &png)?;
            result["file"] = json!(path);
        }
        if args["preview"] != false {
            result["png_base64"] = json!(STANDARD.encode(png));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{Face, Mesh};
    use image::{Rgba, RgbaImage};

    fn panel(depth: [f64; 2]) -> MeshScene {
        let vertices = vec![
            [-1., -1., depth[0]],
            [1., -1., depth[1]],
            [1., 1., depth[1]],
            [-1., 1., depth[0]],
        ];
        let face = Face {
            indices: vec![0, 1, 2, 3],
            uv: vec![[0., 2.], [2., 2.], [2., 0.], [0., 0.]],
        };
        let texture = RgbaImage::from_fn(2, 2, |x, y| {
            Rgba(
                [
                    [255, 0, 0, 255],
                    [0, 255, 0, 255],
                    [0, 0, 255, 255],
                    [255; 4],
                ][(2 * y + x) as usize],
            )
        });
        MeshScene {
            meshes: vec![Mesh {
                name: "panel".into(),
                vertices,
                faces: vec![face],
            }],
            texture,
            emission: None,
        }
    }

    #[test]
    fn quad_projection() -> Result<()> {
        let mut scene = panel([0., 0.]);
        let mut view = json!({"size":64,"span":4,"background":"000000"});
        let (reference, margin) = render(&scene, &view)?;
        assert_eq!(margin, Some(16));
        for n in 2..=4 {
            view["samples"] = json!(n);
            assert_eq!(render(&scene, &view)?.0, reference);
        }
        assert_eq!(
            reference.pixels().filter(|p| p.0 != [0; 3]).count(),
            32 * 32
        );
        scene.meshes[0].faces[0].indices.reverse();
        assert_eq!(render(&scene, &view)?.1, None);
        Ok(())
    }

    #[test]
    fn perspective_texels() -> Result<()> {
        let scene = panel([-1., 1.]);
        let view = json!({"size":64,"span":4,"distance":3,"background":"000000"});
        let (frame, _) = render(&scene, &view)?;
        for (x, y, pixel) in frame.enumerate_pixels() {
            let px = (f64::from(x) + 0.5 - 32.) / 16.;
            let py = (32. - f64::from(y) - 0.5) / 16.;
            let u = px / (1. + px / 3.);
            let v = py / (1. + px / 3.);
            if (v.abs() - 1.).abs() < 1e-8 {
                continue;
            }
            let expected = if u.abs().max(v.abs()) > 1. {
                [false; 3]
            } else {
                let rgb = scene
                    .texture
                    .get_pixel(u32::from(u > 0.), u32::from(v < 0.));
                [0, 1, 2].map(|i| rgb[i] != 0)
            };
            assert_eq!(pixel.0.map(|n| n > 0), expected, "pixel {x},{y}");
        }
        let close = json!({"size":64,"span":4,"distance":0.5});
        assert!(render(&scene, &close)?.1.is_some());
        Ok(())
    }

    #[test]
    fn cutout_and_emission() -> Result<()> {
        let mut scene = panel([0., 0.]);
        scene.texture = RgbaImage::from_pixel(2, 2, Rgba([0, 0, 0, 128]));
        scene.texture.get_pixel_mut(0, 0)[3] = 127;
        scene.emission = Some(RgbaImage::from_pixel(2, 2, Rgba([35, 92, 217, 255])));
        for lighting in ["studio", "faceted"] {
            let view =
                json!({"size":64,"span":4,"ambient":0,"background":"000000","lighting":lighting});
            let (image, _) = render(&scene, &view)?;
            assert_eq!(image.get_pixel(20, 20).0, [0, 0, 0]);
            assert_eq!(image.get_pixel(40, 40).0, [35, 92, 217]);
        }
        Ok(())
    }

    #[test]
    fn lighting_modes() -> Result<()> {
        let scene = panel([0., 0.]);
        let mut view = json!({"size":64,"span":4,"yaw":32,"pitch":27});
        let reference = render(&scene, &view)?;
        view["lighting"] = json!("studio");
        assert_eq!(render(&scene, &view)?, reference);
        for invalid in [json!("unknown"), json!(null), json!(false)] {
            view["lighting"] = invalid;
            assert!(Camera::read(&scene, &view).is_err());
        }
        view["lighting"] = json!("faceted");
        for yaw in [-118, 0, 65] {
            view["yaw"] = json!(yaw);
            let camera = Camera::read(&scene, &view)?;
            for sign in [-1., 1.] {
                assert_eq!(camera.shade([sign, 0., 0.]), 0.71);
                assert_eq!(camera.shade([0., 0., sign]), 0.88);
            }
            assert_eq!(camera.shade([0., 1., 0.]), 1.);
            assert_eq!(camera.shade([0., -1., 0.]), 0.55);
            assert!((camera.shade(unit([0., 1., 1.])) - 0.94).abs() < 1e-12);
        }
        Ok(())
    }

    #[test]
    fn faceted_edge() -> Result<()> {
        let mut scene = panel([0., 0.]);
        scene.texture = RgbaImage::from_pixel(2, 2, Rgba([200, 200, 200, 255]));
        let mesh = &mut scene.meshes[0];
        mesh.vertices.extend([[3., -1., -0.6], [3., 1., -0.6]]);
        mesh.faces.push(Face {
            indices: vec![1, 4, 5, 2],
            uv: mesh.faces[0].uv.clone(),
        });
        let view = json!({"size":128,"span":8,"samples":2,"lighting":"faceted"});
        let (image, _) = render(&scene, &view)?;
        for y in 48..80 {
            for x in 32..96 {
                let expected = if x < 64 { 176 } else { 173 };
                assert_eq!(image.get_pixel(x, y).0, [expected; 3], "pixel {x},{y}");
            }
        }
        Ok(())
    }

    fn emissive_stack(sheets: &[([f64; 2], u8, [u8; 4])]) -> MeshScene {
        let mut texture = RgbaImage::new(sheets.len() as u32, 1);
        let mut emission = texture.clone();
        let mut meshes = Vec::new();
        for (index, &(depth, alpha, color)) in sheets.iter().enumerate() {
            let mut mesh = panel(depth).meshes.remove(0);
            let x = index as f64;
            mesh.faces[0].uv = vec![[x, 1.], [x + 1., 1.], [x + 1., 0.], [x, 0.]];
            texture.put_pixel(index as u32, 0, Rgba([0, 0, 0, alpha]));
            emission.put_pixel(index as u32, 0, Rgba(color));
            meshes.push(mesh);
        }
        MeshScene {
            meshes,
            texture,
            emission: Some(emission),
        }
    }

    #[test]
    fn translucent_ramp() -> Result<()> {
        let mut scene = panel([0., 0.]);
        let bright = [255, 1, 86, 255];
        scene.emission = Some(RgbaImage::from_pixel(16, 16, Rgba(bright)));
        scene.texture = RgbaImage::from_fn(16, 16, |x, y| Rgba([0, 0, 0, (x + 16 * y) as u8]));
        for uv in &mut scene.meshes[0].faces[0].uv {
            *uv = uv.map(|v| v * 8.);
        }
        let mut view = json!({"size":64,"span":4,"ambient":0,"background":"0000ff"});
        let cutout = render(&scene, &view)?;
        view["translucent"] = json!(false);
        assert_eq!(render(&scene, &view)?, cutout);
        view["translucent"] = json!(1);
        assert!(render(&scene, &view).is_err());
        view["translucent"] = json!(true);
        for samples in 1..=4 {
            view["samples"] = json!(samples);
            let (image, margin) = render(&scene, &view)?;
            assert_eq!(margin, Some(16));
            for y in 16..48 {
                for x in 16..48 {
                    let alpha = (x - 16) / 2 + 16 * ((y - 16) / 2);
                    let expected = [0, 1, 2].map(|i| {
                        ((u32::from(bright[i]) * alpha + [0, 0, 255][i] * (255 - alpha) + 127)
                            / 255) as u8
                    });
                    assert_eq!(
                        image.get_pixel(x, y).0,
                        expected,
                        "pixel {x},{y}, samples {samples}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn translucent_depth() -> Result<()> {
        let mut scene = emissive_stack(&[
            ([-0.5, 0.5], 128, [255, 0, 0, 255]),
            ([-2.; 2], 192, [255; 4]),
            ([-1.; 2], 255, [0, 255, 0, 255]),
            ([0.5, -0.5], 128, [0, 0, 255, 255]),
        ]);
        let view = json!({"size":64,"span":4,"center":[0,0,0],"translucent":true});
        for depth in [-1., 0., 1.] {
            for vertex in &mut scene.meshes[2].vertices {
                vertex[2] = depth;
            }
            let (image, _) = render(&scene, &view)?;
            scene.meshes.reverse();
            assert_eq!(render(&scene, &view)?.0, image);
            scene.meshes.reverse();
            for y in 16..48 {
                for x in 16..48 {
                    let mut expected = if depth < 0. {
                        [128, 63, 64]
                    } else if depth > 0. {
                        [0, 255, 0]
                    } else {
                        [128, 127, 0]
                    };
                    if x < 32 {
                        expected.swap(0, 2);
                    }
                    assert_eq!(image.get_pixel(x, y).0, expected, "pixel {x},{y}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn translucent_glow() -> Result<()> {
        let mut scene =
            emissive_stack(&[([0.; 2], 255, [0; 4]), ([0.3; 2], 85, [255, 60, 0, 128])]);
        scene.texture.put_pixel(0, 0, Rgba([200, 200, 200, 255]));
        for vertex in &mut scene.meshes[1].vertices {
            vertex[0] *= 0.5;
        }
        let mut view = json!({"size":64,"span":4,"lighting":"faceted","translucent":true});
        for (gain, inside) in [
            (0., [117, 117, 117]),
            (1., [160, 127, 117]),
            (2., [202, 137, 117]),
        ] {
            view["gain"] = json!(gain);
            let (image, _) = render(&scene, &view)?;
            for x in 16..48 {
                let expected = if (24..40).contains(&x) {
                    inside
                } else {
                    [176; 3]
                };
                assert_eq!(
                    image.get_pixel(x, 32).0,
                    expected,
                    "column {x}, gain {gain}"
                );
            }
        }
        let scene = emissive_stack(&[([0.; 2], 40, [255; 4]); 65]);
        assert!(
            render(&scene, &view)
                .unwrap_err()
                .to_string()
                .contains("overlapping")
        );
        Ok(())
    }

    #[test]
    fn additive_spark() -> Result<()> {
        let mut scene = emissive_stack(&[([0.; 2], 0, [220, 20, 90, 128])]);
        scene.texture.put_pixel(0, 0, Rgba([255, 255, 255, 0]));
        let mut view =
            json!({"size":64,"span":4,"ambient":0,"background":"0a0501","additive":true});
        assert!(render(&scene, &view).is_err());
        view["translucent"] = json!(true);
        view["additive"] = json!("true");
        assert!(render(&scene, &view).is_err());
        view["additive"] = json!(false);
        assert_eq!(render(&scene, &view)?.1, None);
        view["additive"] = json!(true);
        for samples in 1..=4 {
            view["samples"] = json!(samples);
            for (gain, rgb) in [(0, [10, 5, 1]), (1, [120, 15, 46]), (2, [231, 25, 91])] {
                view["gain"] = json!(gain);
                let (frame, margin) = render(&scene, &view)?;
                assert_eq!(margin, (gain != 0).then_some(16));
                for y in 16..48 {
                    for x in 16..48 {
                        assert_eq!(frame.get_pixel(x, y).0, rgb, "pixel {x},{y}, gain {gain}");
                    }
                }
            }
        }
        scene.emission = None;
        assert_eq!(render(&scene, &view)?.1, None);
        Ok(())
    }

    #[test]
    fn additive_layers() -> Result<()> {
        let mut scene = emissive_stack(&[
            ([0.; 2], 255, [12, 22, 32, 255]),
            ([1.; 2], 85, [15, 25, 35, 255]),
            ([0.5; 2], 0, [10, 20, 50, 255]),
            ([-1.; 2], 0, [255; 4]),
        ]);
        scene.texture.put_pixel(0, 0, Rgba([100, 150, 200, 255]));
        scene.texture.put_pixel(1, 0, Rgba([25, 75, 125, 85]));
        let mut view =
            json!({"size":64,"span":4,"lighting":"faceted","translucent":true,"additive":true});
        for (gain, rgb) in [
            (0, [66, 110, 154]),
            (1, [103, 177, 255]),
            (2, [140, 244, 255]),
        ] {
            view["gain"] = json!(gain);
            let (frame, _) = render(&scene, &view)?;
            assert_eq!(frame.get_pixel(32, 32).0, rgb);
            scene.meshes.reverse();
            assert_eq!(render(&scene, &view)?.0, frame);
            scene.meshes.reverse();
        }
        for vertex in &mut scene.meshes[0].vertices {
            vertex[2] = 2.;
        }
        view["gain"] = json!(1);
        let (frame, _) = render(&scene, &view)?;
        assert_eq!(frame.get_pixel(32, 32).0, [100, 154, 208]);
        scene.meshes.reverse();
        assert_eq!(render(&scene, &view)?.0, frame);
        Ok(())
    }

    #[test]
    fn additive_coverage() -> Result<()> {
        let mut scene = emissive_stack(&[([0.; 2], 0, [255; 4]), ([0.1; 2], 0, [255; 4])]);
        for mesh in &mut scene.meshes {
            for index in [1, 2] {
                mesh.vertices[index][0] = 0.03125;
            }
        }
        let view = json!({"size":64,"span":4,"samples":4,"center":[0,0,0],
                         "background":"000000","translucent":true,"additive":true});
        let (image, _) = render(&scene, &view)?;
        assert_eq!(image.get_pixel(31, 32).0, [255; 3]);
        assert_eq!(image.get_pixel(32, 32).0, [128; 3]);
        assert_eq!(image.get_pixel(33, 32).0, [0; 3]);
        Ok(())
    }
}
