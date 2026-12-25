use std::cell::Cell;
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use log::{debug, warn};
use notify::{Config, EventKind, RecursiveMode, Watcher};

/// Locate EE.log: an explicit path, then the Proton prefix Steam passes to the
/// launch command (whichever library holds the game), then the default library.
pub fn ee_log_path(path: Option<&Path>) -> PathBuf {
    resolve_ee_log(
        path,
        std::env::var_os("STEAM_COMPAT_DATA_PATH"),
        dirs::data_local_dir(),
    )
}

fn resolve_ee_log(
    path: Option<&Path>,
    compat_data: Option<OsString>,
    data_dir: Option<PathBuf>,
) -> PathBuf {
    if let Some(path) = path {
        return path.to_owned();
    }
    compat_data
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            data_dir
                .unwrap_or_default()
                .join("Steam/steamapps/compatdata/230410")
        })
        .join("pfx/drive_c/users/steamuser/AppData/Local/Warframe/EE.log")
}

pub const AUTO_CAPTURE_DELAY: Duration = Duration::from_millis(1500);

/// How long the game shows the rewards, no matter how quickly the squad chooses.
const SELECTION_TIME: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewardEvent {
    Ready,
    Selected,
    Closed,
    MissionReset,
}

#[derive(Default)]
struct RewardLog {
    state: Option<RewardEvent>,
}

impl RewardLog {
    fn event(&mut self, line: &str) -> Option<RewardEvent> {
        if line.contains("Game [Info]: OnStateStarted, mission type=")
            || line.contains("Sys [Info]: EOM missionLocationUnlocked=")
            || line.contains("TopMenu.lua: Abort:")
        {
            self.state = None;
            return Some(RewardEvent::MissionReset);
        }
        // The generic countdown also closes at the *start* of reward selection.
        // UI creation and Pause countdown done precede reward data by seconds.
        let message = line.split_once("ProjectionRewardChoice.lua: ")?.1;
        let event = match message.trim() {
            "Got rewards" if self.state != Some(RewardEvent::Ready) => RewardEvent::Ready,
            "Selection countdown done" if self.state == Some(RewardEvent::Ready) => {
                RewardEvent::Selected
            }
            "Selection countdown done"
            | "Reward choice force closed"
            | "Relic reward screen shut down"
                if self.state != Some(RewardEvent::Closed) =>
            {
                RewardEvent::Closed
            }
            _ => return None,
        };
        // The shutdown marker normally follows countdown completion immediately.
        self.state = Some(if event == RewardEvent::Selected {
            RewardEvent::Closed
        } else {
            event
        });
        Some(event)
    }

    /// The selection time is over. The game's own report, which can be several
    /// seconds late, is ignored afterwards.
    fn expire(&mut self) -> Option<RewardEvent> {
        (self.state == Some(RewardEvent::Ready)).then(|| {
            self.state = Some(RewardEvent::Closed);
            RewardEvent::Selected
        })
    }
}

/// Seconds since the game started, from the beginning of an EE.log line.
fn game_time(line: &str) -> Option<f64> {
    let (time, message) = line.strip_prefix('!').unwrap_or(line).split_once(' ')?;
    // Messages can continue on lines of their own, which may start with a number.
    message.contains(" [").then(|| time.parse().ok())?
}

pub fn log_watcher(
    file: impl AsRef<Path>,
    activate: impl Fn(),
    deactivate: impl Fn(),
) -> anyhow::Result<()> {
    let selecting = Cell::new(false);
    watch_events(file, |event| match selection_change(&selecting, event) {
        Some(true) => activate(),
        Some(false) => deactivate(),
        None => {}
    })
}

/// Whether an event opens or closes the reward selection. Aborting a mission ends
/// an open selection without a close message, but otherwise says nothing about it.
fn selection_change(selecting: &Cell<bool>, event: RewardEvent) -> Option<bool> {
    let was_selecting = selecting.replace(event == RewardEvent::Ready);
    (event != RewardEvent::MissionReset || was_selecting).then_some(selecting.get())
}

