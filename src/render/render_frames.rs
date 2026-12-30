use crate::{
    App,
    render::sequence,
    storage::{json_bytes, text},
    texture,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Write,
    os::unix::fs::MetadataExt,
};

pub(crate) struct FrameBatch {
    paths: Vec<String>,
    digests: Vec<Option<Vec<u8>>>,
    ready: BTreeSet<usize>,
    manifest: Vec<u8>,
    signature: String,
    lock: Option<File>,
}

pub(crate) fn validate_camera(args: &Value) -> Result<()> {
    if let Some(yaw) = args.get("yaw") {
        ensure!(
            yaw.as_f64()
                .is_some_and(|v| (v * std::f64::consts::PI).is_finite()),
            "Invalid yaw"
        );
    }
    if let Some(center) = args.get("center") {
        let coords = center.as_array().context("Expected camera center")?;
        ensure!(
            coords.len() == 3
                && coords
                    .iter()
                    .all(|v| v.as_f64().is_some_and(|n| n.abs() <= 65536.)),
            "Invalid camera center"
        );
    }
    for (field, min, max) in [
        ("span", 0.001, 131072.),
        ("distance", 0.01, 65536.),
        ("pitch", -90., 90.),
        ("ambient", 0., 1.),
        ("gain", 0., 2.),
    ] {
        if let Some(value) = args.get(field) {
            ensure!(
                value.as_f64().is_some_and(|n| (min..=max).contains(&n)),
                "Invalid {field}"
            );
        }
    }
    if let Some(bg) = args["background"].as_str() {
        ensure!(texture::color(bg)?[3] == 255, "Use an opaque background");
    }
    Ok(())
}

fn frame_digest(manifest: &[u8], index: usize, png: &[u8]) -> Vec<u8> {
    let hash = Sha256::new()
        .chain_update(manifest)
        .chain_update((index as u64).to_le_bytes())
        .chain_update(png)
        .finalize();
    format!("{hash:x}").into_bytes()
}

impl FrameBatch {
    pub(crate) fn new(out: &str, count: usize, signature: String) -> Self {
        Self {
            paths: (0..count)
                .map(|i| format!("{out}/frame_{i:04}.png"))
                .collect(),
            digests: vec![None; count],
            ready: BTreeSet::new(),
            manifest: Vec::new(),
            signature,
            lock: None,
        }
    }

    pub(crate) fn begin(&mut self, app: &App, out: &str, mut camera: Value) -> Result<()> {
        camera["signature"] = json!(self.signature);
        self.manifest = json_bytes(&camera)?;
        app.folder(out, vec![("capture.json".into(), self.manifest.clone())])?;
        self.lock_folder(app, out)
    }

    pub(crate) fn store_frame(&self, app: &App, i: usize, png: &[u8]) -> Result<()> {
        let digest = frame_digest(&self.manifest, i, png);
        if let Some(previous) = &self.digests[i] {
            ensure!(
                digest == *previous,
                "New frame {i} differs from its stored checksum"
            );
        } else {
            self.write_part(
                app,
                &format!("{}.sha256", self.paths[i].trim_end_matches(".png")),
                &digest,
            )?;
        }
        self.write_part(app, &self.paths[i], png)
    }
    fn lock_folder(&mut self, app: &App, out: &str) -> Result<()> {
        let dir = app.path(out, &[], false)?;
        ensure!(dir.is_dir(), "Expected an existing frame folder");
        let lock = File::open(dir)?;
        lock.try_lock().context("Frame folder is in use")?;
        self.lock = Some(lock);
        Ok(())
    }

