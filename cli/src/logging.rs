use std::fs::OpenOptions;
use std::path::Path;

use anyhow::Context;
use env_logger::{Builder, Env, Target, WriteStyle};

pub fn init(verbose: bool, path: Option<&Path>) -> anyhow::Result<()> {
    let env = Env::default().default_filter_or(if verbose { "debug" } else { "error" });
    let mut builder = Builder::from_env(env);
    if let Some(path) = path {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("could not open log file {}", path.display()))?;
        builder
            .target(Target::Pipe(Box::new(file)))
            .write_style(WriteStyle::Never);
    }
    builder.try_init().context("could not initialize logging")
}