pub fn watch_events(file: impl AsRef<Path>, emit: impl Fn(RewardEvent)) -> anyhow::Result<()> {
    let path = std::env::current_dir()?.join(file.as_ref());
    debug!("Watching reward events in {}", path.display());
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    // Snapshot before installing notifications; periodic reads also cover writes
    // during watcher startup and missed/coalesced filesystem notifications.
    let mut tail = LogTail::at_end(&path)?;
    let mut rewards = RewardLog::default();
    let (tx, rx) = std::sync::mpsc::channel();
    let interval = Duration::from_millis(100);
    let mut watcher = notify::RecommendedWatcher::new(tx, Config::default())?;
    let mut watching = false;
    let mut warned = false;
    let mut poll_at = Instant::now() + interval;
    let mut closes_at: Option<Instant> = None;
    loop {
        if !watching && parent.is_dir() {
            match watcher.watch(parent, RecursiveMode::NonRecursive) {
                Ok(()) => watching = true,
                Err(error) if !warned => {
                    warn!("EE.log notifications unavailable; using periodic reads: {error}");
                    warned = true;
                }
                Err(_) => {}
            }
        }
        let wake_at = closes_at.map_or(poll_at, |at| at.min(poll_at));
        match rx.recv_timeout(wake_at.saturating_duration_since(Instant::now())) {
            Ok(Ok(event)) => {
                let relevant = event.paths.iter().any(|event_path| event_path == &path)
                    && matches!(
                        event.kind,
                        EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_)
                    );
                if !relevant && Instant::now() < wake_at {
                    continue;
                }
                #[cfg(not(unix))]
                if matches!(event.kind, EventKind::Create(_) | EventKind::Remove(_)) {
                    tail.reset();
                }
            }
            Ok(Err(error)) => warn!("EE.log notification error; using periodic reads: {error}"),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                anyhow::bail!("EE.log watcher disconnected")
            }
        }
        let revision = tail.revision;
        let lines = tail.read_lines(&path)?;
        poll_at = Instant::now() + interval;
        if revision != tail.revision {
            if rewards.state == Some(RewardEvent::Ready) {
                emit(RewardEvent::Closed);
            }
            emit(RewardEvent::MissionReset);
            rewards = RewardLog::default();
            closes_at = None;
        }
        // Preserve log order, even when several transitions arrive in one write.
        for line in lines {
            if let Some(event) = rewards.event(&line) {
                let age = tail.age(&line);
                debug!(
                    "EE.log reward event: {event:?} (offset {}, logged {:.1} s ago)",
                    tail.pos,
                    age.as_secs_f64()
                );
                closes_at = (event == RewardEvent::Ready)
                    .then(|| Instant::now() + SELECTION_TIME.saturating_sub(age));
                emit(event);
            }
        }
        // The game writes its log in blocks, so the end of the selection only shows up
        // once enough was logged after it, often when the next relic is being chosen.
        if closes_at.is_some_and(|at| Instant::now() >= at) {
            closes_at = None;
            if let Some(event) = rewards.expire() {
                debug!("Reward selection time is over: {event:?}");
                emit(event);
            }
        }
    }
}

#[derive(Default)]
struct LogTail {
    pos: u64,
    revision: u64,
    /// Game time of the newest line, even if the rest of it is not written yet.
    written: Option<f64>,
    #[cfg(unix)]
    identity: Option<(u64, u64)>,
}

impl LogTail {
    fn reset(&mut self) {
        self.pos = 0;
        self.revision = self.revision.wrapping_add(1);
        self.written = None;
        #[cfg(unix)]
        {
            self.identity = None;
        }
    }