    fn write_part(&self, app: &App, name: &str, bytes: &[u8]) -> Result<()> {
        let target = app.path(name, &["png", "sha256"], false)?;
        let dir = target.parent().context("Expected frame folder")?;
        let parent = dir.parent().context("Expected frame folder parent")?;
        let mut part = tempfile::Builder::new()
            .prefix(".bb_frame_")
            .tempfile_in(parent)?;
        part.write_all(bytes)?;
        let original = self
            .lock
            .as_ref()
            .context("Frame folder not locked")?
            .metadata()?;
        let current = fs::symlink_metadata(dir)?;
        ensure!(
            (original.dev(), original.ino()) == (current.dev(), current.ino()),
            "Frame folder replaced during capture"
        );
        part.persist_noclobber(target)
            .with_context(|| format!("Cannot publish {name} without replacing files"))?;
        Ok(())
    }

    pub(crate) fn resume(
        &mut self,
        app: &App,
        out: &str,
        size: u32,
        mut accept: impl FnMut(usize, &[u8], &image::RgbaImage) -> Result<()>,
    ) -> Result<Value> {
        self.lock_folder(app, out)?;
        let mut names = BTreeSet::new();
        for item in fs::read_dir(app.path(out, &[], false)?)? {
            let entry = item?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("Invalid frame filename"))?;
            ensure!(
                entry.file_type()?.is_file() && entry.metadata()?.nlink() == 1,
                "Unexpected entry in frame folder: {name:?}"
            );
            names.insert(name);
            ensure!(
                names.len() <= self.paths.len() * 2 + 1,
                "Unexpected files in frame folder"
            );
        }
        ensure!(names.remove("capture.json"), "Missing frame manifest");
        self.manifest = app.read(&format!("{out}/capture.json"), &["json"])?;
        let camera: Value = serde_json::from_slice(&self.manifest)?;
        ensure!(
            camera["signature"] == self.signature,
            "Capture parameters differ from the original request"
        );
        ensure!(
            camera.get("center").is_some() && camera.get("span").is_some(),
            "Incomplete camera manifest"
        );
        validate_camera(&camera)?;
        for (i, path) in self.paths.iter().enumerate() {
            let stem = format!("frame_{i:04}");
            let exists = names.remove(&format!("{stem}.png"));
            if names.remove(&format!("{stem}.sha256")) {
                let digest = app.read(&format!("{out}/{stem}.sha256"), &["sha256"])?;
                ensure!(
                    digest.len() == 64 && digest.iter().all(u8::is_ascii_hexdigit),
                    "Invalid checksum for frame {i}"
                );
                self.digests[i] = Some(digest);
            }
            if exists {
                ensure!(self.digests[i].is_some(), "Missing checksum for {stem}.png");
                let bytes = app.read(path, &["png"])?;
                ensure!(
                    self.digests[i].as_ref() == Some(&frame_digest(&self.manifest, i, &bytes)),
                    "Checksum mismatch for frame {i}"
                );
                let image = texture::decode(&bytes)?;
                ensure!(
                    image.dimensions() == (size, size),
                    "Unexpected size for frame {i}"
                );
                accept(i, &bytes, &image)?;
                self.ready.insert(i);
            }
        }
        if let Some(name) = names.first() {
            anyhow::bail!("Unexpected file in frame folder: {name:?}");
        }
        Ok(camera)
    }
}

