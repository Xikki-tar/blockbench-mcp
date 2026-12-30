use crate::{
    App,
    storage::{json_bytes, text},
    texture,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

impl App {
    pub fn convert(&self, a: &Value) -> Result<Value> {
        let sizes = a["sizes"].as_array().context("Expected sizes")?;
        ensure!(
            (1..=6).contains(&sizes.len())
                && sizes
                    .iter()
                    .all(|n| n.as_u64().is_some_and(|s| (1..=2048).contains(&s))),
            "Supply 1..6 sizes in 1..2048"
        );
        let colors = a["colors"].as_u64().unwrap_or(0);
        ensure!(
            colors == 0 || (2..=256).contains(&colors),
            "Colors must be 0 or 2..256"
        );
        let source = text(a, "source")?;
        let img = texture::decode(&self.read(source, &["png"])?)?;
        let temp = tempfile::tempdir()?;
        let work = temp.path();
        let script = if let Some(path) = self.converter.as_deref() {
            ensure!(
                path.is_file(),
                "Configured converter not found: {}",
                path.display()
            );
            path
        } else {
            let path = Path::new("pixel_art_converter_v4.py");
            fs::write(
                work.join(path),
                include_bytes!("../../scripts/pixel_art_converter_v4.py"),
            )?;
            path
        };
        fs::write(work.join("input.png"), texture::encode(&img)?)?;
        let log = fs::File::create(work.join("output.log"))?;
        let mut command = Command::new("python3");
        command
            .current_dir(work)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .args(["-I", "-B"])
            .arg(script)
            .args([
                "input.png",
                "--output",
                "variants",
                "--preview",
                "1",
                "--no-auto",
                "--report",
                "--filter",
                a["filter"].as_str().unwrap_or("nearest"),
                "--colors",
            ])
            .arg(colors.to_string())
            .arg("--size")
            .args(sizes.iter().map(Value::to_string));
        if a["preserve_alpha"] == true {
            command.arg("--preserve-alpha");
        }
        let mut child = command.spawn().context("Failed to start python3")?;
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    let mut msg = String::new();
                    fs::File::open(work.join("output.log"))?
                        .take(2048)
                        .read_to_string(&mut msg)?;
                    bail!("Converter failed ({status}): {}", msg.trim())
                }
                break;
            }
            if start.elapsed() > Duration::from_secs(40) {
                let _ = child.kill();
                let _ = child.wait();
                bail!("Converter timeout after 40 seconds")
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let variants = work.join("variants");
        let mut report: Value =
            serde_json::from_slice(&fs::read(variants.join("input_png_report.json"))?)?;
        let results = report["results"]
            .as_array_mut()
            .context("Expected converter report")?;
        ensure!(
            !results.is_empty() && results.len() <= sizes.len(),
            "Invalid number of variants"
        );
        let mut files = vec![];
        let mut preview = None;
        for result in results {
            let raw = text(result, "file")?;
            ensure!(
                raw.starts_with("input_png_manual_") && raw.ends_with(".png") && !raw.contains('/'),
                "Unexpected variant name"
            );
            let bitmap = texture::decode(&fs::read(variants.join(raw))?)?;
            let name = format!("texture_{}x{}.png", bitmap.width(), bitmap.height());
            result["file"] = json!(name);
            files.push((name, texture::encode(&bitmap)?));
            if preview.is_none() && a["preview"] != false {
                preview = Some(texture::to_b64(&bitmap)?);
            }
        }
        report["source"] = json!(source);
        report["preserve_alpha"] = json!(a["preserve_alpha"] == true);
        report["color_limit"] = json!(colors);
        files.push(("report.json".to_owned(), json_bytes(&report)?));
        let mut result = self.folder(text(a, "out")?, files)?;
        result["report"] = report;
        if let Some(data) = preview {
            result["png_base64"] = json!(data);
        }
        Ok(result)
    }
}
