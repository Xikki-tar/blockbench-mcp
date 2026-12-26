mod bridge;
mod converter;
mod glow;
mod protocol;
mod schema;
mod sequence;
mod storage;
mod tesseract;
mod texture;
mod tools;
mod uv;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const LIMIT: usize = 32 * 1024 * 1024;

struct App {
    root: PathBuf,
    socket: Option<PathBuf>,
    converter: Option<PathBuf>,
}

pub fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut root = std::env::current_dir()?;
    let mut socket = None;
    let mut converter = None;
    let mut mode = String::from("serve");
    while let Some(flag) = args.next() {
        match flag.to_str().context("Expected an option")? {
            "--workspace" => root = PathBuf::from(args.next().context("Expected workspace path")?),
            "--converter" => {
                let script = PathBuf::from(args.next().context("Expected converter script path")?);
                anyhow::ensure!(
                    script.is_absolute() && script.extension().is_some_and(|ext| ext == "py"),
                    "Specify an absolute .py path for the trusted converter"
                );
                converter = Some(script)
            }
            "--socket" => {
                socket = Some(PathBuf::from(args.next().context("Expected socket path")?))
            }
            "--version" | "-V" => {
                println!("blockbench_mcp {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                println!(
                    "blockbench_mcp [--workspace DIR] [--socket PATH] [--converter /path/to/pixel_art_converter_v4.py] [serve | tools | call TOOL [JSON]]\nDefault: MCP stdio. With call, JSON may also come from stdin. Files use paths relative to DIR."
                );
                return Ok(());
            }
            s @ ("serve" | "tools" | "call") => {
                mode = s.to_owned();
                break;
            }
            other => bail!("Unknown option: {other}"),
        }
    }
    let root = root.canonicalize().context("Workspace must exist")?;
    anyhow::ensure!(root.is_dir(), "Not a workspace directory");
    let app = App {
        root,
        socket,
        converter,
    };
    if mode == "call" {
        let name = args
            .next()
            .context("Missing tool name")?
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid tool name"))?;
        let input = match args.next() {
            Some(raw) => serde_json::from_str(raw.to_str().context("Expected UTF-8")?)?,
            None => serde_json::from_reader(std::io::Read::take(io::stdin(), LIMIT as u64))?,
        };
        anyhow::ensure!(args.next().is_none(), "Unexpected trailing arguments");
        let value = app.invoke(&name, input)?;
        println!("{}", serde_json::to_string(&value)?);
        return Ok(());
    }
    anyhow::ensure!(args.next().is_none(), "Unexpected trailing arguments");
    if mode == "tools" {
        println!("{}", serde_json::to_string_pretty(&schema::catalog())?);
        return Ok(());
    }
    let mut reader = io::stdin().lock();
    let mut writer = io::stdout().lock();
    let mut session = protocol::Session::default();
    let mut line = Vec::new();
    loop {
        line.clear();
        let size =
            std::io::Read::take(&mut reader, (LIMIT + 1) as u64).read_until(b'\n', &mut line)?;
        if size == 0 {
            break;
        }
        if size > LIMIT && !line.ends_with(b"\n") {
            reader.skip_until(b'\n')?;
        }
        let reply = if size > LIMIT {
            Some(protocol::failure(Value::Null, -32600, "Message too large"))
        } else {
            session.reply(&app, &line)
        };
        if let Some(message) = reply {
            serde_json::to_writer(&mut writer, &message)?;
            writeln!(writer)?;
            writer.flush()?;
        }
    }
    Ok(())
}

pub fn version() -> Value {
    json!({"name":"blockbench_mcp","version":env!("CARGO_PKG_VERSION")})
}
