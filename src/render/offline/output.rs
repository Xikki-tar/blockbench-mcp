use super::{App, Camera, Stage, Value, json, json_bytes, text};
use crate::render::render_frames::FrameBatch;
use crate::render::sequence::{movie_limits, movie_rate};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{
    ImageEncoder, RgbImage,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

pub(crate) fn encode(image: &RgbImage) -> Result<Vec<u8>> {
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Sub).write_image(
        image,
        image.width(),
        image.height(),
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(png)
}
struct Shot {
    time: f64,
    camera: Camera,
}
struct Batch {
    shots: Vec<Shot>,
    fps: u64,
    workers: usize,
    pixels: u64,
}
fn timeline(stage: &Stage, args: &Value, fps: u64, maximum: u64) -> Result<Vec<f64>> {
    let mut times = vec![];
    if let Some(list) = args["times"].as_array() {
        ensure!(
            args.get("start").is_none()
                && args.get("duration").is_none()
                && args.get("time").is_none(),
            "Choose times or a time range"
        );
        ensure!(
            !list.is_empty() && list.len() <= maximum as usize,
            "Invalid number of frames"
        );
        for v in list {
            times.push(v.as_f64().context("Expected numeric time")?);
        }
    } else if let Some(time) = args["time"].as_f64() {
        ensure!(
            args.get("start").is_none() && args.get("duration").is_none(),
            "Choose time or a time range"
        );
        times.push(time);
    } else if !stage.scene.animated {
        ensure!(
            args.get("start").is_none() && args.get("duration").is_none(),
            "A time range requires an animation"
        );
        let count = args["camera_path"].as_array().map_or(1, Vec::len);
        ensure!(
            (1..=maximum as usize).contains(&count),
            "Invalid camera path length"
        );
        times.resize(count, 0.);
    } else {
        let start = args["start"].as_f64().unwrap_or(0.);
        let duration = args["duration"]
            .as_f64()
            .or_else(|| stage.scene.duration.map(|d| d - start))
            .context("Supply duration for a clip with no length")?;
        ensure!(
            duration > 0.
                && duration + start <= 1000. + 1e-8
                && stage
                    .scene
                    .duration
                    .is_none_or(|d| start + duration <= d + 1e-8),
            "Duration exceeds animation"
        );
        let count = (fps as f64 * duration).round().max(1.) as u64;
        ensure!(count <= maximum, "Movie exceeds {maximum} frames");
        times.extend((0..count).map(|i| start + i as f64 / fps as f64));
    }
    for &time in &times {
        stage.scene.check_time(time)?;
    }
    Ok(times)
}

fn checkpoint_key(app: &App, args: &Value) -> Result<String> {
    let mut fields = args.clone();
    for key in [
        "out",
        "checkpoint",
        "resume",
        "max_new",
        "preview",
        "workers",
        "format",
    ] {
        fields.as_object_mut().unwrap().remove(key);
    }
    let mut hash = Sha256::new()
        .chain_update(b"render_offline:")
        .chain_update(env!("CARGO_PKG_VERSION"));
    hash.update(Sha256::digest(serde_json::to_vec(&fields)?));
    let source = app.read_geometry(text(args, "source")?)?;
    hash.update(Sha256::digest(serde_json::to_vec(&source)?));
    for field in ["animations", "texture", "emission"] {
        if let Some(file) = args[field].as_str() {
            hash.update(Sha256::digest(app.read(file, &["png", "json", "bbmodel"])?));
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn checked_margin(image: &image::RgbaImage, background: [u8; 3]) -> Option<u32> {
    let size = image.width();
    let mut margin = size;
    for (x, y, pixel) in image.enumerate_pixels() {
        if pixel.0[..3] != background {
            margin = margin.min(x.min(y).min(size - 1 - x.max(y)));
        }
    }
    (margin < size).then_some(margin)
}
struct Progress {
    frames: Option<FrameBatch>,
    margins: std::collections::BTreeMap<usize, Option<u32>>,
    max_new: usize,
}
impl Progress {
    fn prepare(
        app: &App,
        args: &Value,
        signature: Option<String>,
        batch: &Batch,
        dir: &Path,
    ) -> Result<Self> {
        let count = batch.shots.len();
        let mut state = Self {
            frames: None,
            margins: Default::default(),
            max_new: count,
        };
        if let Some(sig) = signature {
            let out = text(args, "checkpoint")?;
            app.path(&format!("{out}/frame_0000.sha256"), &["sha256"], false)?;
            let limit = args["max_new"].as_u64().unwrap_or(count as u64);
            ensure!((1..=1920).contains(&limit), "Use max_new 1..1920");
            state.max_new = limit as usize;
            ensure!(
                checkpoint_key(app, args)? == sig,
                "Offline inputs changed during loading"
            );
            let mut frames = FrameBatch::new(out, count, sig);
            let first = &batch.shots[0].camera;
            if args["resume"] == true {
                frames.resume(app, out, first.size, |i, png, img| {
                    state
                        .margins
                        .insert(i, checked_margin(img, batch.shots[i].camera.background));
                    fs::write(dir.join(format!("frame_{i:04}.png")), png)?;
                    Ok(())
                })?;
            } else {
                let camera = json!({"center":first.center,"span":first.span,"renderer":"render_offline","version":env!("CARGO_PKG_VERSION"),"request":args});
                frames.begin(app, out, camera)?;
            }
            state.frames = Some(frames);
        }
        Ok(state)
    }
}

impl Batch {
    fn read(stage: &Stage, args: &Value, format: &str) -> Result<Self> {
        let fps = args["fps"].as_u64().unwrap_or(25);
        ensure!((1..=50).contains(&fps), "Expected fps 1..50");
        let (max_frames, max_millions) = movie_limits(format);
        let times = timeline(stage, args, fps, max_frames)?;
        let path = args["camera_path"].as_array();
        ensure!(
            path.is_none_or(|p| p.len() == times.len()),
            "Expected one camera per frame"
        );
        let mut settings = json!({});
        for key in [
            "center",
            "span",
            "distance",
            "pitch",
            "yaw",
            "background",
            "ambient",
            "gain",
            "samples",
            "size",
        ] {
            if let Some(value) = args.get(key) {
                settings[key] = value.clone();
            }
        }
        let mut fit = None;
        let mut shots = vec![];
        for (i, time) in times.iter().copied().enumerate() {
            let mut view = settings.clone();
            if let Some(path) = path {
                for (field, v) in path[i].as_object().context("Expected a camera object")? {
                    ensure!(
                        matches!(
                            field.as_str(),
                            "center" | "span" | "distance" | "pitch" | "yaw"
                        ),
                        "Unknown camera setting {field}"
                    );
                    view[field] = v.clone();
                }
            }
            if fit.is_none() {
                fit = Some(stage.fit(time, &view)?);
            }
            let camera = Camera::read(&view, fit.unwrap())?;
            shots.push(Shot { time, camera });
        }
        let camera = &shots[0].camera;
        let size = u64::from(camera.size);
        let pixels = size * size * shots.len() as u64;
        ensure!(
            pixels <= max_millions * 1_000_000
                && pixels * u64::from(camera.samples).pow(2) <= 6_000_000_000,
            "Sequence exceeds pixel or supersampling limit"
        );
        if matches!(format, "mp4" | "both") {
            ensure!(size.is_multiple_of(2), "MP4 requires an even size");
        }
        let default = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(4);
        let workers = args["workers"].as_u64().unwrap_or(default as u64);
        ensure!((1..=8).contains(&workers), "Use 1..8 workers");
        let workers = (workers as usize).min(shots.len());
        Ok(Self {
            shots,
            fps,
            pixels,
            workers,
        })
    }
    fn capture(
        &self,
        app: &App,
        stage: &Stage,
        dir: &Path,
        progress: &mut Progress,
    ) -> Result<Value> {
        let next = AtomicUsize::new(0);
        let stopped = AtomicBool::new(false);
        let reused = progress.margins.len();
        let pending: Vec<_> = (0..self.shots.len())
            .filter(|i| !progress.margins.contains_key(i))
            .take(progress.max_new)
            .collect();
        let workers = self.workers.min(pending.len());
        std::thread::scope(|scope| -> Result<()> {
            let (send, recv) = std::sync::mpsc::sync_channel(workers.max(1));
            let mut handles = vec![];
            for _ in 0..workers {
                let sender = send.clone();
                let next = &next;
                let pending = &pending;
                let stopped = &stopped;
                handles.push(scope.spawn(move || {
                    while !stopped.load(Ordering::Relaxed) {
                        let Some(&i) = pending.get(next.fetch_add(1, Ordering::Relaxed)) else {
                            break;
                        };
                        let shot = &self.shots[i];
                        let result = stage
                            .raster(shot.time, &shot.camera)
                            .and_then(|(image, margin)| Ok((i, encode(&image)?, margin)))
                            .with_context(|| format!("Frame {i}"));
                        if result.is_err() {
                            stopped.store(true, Ordering::Relaxed);
                        }
                        if sender.send(result).is_err() {
                            break;
                        }
                    }
                }));
            }
            drop(send);
            for result in recv {
                let (i, png, margin) = result?;
                if let Some(cache) = &progress.frames {
                    cache.store_frame(app, i, &png)?;
                }
                fs::write(dir.join(format!("frame_{i:04}.png")), &png)?;
                progress.margins.insert(i, margin);
            }
            for handle in handles {
                handle.join().ok().context("Render worker failed")?;
            }
            Ok(())
        })?;
        let samples = &progress.margins;
        let count = self.shots.len();
        ensure!(
            samples.len() == reused + pending.len(),
            "Incomplete frame batch"
        );
        let mut blank = vec![];
        let mut edge = vec![];
        for (i, m) in samples {
            match m {
                None => blank.push(*i),
                Some(0) => edge.push(*i),
                _ => (),
            }
        }
        let first = &self.shots[0];
        let seconds = count as f64 / self.fps as f64;
        Ok(
            json!({"frames":count,"fps":self.fps,"width":first.camera.size,"height":first.camera.size,"workers":workers,
            "captured":pending.len(),"reused":reused,"remaining":count-samples.len(),"complete":count==samples.len(),
            "duration":seconds,"output_seconds":seconds,"start":first.time,"last_time":self.shots.last().unwrap().time,
            "margin":samples.values().flatten().min(),"blank_frames":blank,"edge_frames":edge,
            "camera":first.camera.settings(),"animation":stage.scene.animation,"clip_length":stage.scene.duration,"format":stage.scene.format,
            "cubes":stage.active.len(),"faces":stage.panels.len()}),
        )
    }
}
impl App {
    pub(crate) fn render_offline(&self, args: &Value) -> Result<Value> {
        let signature = if let Some(dir) = args["checkpoint"].as_str() {
            let out = text(args, "out")?;
            let a = Path::new(dir);
            let b = Path::new(out);
            ensure!(
                !a.starts_with(b) && !b.starts_with(a),
                "Use separate output and checkpoint folders"
            );
            self.path(dir, &[], false)?;
            Some(checkpoint_key(self, args)?)
        } else {
            ensure!(
                args["resume"] != true && args.get("max_new").is_none(),
                "Resume and max_new require checkpoint"
            );
            None
        };
        let stage = Stage::load(self, args)?;
        let format = args["format"].as_str().unwrap_or(
            if args.get("times").is_some() || args.get("camera_path").is_some() {
                "frames"
            } else {
                "png"
            },
        );
        if format == "png" {
            for key in [
                "times",
                "camera_path",
                "start",
                "duration",
                "fps",
                "workers",
                "checkpoint",
                "resume",
                "max_new",
            ] {
                ensure!(
                    args.get(key).is_none(),
                    "Parameter {key} requires a sequence format"
                );
            }
            let time = args["time"].as_f64().unwrap_or(0.);
            let camera = Camera::read(args, stage.fit(time, args)?)?;
            let (image, margin) = stage.raster(time, &camera)?;
            let png = encode(&image)?;
            let mut view = camera.settings();
            view["time"] = json!(time);
            for k in [
                "source",
                "clay",
                "texture",
                "animations",
                "animation",
                "bones",
                "emission",
            ] {
                if let Some(v) = args.get(k) {
                    view[k] = v.clone();
                }
            }
            let mut result = json!({"width":camera.size,"height":camera.size,"format":stage.scene.format,"time":time,"margin":margin,"blank":margin.is_none(),"camera":camera.settings(),"view":view,
                "animation":stage.scene.animation,"clip_length":stage.scene.duration,"cubes":stage.active.len(),"faces":stage.panels.len()});
            if let Some(path) = args["out"].as_str() {
                self.write(path, &["png"], &png)?;
                result["file"] = json!(path);
            }
            if args["preview"] != false {
                result["png_base64"] = json!(STANDARD.encode(png));
            }
            return Ok(result);
        }
        let out = text(args, "out")?;
        let batch = Batch::read(&stage, args, format)?;
        let dest = self.path(out, &[], true)?;
        ensure!(
            !dest.exists(),
            "Output already exists. Choose a new folder."
        );
        let temp = tempfile::tempdir_in(dest.parent().context("Expected folder parent")?)?;
        let mut progress = Progress::prepare(self, args, signature, &batch, temp.path())?;
        let mut report = batch.capture(self, &stage, temp.path(), &mut progress)?;
        if let Some(checkpoint) = args.get("checkpoint") {
            report["checkpoint"] = checkpoint.clone();
        }
        if report["complete"] == false {
            return Ok(json!({"capture":report,"files":[]}));
        }
        if format == "frames" {
            let frames: Vec<_> = (0..batch.shots.len())
                .map(|i| format!("{out}/frame_{i:04}.png"))
                .collect();
            let mut files = frames.clone();
            let mut settings = args.clone();
            settings.as_object_mut().unwrap().remove("out");
            report["settings"] = settings;
            fs::write(temp.path().join("capture.json"), json_bytes(&report)?)?;
            files.push(format!("{out}/capture.json"));
            let image = if args["preview"] == true {
                Some(STANDARD.encode(fs::read(temp.path().join("frame_0000.png"))?))
            } else {
                None
            };
            let mut result = self.finish_folder(temp, &dest, files)?;
            result["capture"] = report;
            result["frames"] = json!(frames);
            if let Some(image) = image {
                result["png_base64"] = json!(image);
            }
            Ok(result)
        } else {
            movie_rate(
                &mut report,
                format,
                batch.shots.len() as u64,
                batch.pixels,
                batch.fps,
            );
            self.publish_movie(args, temp.path(), report)
        }
    }
}
