fn main() -> anyhow::Result<()> {
    let file = std::env::args_os().nth(1).map(std::path::PathBuf::from);

    bin::watcher::log_watcher(
        bin::watcher::ee_log_path(file.as_deref()),
        || {
            println!("e");
        },
        || {},
    )?;

    Ok(())
}
