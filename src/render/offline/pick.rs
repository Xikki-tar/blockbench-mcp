use super::{
    App, Camera, Face, Fragment, NAMES, Result, Stage, Surface, VERTS, Value, Vertex, ensure, json,
    texture,
};
use anyhow::Context;
use image::{Rgba, RgbaImage};
use std::collections::BTreeMap;

struct Hit<'a> {
    face: &'a Face,
    sample: Fragment,
}
impl Stage {
    fn trace<'a>(&self, faces: &'a [Face], x: u32, y: u32, gain: f64) -> Vec<Hit<'a>> {
        let mut hits = Vec::new();
        for face in faces {
            let [[x0, x1], [y0, y1]] = face.bounds;
            if x < x0 || x >= x1 || y < y0 || y >= y1 {
                continue;
            }
            if let Some(sample) = face.sample(
                self,
                f64::from(x) + 0.5,
                f64::from(y) + 0.5,
                f64::NEG_INFINITY,
            ) && (sample.base[3] != 0 || sample.light(gain) != [0; 3])
            {
                hits.push(Hit { face, sample });
            }
        }
        hits.sort_by(|a, b| {
            if a.sample.depth != b.sample.depth {
                return b.sample.depth.total_cmp(&a.sample.depth);
            }
            let solid_a = a.sample.base[3] == 255;
            let solid_b = b.sample.base[3] == 255;
            solid_b.cmp(&solid_a).then_with(|| {
                if solid_a {
                    a.face.panel.cmp(&b.face.panel)
                } else {
                    b.face.panel.cmp(&a.face.panel)
                }
            })
        });
        if let Some(i) = hits.iter().position(|h| h.sample.base[3] == 255) {
            hits.truncate(i + 1);
        }
        hits
    }
    fn describe(&self, hit: &Hit, world: &[[Vertex; 8]]) -> Value {
        let mat = &self.panels[hit.face.panel];
        let cube = &self.scene.cubes[mat.cube];
        let [a, b, _, d] = VERTS[mat.side].map(|i| world[mat.cube][usize::from(i)]);
        let f = &hit.sample;
        let interpolate = |a: f64, b: f64, d: f64| a + f.s * (d - a) + f.t * (b - a);
        let point: Vertex = std::array::from_fn(|i| interpolate(a[i], b[i], d[i]));
        let Surface::Atlas { face, .. } = &mat.surface else {
            return json!({"bone":cube.bone,"index":cube.index,"cube":cube.name,"cube_path":cube.path,
                "face":NAMES[mat.side],"path":cube.path,"kind":"clay","clay":true,"depth":f.depth,
                "world":point,"local":[f.s,f.t],"rgba":f.base});
        };
        let face = &cube.panels[*face];
        let coords = [0, 1].map(|i| interpolate(face.uv[0][i], face.uv[1][i], face.uv[3][i]));
        let mode = match f.base[3] {
            255 => "opaque",
            0 => "emission",
            _ => "translucent",
        };
        let uv_source = if cube.box_uv {
            format!(
                "{}/{}",
                cube.path,
                if self.scene.format == "bbmodel" {
                    "uv_offset"
                } else {
                    "uv"
                }
            )
        } else {
            format!("{}/uv", face.location)
        };
        json!({"bone":cube.bone,"index":cube.index,"cube":cube.name,"cube_path":cube.path,"box_uv":cube.box_uv,"uv_source":uv_source,
            "face":NAMES[face.side],"path":face.location,"kind":mode,"depth":f.depth,"world":point,
            "local":[f.s,f.t],"uv":coords,"corners":face.uv,"texel":f.texel,"rgba":f.base,"emission_rgba":f.glow})
    }
    fn swatch(&self, at: [u32; 2]) -> Result<String> {
        let base = self.base.as_ref().context("A swatch requires an atlas")?;
        let image = RgbaImage::from_fn(272, 272, |x, y| {
            let u = at[0] as i32 + (x / 16) as i32 - 8;
            let v = at[1] as i32 + (y / 16) as i32 - 8;
            if x / 16 == 8 && y / 16 == 8 {
                let d = (x % 16).min(y % 16).min(15 - (x % 16).max(y % 16));
                if d == 0 {
                    return Rgba([0, 0, 0, 255]);
                }
                if d <= 2 {
                    return Rgba([255, 220, 40, 255]);
                }
            }
            if u < 0 || v < 0 || u >= base.width() as i32 || v >= base.height() as i32 {
                return Rgba([19, 18, 24, 255]);
            }
            let [r, g, b, a] = base.get_pixel(u as u32, v as u32).0;
            let checker = if (x / 8 + y / 8) % 2 == 0 { 60 } else { 85 };
            let mut rgb = [r, g, b];
            for (i, c) in rgb.iter_mut().enumerate() {
                *c = ((u32::from(*c) * u32::from(a) + checker * (255 - u32::from(a)) + 127) / 255)
                    as u8;
                if let Some(emission) = &self.emission {
                    let p = emission.get_pixel(u as u32, v as u32).0;
                    *c = c.saturating_add(((u32::from(p[i]) * u32::from(p[3]) + 127) / 255) as u8);
                }
            }
            Rgba([rgb[0], rgb[1], rgb[2], 255])
        });
        texture::to_b64(&image)
    }
}
impl App {
    pub(crate) fn uv_pick(&self, args: &Value) -> Result<Value> {
        let stage = Stage::load(self, args)?;
        let time = args["time"].as_f64().unwrap_or(0.);
        let camera = Camera::read(args, stage.fit(time, args)?)?;
        let limit = args["limit"].as_u64().unwrap_or(8);
        ensure!((1..=64).contains(&limit), "Use limit 1..64");
        let value = |k: &str| {
            args[k]
                .as_u64()
                .filter(|n| *n < u64::from(camera.size))
                .map(|n| n as u32)
                .context("Pixel outside image")
        };
        let (x, y) = (value("x")?, value("y")?);
        let poses = stage.scene.pose(time)?;
        let world = stage.scene.vertices(&poses)?;
        let faces = stage.faces(&camera, &world, &poses);
        let d = camera.samples;
        let exact = args
            .get("sample")
            .map(|v| {
                serde_json::from_value::<[u32; 2]>(v.clone()).context("Expected [sx,sy] subpixel")
            })
            .transpose()?;
        ensure!(
            exact.is_none_or(|[x, y]| x < d && y < d),
            "Invalid subpixel index"
        );
        let mut counts = BTreeMap::new();
        let mut traces = Vec::new();
        let mut coverage = 0;
        for dy in 0..d {
            for dx in 0..d {
                let hits = stage.trace(&faces, x * d + dx, y * d + dy, camera.gain);
                let key = hits.first().map(|h| (h.face.panel, h.sample.texel));
                if let Some(k) = key {
                    coverage += 1;
                    *counts.entry(k).or_insert(0_u32) += 1;
                }
                traces.push(([dx, dy], key, hits));
            }
        }
        let (sample, _, hits) = traces
            .iter()
            .filter(|(pos, _, _)| exact.is_none_or(|p| p == *pos))
            .max_by_key(|([dx, dy], key, _)| {
                let dist = |v: &u32| (2 * v + 1).abs_diff(d).pow(2);
                (
                    key.map_or(0, |k| counts[&k]),
                    std::cmp::Reverse(dist(dx) + dist(dy)),
                )
            })
            .context("No sample")?;
        let layers: Vec<_> = hits
            .iter()
            .take(limit as usize)
            .map(|h| stage.describe(h, &world))
            .collect();
        let mut result = json!({"hit":layers.first(),"layers":layers,"layers_total":hits.len(),"truncated":hits.len()>limit as usize,
            "camera":camera.settings(),"pixel":[x,y],"sample":sample,"covered_samples":coverage,"total_samples":d*d,
            "time":time,"atlas":stage.base.as_ref().map(RgbaImage::dimensions)});
        if args["preview"] == true
            && let Some(texel) = hits.first().and_then(|hit| hit.sample.texel)
        {
            result["png_base64"] = json!(stage.swatch(texel)?);
        }
        Ok(result)
    }
}
