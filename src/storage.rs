use crate::{App, LIMIT};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

pub fn text<'a>(obj: &'a Value, key: &str) -> Result<&'a str> {
    obj[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("Missing or empty {key}"))
}

pub fn json_bytes(value: &Value) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    if bytes.len() >= LIMIT {
        bytes.clear();
        serde_json::to_writer(&mut bytes, value)?;
    }
    ensure!(bytes.len() < LIMIT, "JSON file exceeds limit");
    bytes.push(b'\n');
    Ok(bytes)
}

fn parent_id(id: &str) -> Result<(&str, &str)> {
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c))
    };
    ensure!(
        valid(namespace) && path.split('/').all(valid),
        "Invalid Java model parent"
    );
    Ok((namespace, path))
}

pub fn model_format(doc: &Value) -> Result<&'static str> {
    if doc["minecraft:geometry"].is_array() {
        Ok("geckolib")
    } else if doc["animations"].is_object() {
        Ok("animations")
    } else if doc["meta"]["model_format"].is_string() {
        Ok("bbmodel")
    } else if doc["elements"].is_array() {
        Ok("java")
    } else if let Some(parent) = doc["parent"].as_str() {
        parent_id(parent)?;
        ensure!(
            doc.get("elements").is_none(),
            "Expected a Java elements array"
        );
        Ok("java")
    } else {
        bail!("Expected Java block, GeckoLib geometry, animation or .bbmodel JSON")
    }
}

impl App {
    pub(crate) fn path(&self, name: &str, ext: &[&str], create: bool) -> Result<PathBuf> {
        let rel = Path::new(name);
        ensure!(
            name.len() <= 1024
                && !name.is_empty()
                && rel.components().all(|c| matches!(c, Component::Normal(_))),
            "Use a relative workspace path without .."
        );
        if !ext.is_empty() {
            ensure!(
                ext.contains(&rel.extension().and_then(|v| v.to_str()).unwrap_or_default()),
                "Expected extension: {ext:?}"
            );
        }
        let mut path = self.root.clone();
        for part in rel.components() {
            path.push(part);
            ensure!(!path.is_symlink(), "Symlink paths are not permitted");
            if create && path != self.root.join(rel) && !path.exists() {
                fs::create_dir(&path)?;
            }
        }
        Ok(path)
    }

    pub fn read(&self, name: &str, ext: &[&str]) -> Result<Vec<u8>> {
        let path = self.path(name, ext, false)?;
        ensure!(path.is_file(), "File not found in workspace: {name}");
        let mut bytes = Vec::new();
        fs::File::open(&path)?
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= LIMIT, "File exceeds 32 MiB");
        Ok(bytes)
    }

    pub fn read_json(&self, name: &str) -> Result<Value> {
        let data = self.read(name, &["json", "bbmodel"])?;
        let doc = serde_json::from_slice(data.strip_prefix(&[239, 187, 191]).unwrap_or(&data))
            .context("Invalid JSON model")?;
        model_format(&doc)?;
        Ok(doc)
    }

    pub(crate) fn read_geometry(&self, name: &str) -> Result<Value> {
        let mut doc = self.read_json(name)?;
        if model_format(&doc)? != "java" || doc["elements"].is_array() {
            return Ok(doc);
        }
        let source = Path::new(name);
        let assets = source
            .ancestors()
            .find(|root| {
                root.file_name().is_some_and(|part| part == "assets")
                    && source
                        .strip_prefix(root)
                        .is_ok_and(|p| p.iter().nth(1).is_some_and(|v| v == "models"))
            })
            .context("Use a source under assets/<namespace>/models to load Java parents")?;
        let mut visited = BTreeSet::from([source.to_owned()]);
        let mut total = json_bytes(&doc)?.len();
        while !doc["elements"].is_array() {
            let (namespace, id) = parent_id(text(&doc, "parent")?)?;
            let file = assets
                .join(namespace)
                .join("models")
                .join(format!("{id}.json"));
            ensure!(visited.len() <= 16, "Too many Java model parents");
            ensure!(visited.insert(file.clone()), "Cyclic Java model parent");
            let mut parent = self.read_json(file.to_str().context("Invalid model path")?)?;
            ensure!(
                model_format(&parent)? == "java",
                "Expected a Java model parent"
            );
            total += json_bytes(&parent)?.len();
            ensure!(total <= LIMIT, "Java model chain exceeds 32 MiB");
            let child = doc.as_object_mut().context("Expected a Java model")?;
            child.remove("parent");
            for (key, value) in std::mem::take(child) {
                if matches!(key.as_str(), "textures" | "display") && parent.get(&key).is_some() {
                    let Value::Object(entries) = value else {
                        bail!("Expected an object for {key}")
                    };
                    parent[&key]
                        .as_object_mut()
                        .context("Expected parent object")?
                        .extend(entries);
                } else {
                    parent[key] = value;
                }
            }
            doc = parent;
        }
        Ok(doc)
    }

    pub fn stage(
        &self,
        name: &str,
        ext: &[&str],
        bytes: &[u8],
    ) -> Result<(tempfile::NamedTempFile, PathBuf)> {
        let path = self.path(name, ext, true)?;
        ensure!(
            !path.exists(),
            "Output already exists. Choose a new filename."
        );
        let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        file.write_all(bytes)?;
        Ok((file, path))
    }

    pub fn write(&self, name: &str, ext: &[&str], bytes: &[u8]) -> Result<()> {
        let (file, path) = self.stage(name, ext, bytes)?;
        file.persist_noclobber(path)
            .context("Cannot save. Choose a new filename if it already exists")?;
        Ok(())
    }

    pub fn folder(&self, name: &str, files: Vec<(String, Vec<u8>)>) -> Result<Value> {
        let dest = self.path(name, &[], true)?;
        ensure!(
            !dest.exists(),
            "Output already exists. Choose a new folder."
        );
        let parent = dest.parent().unwrap();
        let temp = tempfile::tempdir_in(parent)?;
        let mut list = vec![];
        for (file, bytes) in files {
            let path = Path::new(&file);
            ensure!(
                path.components().count() == 1
                    && matches!(path.components().next(), Some(Component::Normal(_))),
                "Unsafe output filename"
            );
            fs::File::create_new(temp.path().join(path))?.write_all(&bytes)?;
            list.push(format!("{name}/{file}"));
        }
        self.finish_folder(temp, &dest, list)
    }

    pub(crate) fn finish_folder(
        &self,
        temp: tempfile::TempDir,
        dest: &Path,
        list: Vec<String>,
    ) -> Result<Value> {
        ensure!(!list.is_empty(), "Nothing to export");
        fs::create_dir(dest).context("Cannot reserve export directory")?;
        if let Err(e) = fs::rename(temp.path(), dest) {
            let _ = fs::remove_dir(dest);
            return Err(e.into());
        }
        let _ = temp.keep();
        Ok(json!({"files":list}))
    }
}
