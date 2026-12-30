mod converter;

use crate::{App, storage::text};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader, Rgba, RgbaImage};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, io::Cursor};

pub const EDGE: u32 = 2048;
pub type Pixel = Rgba<u8>;

pub fn color(raw: &str) -> Result<Pixel> {
    let s = raw.strip_prefix('#').unwrap_or(raw);
    ensure!(
        (s.len() == 6 || s.len() == 8) && s.bytes().all(|b| b.is_ascii_hexdigit()),
        "Expected RRGGBB or RRGGBBAA, got {raw}"
    );
    let mut out = [255; 4];
    for (i, p) in out.iter_mut().take(s.len() / 2).enumerate() {
        *p = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)?;
    }
    Ok(Rgba(out))
}

pub fn decode(bytes: &[u8]) -> Result<RgbaImage> {
    let read = || ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let (w, h) = read().into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && w <= EDGE && h <= EDGE,
        "PNG must be 1..={EDGE} per axis"
    );
    Ok(read().decode()?.into_rgba8())
}

pub fn encode(image: &RgbaImage) -> Result<Vec<u8>> {
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png)?;
    Ok(bytes.into_inner())
}

pub fn from_b64(s: &str) -> Result<RgbaImage> {
    decode(&STANDARD.decode(s.strip_prefix("data:image/png;base64,").unwrap_or(s))?)
}

pub fn to_b64(image: &RgbaImage) -> Result<String> {
    Ok(STANDARD.encode(encode(image)?))
}

fn number(op: &Value, key: &str, limit: u32) -> Result<u32> {
    let n = op[key]
        .as_u64()
        .with_context(|| format!("Expected unsigned {key}"))?;
    ensure!(n < limit as u64, "{key}={n} outside 0..{limit}");
    Ok(n as u32)
}

fn line(img: &mut RgbaImage, start: (u32, u32), end: (u32, u32), ink: Pixel) {
    let (mut x, mut y) = (start.0 as i32, start.1 as i32);
    let (tx, ty) = (end.0 as i32, end.1 as i32);
    let dx = (tx - x).abs();
    let dy = -(ty - y).abs();
    let mut err = dx + dy;
    loop {
        img.put_pixel(x as u32, y as u32, ink);
        if x == tx && y == ty {
            break;
        }
        let e = 2 * err;
        if e >= dy {
            err += dy;
            x += (tx - x).signum();
        }
        if e <= dx {
            err += dx;
            y += (ty - y).signum();
        }
    }
}