    /// How long ago the game logged a line that was just read. A block is written as
    /// soon as it is full, so its newest line is from about now.
    fn age(&self, line: &str) -> Duration {
        self.written
            .zip(game_time(line))
            .and_then(|(now, then)| Duration::try_from_secs_f64(now - then).ok())
            .unwrap_or_default()
    }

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
                if self.pos != 0 {
                    self.reset();
                }
                #[cfg(unix)]
                if self.identity.is_some() {
                    self.reset();
                }
                return Ok(Vec::new());
            }
            Err(error) => return Err(error.into()),
        };
        let metadata = file.metadata()?;
        #[cfg(unix)]
        {
            let identity = Some((metadata.dev(), metadata.ino()));
            if self.identity != identity {
                self.reset();
                self.identity = identity;
            }
        }
        if metadata.len() < self.pos {
            self.pos = 0;
            self.revision = self.revision.wrapping_add(1);
            self.written = None;
        }
        file.seek(SeekFrom::Start(self.pos))?;
        let mut appended = Vec::new();
        file.read_to_end(&mut appended)?;
        let newest = String::from_utf8_lossy(&appended);
        self.written = newest.lines().rev().find_map(game_time).or(self.written);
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

    fn reward_events(log: &mut RewardLog, lines: &[&str]) -> Vec<RewardEvent> {
        lines.iter().filter_map(|line| log.event(line)).collect()
    }

    #[test]
    fn real_reward_cycle_ignores_countdown_closes_and_waits_for_reward_data() {
        // Sanitized event order from the reported EE.log. The generic countdown
        // closes both before reward initialization and immediately before Got rewards.
        let mut log = RewardLog::default();
        assert!(
            reward_events(
                &mut log,
                &[
                    "100.000 Sys [Info]: Created /Lotus/Interface/ProjectionRewardChoice.swf",
                    "105.000 Script [Info]: ProjectionsCountdown.lua: Countdown timer expired",
                    "105.000 Script [Info]: ProjectionsCountdown.lua: Relic timer closed",
                    "105.000 Script [Info]: ProjectionRewardChoice.lua: Pause countdown done",
                    "105.010 Script [Info]: ProjectionRewardChoice.lua: Relic rewards initialized",
                ]
            )
            .is_empty()
        );
        assert_eq!(
            reward_events(
                &mut log,
                &[
                    "105.350 Script [Info]: ProjectionsCountdown.lua: Relic timer closed",
                    "105.350 Script [Info]: ProjectionRewardChoice.lua: Got rewards\r",
                    "105.350 Script [Info]: ProjectionRewardChoice.lua: Got rewards",
                ]
            ),
            [RewardEvent::Ready]
        );
        assert_eq!(
            reward_events(
                &mut log,
                &[
                    "120.350 Script [Info]: ProjectionsCountdown.lua: Countdown timer expired",
                    "120.350 Script [Info]: ProjectionsCountdown.lua: Relic timer closed",
                    "120.350 Script [Info]: ProjectionRewardChoice.lua: Selection countdown done",
                    "120.350 Script [Info]: ProjectionRewardChoice.lua: Relic reward screen shut down",
                ]
            ),
            [RewardEvent::Selected]
        );
    }

    #[test]
    fn batched_cycles_preserve_order_and_duplicate_markers_are_idempotent() {
        let mut log = RewardLog::default();
        assert_eq!(
            reward_events(
                &mut log,
                &[
                    "ProjectionRewardChoice.lua: Got rewards",
                    "ProjectionRewardChoice.lua: Selection countdown done",
                    "ProjectionRewardChoice.lua: Relic reward screen shut down",
                    "ProjectionRewardChoice.lua: Got rewards",
                ]
            ),
            [
                RewardEvent::Ready,
                RewardEvent::Selected,
                RewardEvent::Ready
            ]
        );
        assert!(reward_events(&mut log, &["ProjectionRewardChoice.lua: Got rewards"]).is_empty());
        assert_eq!(
            reward_events(
                &mut log,
                &["ProjectionRewardChoice.lua: Reward choice force closed"]
            ),
            [RewardEvent::Closed]
        );
        assert!(reward_events(&mut log, &["OtherScript.lua: Got rewards"]).is_empty());
    }

    #[test]
    fn only_countdown_completion_on_an_open_selection_confirms_a_pick() {
        for boundary in [
            "123.000 Game [Info]: OnStateStarted, mission type=MT_SURVIVAL",
            "123.000 Sys [Info]: EOM missionLocationUnlocked=1",
            "Script [Info]: TopMenu.lua: Abort: mission failed",
        ] {
            let mut log = RewardLog::default();
            assert_eq!(
                reward_events(
                    &mut log,
                    &[
                        "VoidProjections: local player gets reward /Lotus/StoreItems/Example",
                        "ProjectionRewardChoice.lua: Got rewards",
                        boundary,
                        "ProjectionRewardChoice.lua: Selection countdown done",
                        "ProjectionRewardChoice.lua: Got rewards",
                        "ProjectionRewardChoice.lua: Reward choice force closed",
                        "ProjectionRewardChoice.lua: Selection countdown done",
                    ]
                ),
                [
                    RewardEvent::Ready,
                    RewardEvent::MissionReset,
                    RewardEvent::Closed,
                    RewardEvent::Ready,
                    RewardEvent::Closed
                ]
            );
        }
    }

    #[test]
    fn expired_selection_ignores_the_late_report_and_allows_the_next_one() {
        let mut log = RewardLog::default();
        assert_eq!(log.expire(), None);
        assert_eq!(
            reward_events(&mut log, &["ProjectionRewardChoice.lua: Got rewards"]),
            [RewardEvent::Ready]
        );
        assert_eq!(log.expire(), Some(RewardEvent::Selected));
        assert_eq!(log.expire(), None);
        assert_eq!(
            reward_events(
                &mut log,
                &[
                    "ProjectionRewardChoice.lua: Selection countdown done",
                    "ProjectionRewardChoice.lua: Relic reward screen shut down",
                    "ProjectionRewardChoice.lua: Reward choice force closed",
                    "ProjectionRewardChoice.lua: Got rewards",
                ]
            ),
            [RewardEvent::Ready]
        );
    }

    #[test]
    fn age_of_a_line_comes_from_the_newest_line_in_its_block() {
        let path = temp_file();
        let mut tail = LogTail::at_end(&path).unwrap();
        let mut age = |appended: &str| {
            let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
            std::io::Write::write_all(&mut file, appended.as_bytes()).unwrap();
            let lines = tail.read_lines(&path).unwrap();
            let ready = lines.iter().find(|line| line.ends_with("Got rewards"));
            tail.age(ready.unwrap()).as_secs_f64()
        };
        let ready = "Script [Info]: ProjectionRewardChoice.lua: Got rewards\n";
        // A block usually ends within a line, here before and after its category.
        assert_eq!(age(&format!("100.500 {ready}!112.750 Sys [Inf")), 12.25);
        assert_eq!(age(&format!("o]: end\n200.000 {ready}201.5")), 0.0);
        // Not every number is a time, and lines without one count as current.
        assert_eq!(
            age(&format!("00 Sys [Info]: list:\n900.000 Example\n202.000 {ready}7.5 items\n")),
            0.0
        );
        assert_eq!(age(ready), 0.0);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn mission_reset_closes_only_an_open_selection() {
        let selecting = Cell::new(false);
        let changes = [
            RewardEvent::MissionReset,
            RewardEvent::Ready,
            RewardEvent::MissionReset,
            RewardEvent::MissionReset,
            RewardEvent::Ready,
            RewardEvent::Selected,
            RewardEvent::MissionReset,
        ]
        .map(|event| selection_change(&selecting, event));
        assert_eq!(
            changes,
            [None, Some(true), Some(false), None, Some(true), Some(false), None]
        );
    }

    #[test]
    fn ee_log_prefers_the_flag_then_the_steam_prefix_then_the_default_library() {
        let log = "pfx/drive_c/users/steamuser/AppData/Local/Warframe/EE.log";
        let prefix = "/games/SteamLibrary/steamapps/compatdata/230410";
        let resolve = |path: Option<&str>, compat: Option<&str>| {
            resolve_ee_log(
                path.map(Path::new),
                compat.map(OsString::from),
                Some("/home/tenno/.local/share".into()),
            )
        };
        assert_eq!(
            resolve(Some("/logs/EE.log"), Some(prefix)),
            Path::new("/logs/EE.log")
        );
        assert_eq!(resolve(None, Some(prefix)), Path::new(prefix).join(log));
        for unset in [None, Some("")] {
            assert_eq!(
                resolve(None, unset),
                Path::new("/home/tenno/.local/share/Steam/steamapps/compatdata/230410").join(log)
            );
        }
    }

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
