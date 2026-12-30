use crate::{
    App,
    storage::{json_bytes, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const HEAD: &str = "https://api.github.com/repos/JannisX11/blockbench-plugins/commits/master";
const RAW: &str = "https://raw.githubusercontent.com/JannisX11/blockbench-plugins";
const CACHE_TIME: Duration = Duration::from_secs(600);

pub(crate) struct PluginCatalog {
    revision: String,
    fetched: Instant,
    items: BTreeMap<String, Value>,
}

fn fetch(url: &str, limit: usize) -> Result<Vec<u8>> {
    let mut command = Command::new("curl");
    command
        .args([
            "-q",
            "--silent",
            "--show-error",
            "--fail",
            "--proto",
            "=https",
            "--connect-timeout",
            "4",
            "--max-time",
            "12",
            "--max-filesize",
        ])
        .arg(limit.to_string())
        .args([
            "--user-agent",
            concat!("blockbench_mcp/", env!("CARGO_PKG_VERSION")),
        ]);
    if url == HEAD {
        command.args(["--header", "Accept: application/vnd.github.sha"]);
    }
    let mut output = command
        .args(["--write-out", "\n%{http_code}", "--url", url])
        .stdin(Stdio::null())
        .output()
        .context("Install curl to access the Blockbench store")?;
    ensure!(
        output.status.success(),
        "Plugin store request failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    ensure!(
        output.stdout.ends_with(b"\n200"),
        "Unexpected response from the Blockbench store"
    );
    output.stdout.truncate(output.stdout.len() - 4);
    ensure!(
        (1..=limit).contains(&output.stdout.len()),
        "Empty or oversized plugin store response"
    );
    Ok(output.stdout)
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn file_index(revision: &str) -> Result<BTreeSet<String>> {
    let url = format!(
        "https://api.github.com/repos/JannisX11/blockbench-plugins/git/trees/{revision}:plugins?recursive=1"
    );
    let index: Value = serde_json::from_slice(&fetch(&url, 2 * 1024 * 1024)?)?;
    ensure!(index["truncated"] == false, "Incomplete plugin file index");
    let paths = index["tree"]
        .as_array()
        .context("Missing plugin file index")?
        .iter()
        .filter(|entry| {
            entry["type"] == "blob" && matches!(entry["mode"].as_str(), Some("100644" | "100755"))
        })
        .filter_map(|entry| entry["path"].as_str().map(str::to_owned))
        .collect::<BTreeSet<_>>();
    ensure!(!paths.is_empty(), "Empty plugin file index");
    Ok(paths)
}

fn plugin_files(id: &str, item: &mut Value, revision: &str, index: Option<&BTreeSet<String>>) {
    let nested = item["new_repository_format"] == true
        || item["min_version"]
            .as_str()
            .and_then(version)
            .is_some_and(|minimum| minimum >= [4, 8, 0]);
    let flat = format!("{id}.js");
    let folder = format!("{id}/{id}.js");
    let (preferred, alternate) = if nested {
        (folder, flat)
    } else {
        (flat, folder)
    };
    let path = match index {
        Some(paths) if !paths.contains(&preferred) && paths.contains(&alternate) => alternate,
        _ => preferred,
    };
    item["available"] = json!(index.map(|paths| paths.contains(&path)));
    item["source_url"] = json!(format!("{RAW}/{revision}/plugins/{path}"));
    let about = format!("{id}/about.md");
    if index.map_or(nested, |paths| paths.contains(&about)) {
        item["about_url"] = json!(format!("{RAW}/{revision}/plugins/{about}"));
    }
}

fn load_catalog() -> Result<PluginCatalog> {
    let revision = String::from_utf8(fetch(HEAD, 1024)?)?.trim().to_owned();
    ensure!(
        revision.len() == 40 && revision.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid store revision"
    );
    let mut items: BTreeMap<String, Value> = serde_json::from_slice(&fetch(
        &format!("{RAW}/{revision}/plugins.json"),
        2 * 1024 * 1024,
    )?)
    .context("Invalid Blockbench catalog")?;
    items.retain(|id, entry| {
        valid_id(id) && entry["title"].is_string() && entry["version"].is_string()
    });
    ensure!(!items.is_empty(), "Empty Blockbench catalog");
    let index = file_index(&revision).ok();
    for (id, item) in &mut items {
        plugin_files(id, item, &revision, index.as_ref());
    }
    Ok(PluginCatalog {
        revision,
        items,
        fetched: Instant::now(),
    })
}

fn version(value: &str) -> Option<[u32; 3]> {
    let mut fields = value.split('.');
    let parts = [
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
        fields.next().unwrap_or("0").parse().ok()?,
    ];
    fields.next().is_none().then_some(parts)
}

fn compatibility(item: &Value, target: Option<[u32; 3]>) -> Option<bool> {
    if item["source"] == "profile" {
        return None;
    }
    if item["variant"] == "web" {
        return Some(false);
    }
    let current = target?;
    if let Some(low) = item["min_version"].as_str().filter(|v| !v.is_empty())
        && current < version(low)?
    {
        return Some(false);
    }
    if let Some(high) = item["max_version"].as_str().filter(|v| !v.is_empty())
        && current > version(high)?
    {
        return Some(false);
    }
    Some(true)
}

fn plugin_details(
    id: &str,
    item: &Value,
    catalog: &PluginCatalog,
    target: Option<[u32; 3]>,
) -> Value {
    let mut details = item.clone();
    details["id"] = json!(id);
    details["compatible"] = json!(compatibility(item, target));
    details["catalog_revision"] = json!(catalog.revision);
    details
}

fn matches_query(id: &str, item: &Value, words: &[&str]) -> bool {
    let mut fields = vec![id.to_lowercase()];
    for key in ["title", "author", "description"] {
        if let Some(s) = item[key].as_str() {
            fields.push(s.to_lowercase());
        }
    }
    if let Some(tags) = item["tags"].as_array() {
        fields.extend(tags.iter().filter_map(Value::as_str).map(str::to_lowercase));
    }
    words
        .iter()
        .all(|word| fields.iter().any(|field| field.contains(word)))
}

fn plugin_page(
    items: &BTreeMap<String, Value>,
    args: &Value,
    target: Option<[u32; 3]>,
) -> Result<Value> {
    let query = args["query"].as_str().unwrap_or("").trim().to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    let offset = args["offset"].as_u64().unwrap_or(0) as usize;
    let limit = args["limit"].as_u64().unwrap_or(20) as usize;
    let only = args["compatible_only"] == true;
    ensure!(
        !only || target.is_some(),
        "Specify blockbench_version or select one connected editor"
    );
    let mut matches = Vec::new();
    for (id, item) in items {
        if !matches_query(id, item, &words) {
            continue;
        }
        let compatible = compatibility(item, target);
        if only && compatible != Some(true) {
            continue;
        }
        let mut row = json!({"id":id,"compatible":compatible});
        for key in [
            "title",
            "version",
            "author",
            "description",
            "variant",
            "tags",
            "min_version",
            "max_version",
            "available",
            "enabled",
            "source",
            "deprecation_note",
        ] {
            if let Some(field) = item.get(key) {
                row[key] = field.clone();
            }
        }
        matches.push(row);
    }
    matches.sort_by_cached_key(|row| {
        let id = row["id"].as_str().unwrap_or_default().to_lowercase();
        let title = row["title"].as_str().unwrap_or(&id).to_lowercase();
        (
            id != query && title != query,
            !id.starts_with(&query) && !title.starts_with(&query),
            title,
        )
    });
    let total = matches.len();
    let plugins: Vec<_> = matches.into_iter().skip(offset).take(limit).collect();
    let next = offset.saturating_add(plugins.len());
    Ok(
        json!({"plugins":plugins,"total":total,"offset":offset,"next_offset":(next<total).then_some(next)}),
    )
}

fn profile_plugins() -> BTreeMap<String, Value> {
    let mut items = BTreeMap::new();
    let Some(home) = env::var_os("HOME").map(PathBuf::from) else {
        return items;
    };
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    for root in [
        home.join(".var/app/net.blockbench.Blockbench/config"),
        config,
    ] {
        let Ok(files) = fs::read_dir(root.join("Blockbench/plugins")) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name();
            if let Some(id) = name
                .to_str()
                .and_then(|s| s.strip_suffix(".js"))
                .filter(|s| valid_id(s))
                && file.file_type().is_ok_and(|t| t.is_file())
            {
                items.insert(
                    id.to_owned(),
                    json!({"title":id,"enabled":null,"source":"profile"}),
                );
            }
        }
    }
    items
}

impl App {
    fn installed_plugins(&self, args: &Value) -> Result<Value> {
        let mut items = BTreeMap::new();
        let mut info = json!({"scope":"installed"});
        let selection = json!({"instance":args["instance"]});
        let state = if self.socket.is_some() || args.get("instance").is_some() {
            self.editor("status", &selection)?
        } else {
            let status = self.status();
            let editors = status["editors"]
                .as_array()
                .context("Expected editor list")?;
            ensure!(
                editors.len() <= 1,
                "Multiple Blockbench windows. Pass instance from status."
            );
            editors.first().cloned().unwrap_or_default()
        };
        if state["plugin"]
            .as_str()
            .and_then(version)
            .is_some_and(|v| v >= [0, 7, 0])
        {
            let data = self.editor("plugin_list", &json!({"instance":state["instance"]}))?;
            for entry in data["plugins"]
                .as_array()
                .context("Expected installed plugins")?
            {
                items.insert(text(entry, "id")?.to_owned(), entry.clone());
            }
            info["source"] = json!("editor");
        } else {
            ensure!(
                self.socket.is_none(),
                "Live plugin list requires Blockbench MCP plugin 0.7.0 or later"
            );
            items = profile_plugins();
            if state["plugin"].is_string() {
                items.insert("blockbench_mcp".into(),json!({
                    "title":"Blockbench MCP","enabled":true,"version":state["plugin"],"source":"editor"
                }));
            }
            info["source"] = json!("profile");
            info["notice"] = json!(
                "Partial list of local JS files. Enable plugin 0.7.0 or later for live versions and enabled state."
            );
        }
        info["instance"] = state["instance"].clone();
        info["blockbench_version"] = args
            .get("blockbench_version")
            .unwrap_or(&state["blockbench"])
            .clone();
        let target = info["blockbench_version"].as_str().and_then(version);
        let mut page = plugin_page(&items, args, target)?;
        page.as_object_mut()
            .unwrap()
            .extend(info.as_object().unwrap().clone());
        Ok(page)
    }

    pub(crate) fn plugin_tool(&self, name: &str, args: &Value) -> Result<Value> {
        ensure!(
            (1..=100).contains(&args["limit"].as_u64().unwrap_or(20)),
            "limit must be 1..100"
        );
        ensure!(
            args["query"].as_str().unwrap_or_default().len() <= 512,
            "Search query exceeds 512 bytes"
        );
        if let Some(value) = args["blockbench_version"].as_str() {
            ensure!(
                version(value).is_some(),
                "Invalid blockbench_version, expected X.Y.Z"
            );
        }
        if args["scope"] == "installed" {
            return self.installed_plugins(args);
        }
        if name != "plugin_list" {
            ensure!(valid_id(text(args, "id")?), "Invalid plugin ID");
        }
        let default = format!("plugins/{}", args["id"].as_str().unwrap_or_default());
        let out = args["out"].as_str().unwrap_or(&default);
        if name == "plugin_download" {
            ensure!(
                !self.path(out, &[], false)?.exists(),
                "Output already exists. Choose a new folder."
            );
        }
        let mut cache = self.plugin_cache.borrow_mut();
        if args["refresh"] == true
            || cache
                .as_ref()
                .is_none_or(|store| store.fetched.elapsed() >= CACHE_TIME)
        {
            *cache = Some(load_catalog()?);
        }
        let catalog = cache.as_ref().context("Missing plugin catalog")?;
        let current = match args.get("blockbench_version") {
            Some(value) => value.clone(),
            None => self
                .editor("status", &json!({"instance":args["instance"]}))
                .ok()
                .map(|state| state["blockbench"].clone())
                .unwrap_or_default(),
        };
        let target = current.as_str().and_then(version);
        if name == "plugin_list" {
            let mut page = plugin_page(&catalog.items, args, target)?;
            page["scope"] = json!("store");
            page["catalog_revision"] = json!(catalog.revision);
            page["blockbench_version"] = current;
            return Ok(page);
        }
        let id = text(args, "id")?;
        let item = catalog
            .items
            .get(id)
            .context("Plugin not listed in official Blockbench catalog")?;
        let mut details = plugin_details(id, item, catalog, target);
        details["blockbench_version"] = current;
        if name == "plugin_info" {
            return Ok(details);
        }
        for key in ["version", "catalog_revision"] {
            if let Some(expected) = args.get(key)
                && expected != &details[key]
            {
                bail!("Plugin {key} changed. Check plugin_info again");
            }
        }
        ensure!(
            details["available"] != false,
            "Plugin {id} is listed but its script is missing from this catalog revision"
        );
        let script = fetch(text(&details, "source_url")?, 16 * 1024 * 1024)?;
        let content = std::str::from_utf8(&script)
            .context("Plugin is not UTF-8")?
            .trim_start_matches('\u{feff}')
            .trim();
        ensure!(
            !content.is_empty() && !content.starts_with('<') && !content.contains('\0'),
            "Expected a JavaScript plugin file"
        );
        details["available"] = json!(true);
        details["sha256"] = json!(format!("{:x}", Sha256::digest(&script)));
        details["bytes"] = json!(script.len());
        let mut saved = self.folder(
            out,
            vec![
                (format!("{id}.js"), script),
                ("metadata.json".into(), json_bytes(&details)?),
            ],
        )?;
        saved["plugin"] = details;
        saved["executed"] = json!(false);
        Ok(saved)
    }
}