pub fn paint(img: &mut RgbaImage, ops: &[Value]) -> Result<()> {
    ensure!(ops.len() <= 8192, "At most 8192 paint operations");
    let (w, h) = img.dimensions();
    let mut budget = 64_000_000u64;
    for op in ops {
        let action = text(op, "op")?;
        let (x, y) = if action == "replace" || action == "fill" {
            (0, 0)
        } else {
            (number(op, "x", w)?, number(op, "y", h)?)
        };
        let ink = || color(text(op, "color")?);
        match action {
            "pixel" => img.put_pixel(x, y, ink()?),
            "rect" | "fill" => {
                let (dx, dy) = if action == "fill" {
                    (w, h)
                } else {
                    (
                        number(op, "width", w - x + 1)?,
                        number(op, "height", h - y + 1)?,
                    )
                };
                ensure!(dx > 0 && dy > 0, "Empty rectangle");
                budget = budget
                    .checked_sub(u64::from(dx * dy))
                    .context("Paint budget exceeded")?;
                let pixel = ink()?;
                for j in y..y + dy {
                    for i in x..x + dx {
                        img.put_pixel(i, j, pixel);
                    }
                }
            }
            "line" => line(
                img,
                (x, y),
                (number(op, "x2", w)?, number(op, "y2", h)?),
                ink()?,
            ),
            "replace" => {
                budget = budget
                    .checked_sub(u64::from(w * h))
                    .context("Paint budget exceeded")?;
                let from = color(text(op, "from")?)?;
                let to = ink()?;
                for p in img.pixels_mut() {
                    if *p == from {
                        *p = to;
                    }
                }
            }
            "stamp" => {
                let palette = op["palette"].as_object().context("Missing stamp palette")?;
                let mut map = HashMap::new();
                for (symbol, hex) in palette {
                    ensure!(
                        symbol.chars().count() == 1,
                        "Each palette key must be one character"
                    );
                    map.insert(
                        symbol.chars().next().unwrap(),
                        color(hex.as_str().context("Expected hex color")?)?,
                    );
                }
                let rows = op["rows"].as_array().context("Missing stamp rows")?;
                ensure!(
                    !rows.is_empty() && rows.len() <= (h - y) as usize,
                    "Stamp height outside texture"
                );
                let mut width = None;
                for (j, row) in rows.iter().enumerate() {
                    let row = row.as_str().context("Each stamp row must be a string")?;
                    let n = row.chars().count();
                    ensure!(
                        n > 0 && n <= (w - x) as usize && width.is_none_or(|v| v == n),
                        "Stamp rows must fit and have equal widths"
                    );
                    width = Some(n);
                    for (i, c) in row.chars().enumerate() {
                        if c == '.' && !map.contains_key(&c) {
                            continue;
                        }
                        img.put_pixel(
                            x + i as u32,
                            y + j as u32,
                            *map.get(&c)
                                .with_context(|| format!("Unknown palette key {c}"))?,
                        );
                    }
                }
            }
            _ => bail!("Unknown paint operation {action}"),
        }
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct Region {
    x: u32,
    y: u32,
    end_x: u32,
    end_y: u32,
    flip_x: bool,
    flip_y: bool,
    rotation: u16,
    shared: usize,
}

impl Region {
    fn paint_face(
        &self,
        atlas: &mut RgbaImage,
        ops: &[Value],
        allow_shared: bool,
    ) -> Result<RgbaImage> {
        ensure!(
            self.x < self.end_x
                && self.end_x <= atlas.width()
                && self.y < self.end_y
                && self.end_y <= atlas.height(),
            "Face is empty or outside its atlas"
        );
        ensure!(
            ops.is_empty() || allow_shared || self.shared == 0,
            "{} other faces use these pixels. Inspect the face first, then set allow_shared=true or use uv_pack",
            self.shared
        );
        ensure!(
            matches!(self.rotation, 0 | 90 | 180 | 270),
            "Unsupported face rotation"
        );
        let (w, h) = (self.end_x - self.x, self.end_y - self.y);
        let (cols, rows) = if self.rotation % 180 == 90 {
            (h, w)
        } else {
            (w, h)
        };
        let position = |x: u32, y: u32| {
            let (u, v) = match self.rotation {
                90 => (y, h - 1 - x),
                180 => (w - 1 - x, h - 1 - y),
                270 => (w - 1 - y, x),
                _ => (x, y),
            };
            (
                if self.flip_x {
                    self.end_x - 1 - u
                } else {
                    self.x + u
                },
                if self.flip_y {
                    self.end_y - 1 - v
                } else {
                    self.y + v
                },
            )
        };
        let mut face = RgbaImage::from_fn(cols, rows, |x, y| {
            let (u, v) = position(x, y);
            *atlas.get_pixel(u, v)
        });
        paint(&mut face, ops)?;
        if !ops.is_empty() {
            for (x, y, color) in face.enumerate_pixels() {
                let (u, v) = position(x, y);
                atlas.put_pixel(u, v, *color);
            }
        }
        Ok(face)
    }
}

impl App {
    fn paste_layers(&self, img: &mut RgbaImage, layers: &Value) -> Result<()> {
        let sources = layers.as_array().context("Expected layers array")?;
        ensure!((1..=64).contains(&sources.len()), "Use 1..64 PNG layers");
        let mut pixels = 0_u64;
        for layer in sources {
            for key in layer
                .as_object()
                .context("Expected PNG layer object")?
                .keys()
            {
                ensure!(
                    matches!(key.as_str(), "source" | "x" | "y" | "crop"),
                    "Unknown layer field {key}"
                );
            }
            let x = number(layer, "x", img.width())?;
            let y = number(layer, "y", img.height())?;
            let tile = decode(&self.read(text(layer, "source")?, &["png"])?)?;
            let (width, height) = tile.dimensions();
            pixels += u64::from(width) * u64::from(height);
            ensure!(pixels <= 16_777_216, "Too many source pixels");
            let [sx, sy, w, h] = match layer.get("crop") {
                None => [0, 0, width, height],
                Some(crop) => <[u32; 4]>::deserialize(crop)
                    .context("Expected crop [x, y, width, height] in unsigned pixels")?,
            };
            ensure!(
                w > 0 && h > 0 && sx < width && sy < height && w <= width - sx && h <= height - sy,
                "Layer crop empty or outside source PNG"
            );
            ensure!(
                w <= img.width() - x && h <= img.height() - y,
                "Layer outside canvas"
            );
            let region = image::imageops::crop_imm(&tile, sx, sy, w, h);
            image::imageops::replace(img, &*region, x.into(), y.into());
        }
        Ok(())
    }

    pub fn paint_tool(&self, a: &Value) -> Result<Value> {
        let mut params = a.clone();
        let live = a.get("project").is_some();
        let source = a.get("source").is_some();
        let blank = a.get("width").is_some() || a.get("height").is_some();
        ensure!(!source || !blank, "Choose a PNG or canvas size");
        ensure!(
            blank || a.get("layers").is_none(),
            "Layers require a new canvas"
        );
        ensure!(
            a.get("face").is_none() || (live && !source && !blank),
            "Face coordinates require a live project texture"
        );
        ensure!(
            a.get("background").is_none() || blank,
            "Background requires a new canvas"
        );
        ensure!(
            live || a.get("texture").is_none(),
            "Texture selector requires a live project"
        );
        let mut focus = None;
        let mut img = if source {
            decode(&self.read(text(a, "source")?, &["png"])?)?
        } else if blank {
            let w = number(a, "width", EDGE + 1)?;
            let h = number(a, "height", EDGE + 1)?;
            ensure!(w > 0 && h > 0, "Empty canvas");
            RgbaImage::from_pixel(w, h, color(a["background"].as_str().unwrap_or("00000000"))?)
        } else if live {
            let state = self.editor("read_texture", a)?;
            params["revision"] = state["revision"].clone();
            params["texture"] = state["texture"].clone();
            if a.get("face").is_some() {
                focus = Some(
                    state
                        .get("face")
                        .context("Face editing requires the current plugin")?
                        .clone(),
                );
            }
            from_b64(text(&state, "data")?)?
        } else {
            bail!("Provide source, project or width and height")
        };
        if let Some(layers) = a.get("layers") {
            self.paste_layers(&mut img, layers)?;
        }
        let ops = if let Some(ops) = a.get("operations") {
            ops.as_array()
                .context("Expected operations array")?
                .as_slice()
        } else {
            &[]
        };
        let mut response = json!({"operations":ops.len()});
        let patch;
        let preview = if let Some(face) = focus {
            let region: Region =
                serde_json::from_value(face.clone()).context("Invalid face boundary")?;
            patch = region.paint_face(&mut img, ops, a["allow_shared"] == true)?;
            response["face"] = face;
            response["atlas_size"] = json!([img.width(), img.height()]);
            &patch
        } else {
            paint(&mut img, ops)?;
            &img
        };
        response["width"] = json!(preview.width());
        response["height"] = json!(preview.height());
        let upload = live && (!ops.is_empty() || blank || source);
        let pending = if let Some(name) = a["out"].as_str() {
            response["file"] = json!(name);
            Some(self.stage(name, &["png"], &encode(&img)?)?)
        } else {
            None
        };
        if upload {
            params["data"] = json!(to_b64(&img)?);
            params.as_object_mut().unwrap().remove("operations");
            response["editor"] = self.editor("put_texture", &params)?;
        }
        if let Some((file, path)) = pending {
            file.persist_noclobber(path).context(if upload {
                "Paint succeeded in Blockbench, but saving the PNG failed"
            } else {
                "Cannot save PNG"
            })?;
        }
        if a["preview"] != false {
            response["png_base64"] = json!(to_b64(preview)?);
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_turns() -> Result<()> {
        for rotation in [0, 90, 180, 270] {
            for flip_x in [false, true] {
                for flip_y in [false, true] {
                    let mut atlas =
                        RgbaImage::from_fn(9, 8, |x, y| Rgba([x as u8, y as u8, 0, 255]));
                    let mut reference = image::imageops::crop_imm(&atlas, 2, 1, 6, 3).to_image();
                    if flip_x {
                        reference = image::imageops::flip_horizontal(&reference);
                    }
                    if flip_y {
                        reference = image::imageops::flip_vertical(&reference);
                    }
                    for _ in 0..rotation / 90 {
                        reference = image::imageops::rotate90(&reference);
                    }
                    let region = Region {
                        x: 2,
                        y: 1,
                        end_x: 8,
                        end_y: 4,
                        rotation,
                        flip_x,
                        flip_y,
                        shared: 0,
                    };
                    assert_eq!(region.paint_face(&mut atlas, &[], false)?, reference);
                    let [x, y, _, _] = reference.get_pixel(0, 0).0;
                    let original = atlas.clone();
                    let ops = [json!({"op":"pixel","x":0,"y":0,"color":"ff00ff"})];
                    region.paint_face(&mut atlas, &ops, false)?;
                    assert_eq!(
                        atlas.get_pixel(x.into(), y.into()),
                        &Rgba([255, 0, 255, 255])
                    );
                    assert_eq!(
                        atlas
                            .pixels()
                            .zip(original.pixels())
                            .filter(|(a, b)| a != b)
                            .count(),
                        1
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn paint_bounds() -> Result<()> {
        let mut img = RgbaImage::new(8, 8);
        let invalid = [
            json!({"op":"rect","x":7,"y":0,"width":2,"height":3,"color":"111111"}),
            json!({"op":"stamp","x":1,"y":1,"rows":["a","aa"],"palette":{"a":"00ff00"}}),
            json!({"op":"replace","from":"zzzzzz","color":"ffaa11"}),
            json!({"op":"line","x":0,"y":0,"x2":8,"y2":0,"color":"ffffff"}),
        ];
        for op in invalid {
            assert!(paint(&mut img, &[op]).is_err());
        }
        paint(
            &mut img,
            &[json!({"op":"line","x":7,"y":0,"x2":0,"y2":7,"color":"12345678"})],
        )?;
        assert_eq!(img.get_pixel(3, 4), &Rgba([0x12, 0x34, 0x56, 0x78]));
        Ok(())
    }
}