impl App {
    pub(crate) fn render_frames(&self, args: &Value) -> Result<Value> {
        let out = text(args, "out")?;
        let times = args["times"].as_array().context("Expected frame times")?;
        let size = args["size"].as_u64().unwrap_or(384);
        ensure!(
            (1..=1920).contains(&times.len())
                && (64..=1536).contains(&size)
                && size * size * times.len() as u64 <= 1_440_000_000,
            "Use 1..1920 frames, size 64..1536 and at most 1440 million pixels"
        );
        ensure!(
            times
                .iter()
                .all(|t| t.as_f64().is_some_and(|s| (0.0..=1000.0).contains(&s))),
            "Frame times must be within the Blockbench timeline (0..1000 seconds)"
        );
        validate_camera(args)?;
        let camera_path = args["camera_path"].as_array();
        if let Some(steps) = camera_path {
            ensure!(steps.len() == times.len(), "Supply one camera per frame");
            for (index, step) in steps.iter().enumerate() {
                let fields = step.as_object().context("Expected a camera object")?;
                ensure!(
                    fields.keys().all(|field| matches!(
                        field.as_str(),
                        "yaw" | "pitch" | "center" | "span" | "distance"
                    )),
                    "Unknown camera option at frame {index}"
                );
                validate_camera(step).with_context(|| format!("Camera at frame {index}"))?;
            }
        }
        if let Some(overlays) = args["overlays"].as_array() {
            ensure!(
                overlays.len() <= 8
                    && overlays
                        .iter()
                        .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())),
                "Use up to eight named overlays"
            );
        }
        let dir = self.path(out, &[], false)?;
        self.path(&format!("{out}/frame_0000.sha256"), &["sha256"], false)?;
        let mut settings = args.clone();
        let fields = settings.as_object_mut().context("Invalid request")?;
        let resume = fields.remove("resume") == Some(Value::Bool(true));
        let mut batch = FrameBatch::new(
            out,
            times.len(),
            format!("{:x}", Sha256::digest(serde_json::to_vec(fields)?)),
        );
        fields.remove("times");
        fields.remove("out");
        fields.remove("camera_path");
        settings["size"] = json!(size);
        let mut camera = Value::Null;
        if resume {
            camera = batch.resume(self, out, size as u32, |_, _, _| Ok(()))?;
            settings["center"] = camera["center"].clone();
            settings["span"] = camera["span"].clone();
        } else {
            ensure!(
                !dir.exists(),
                "Output already exists. Use a fresh folder or resume the same capture."
            );
        }
        let session = self.editor("begin_capture", &settings)?;
        let end = json!({"instance":settings["instance"],"token":session["token"]});
        let result = (|| -> Result<Value> {
            let length = session["length"].as_f64().context("Invalid clip length")?;
            ensure!(
                length > 0. && session["revision"] == args["revision"],
                "Capture revision or duration changed"
            );
            ensure!(
                !resume || camera["length"].as_f64() == Some(length),
                "Clip length changed"
            );
            ensure!(
                times
                    .iter()
                    .all(|t| t.as_f64().is_some_and(|s| s <= length + 1e-6)),
                "Time outside clip"
            );
            settings["token"] = json!(text(&session, "token")?);
            for (i, time) in times.iter().enumerate() {
                if batch.ready.contains(&i) {
                    continue;
                }
                let mut frame = settings.clone();
                frame["time"] = time.clone();
                if let Some(steps) = camera_path {
                    for (field, value) in
                        steps[i].as_object().context("Expected a camera object")?
                    {
                        frame[field] = value.clone();
                    }
                }
                let mut reply = self
                    .editor("capture_frame", &frame)
                    .with_context(|| format!("Frame {i}"))?;
                ensure!(
                    reply["project"] == args["project"],
                    "Unexpected project for frame {i}"
                );
                let (img, _) = sequence::frame(&mut reply, &frame, true)?;
                ensure!(
                    img.dimensions() == (size as u32, size as u32),
                    "Unexpected frame size"
                );
                let png = texture::encode(&img)?;
                if camera.is_null() {
                    camera = json!({"signature":batch.signature,"center":args.get("center").unwrap_or(&reply["center"]),
                        "span":args.get("span").unwrap_or(&reply["span"]),"length":length,"request":args});
                    validate_camera(&camera)?;
                    settings["center"] = camera["center"].clone();
                    settings["span"] = camera["span"].clone();
                    batch.begin(self, out, camera.clone())?;
                }
                batch.store_frame(self, i, &png)?;
            }
            Ok(
                json!({"frames":batch.paths, "captured":times.len()-batch.ready.len(),"reused":batch.ready.len(),
                "size":size,"center":camera["center"],"span":camera["span"]}),
            )
        })();
        let release = self.editor("end_capture", &end);
        let report = match result {
            Err(error) if release.is_err() => {
                return Err(
                    error.context("Capture failed and the editor could not restore its timeline")
                );
            }
            other => other?,
        };
        release.context("Failed to restore Blockbench after capture")?;
        Ok(report)
    }
}
