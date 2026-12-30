mod geodesic_shell;
mod glow;
mod tesseract;

use anyhow::{Context, Result, bail};
use blockbench_mcp::App;
use std::{env, io};

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let app = App::workspace(args.next().context("Missing workspace")?.into())?;
    let input = serde_json::from_reader(io::stdin().lock())?;
    let result = match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("tesseract") => tesseract::tesseract(&app, &input),
        Some("glow") => glow::glow_rig(&app, &input),
        Some("geodesic_shell") => geodesic_shell::geodesic_shell(&app, &input),
        _ => bail!("Expected tesseract, glow or geodesic_shell"),
    }?;
    serde_json::to_writer(io::stdout().lock(), &result)?;
    Ok(())
}
