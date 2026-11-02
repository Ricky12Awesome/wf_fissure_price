use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use log::debug;
use notify::{Config, EventKind, RecursiveMode, Watcher};

pub fn get_default_ee_log_path() -> PathBuf {
    dirs::data_local_dir()
        .unwrap()
        .join("Steam/steamapps/compatdata/230410/pfx/drive_c")
        .join("users/steamuser/AppData/Local/Warframe")
        .join("EE.log")
}

pub fn log_watcher(
    file: impl AsRef<Path>,
    activate: impl Fn(),
    deactivate: impl Fn(),
) -> anyhow::Result<()> {
    debug!("Watching {}", file.as_ref().display());

    let (tx, rx) = std::sync::mpsc::channel();
    let config = Config::default().with_poll_interval(Duration::from_millis(100));

    let path = std::env::current_dir()?.join(file.as_ref());
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut watcher = notify::RecommendedWatcher::new(tx, config)?;
    watcher.watch(parent, RecursiveMode::NonRecursive)?;
    let mut tail = LogTail::at_end(&path)?;

    loop {
        let event = rx.recv()??;

        if !event.paths.iter().any(|event_path| event_path == &path) {
            continue;
        }

        if !matches!(
            event.kind,
            EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_)
        ) {
            continue;
        }
        #[cfg(not(unix))]
        if matches!(event.kind, EventKind::Create(_) | EventKind::Remove(_)) {
            tail.pos = 0;
        }
        let lines = tail.read_lines(&path)?;

        let got_rewards = lines.iter().any(|line| {
            line.contains("Pause countdown done")
                || line.contains("Got rewards")
                || line.contains("Created /Lotus/Interface/ProjectionRewardChoice.swf")
        });

        if got_rewards {
            debug!("Watcher pos = {:?}", tail.pos);
            debug!("Activating");

            activate();
        }

        let reward_selected = lines.iter().any(|line| {
            line.contains("Countdown timer expired")
                || line.contains("Relic timer closed")
                || line.contains("Selection countdown done")
        });

        if reward_selected {
            debug!("Watcher pos = {:?}", tail.pos);
            debug!("Deactivating");
            deactivate();
        }
    }
}

#[derive(Default)]
struct LogTail {
    pos: u64,
    #[cfg(unix)]
    identity: Option<(u64, u64)>,
}

impl LogTail {
    fn at_end(path: &Path) -> anyhow::Result<Self> {
        let mut tail = Self::default();
        match File::open(path) {
            Ok(file) => {
                let metadata = file.metadata()?;
                tail.pos = metadata.len();
                #[cfg(unix)]
                {
                    tail.identity = Some((metadata.dev(), metadata.ino()));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(tail)
    }

    fn read_lines(&mut self, path: &Path) -> anyhow::Result<Vec<String>> {
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                *self = Self::default();
                return Ok(Vec::new());
            }
            Err(error) => return Err(error.into()),
        };
        let metadata = file.metadata()?;
        #[cfg(unix)]
        {
            let identity = Some((metadata.dev(), metadata.ino()));
            if self.identity != identity {
                self.pos = 0;
                self.identity = identity;
            }
        }
        if metadata.len() < self.pos {
            self.pos = 0;
        }
        file.seek(SeekFrom::Start(self.pos))?;
        let mut appended = Vec::new();
        file.read_to_end(&mut appended)?;
        // Leave a partial final line for the next event rather than losing a
        // trigger split across two writes. Invalid UTF-8 must not stop watching.
        let complete = appended
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |i| i + 1);
        self.pos += complete as u64;
        Ok(String::from_utf8_lossy(&appended[..complete])
            .lines()
            .map(str::to_owned)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_file() -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "ee-watcher-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&path, "old contents\n").unwrap();
        path
    }

    #[test]
    fn tails_only_appended_contents_once() {
        let path = temp_file();
        let mut tail = LogTail::at_end(&path).unwrap();
        fs::write(&path, "old contents\nGot rewards\n").unwrap();
        assert_eq!(tail.read_lines(&path).unwrap(), ["Got rewards"]);
        assert!(tail.read_lines(&path).unwrap().is_empty());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn resets_offset_on_truncation() {
        let path = temp_file();
        let mut tail = LogTail::at_end(&path).unwrap();
        fs::write(&path, "Got rewards\n").unwrap();
        assert_eq!(tail.read_lines(&path).unwrap(), ["Got rewards"]);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn tolerates_missing_file_then_reads_recreated_file_once() {
        let path = temp_file();
        let mut tail = LogTail::at_end(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(tail.read_lines(&path).unwrap().is_empty());
        fs::write(&path, "Got rewards\n").unwrap();
        assert_eq!(tail.read_lines(&path).unwrap(), ["Got rewards"]);
        assert!(tail.read_lines(&path).unwrap().is_empty());
        fs::remove_file(path).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn reads_larger_atomic_replacement_from_the_beginning() {
        let path = temp_file();
        let mut tail = LogTail::at_end(&path).unwrap();
        let replacement = path.with_extension("new");
        fs::write(&replacement, "Got rewards\nSelection countdown done\n").unwrap();
        fs::rename(replacement, &path).unwrap();
        assert_eq!(
            tail.read_lines(&path).unwrap(),
            ["Got rewards", "Selection countdown done"]
        );
        assert!(tail.read_lines(&path).unwrap().is_empty());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn keeps_triggers_split_across_writes() {
        let path = temp_file();
        let mut tail = LogTail::at_end(&path).unwrap();
        fs::write(&path, b"old contents\nGot rewa").unwrap();
        assert!(tail.read_lines(&path).unwrap().is_empty());
        fs::write(&path, b"old contents\nGot rewards\ninvalid \xff\n").unwrap();
        assert_eq!(
            tail.read_lines(&path).unwrap(),
            ["Got rewards", "invalid \u{fffd}"]
        );
        fs::remove_file(path).unwrap();
    }
}
