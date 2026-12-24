use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use lib::wfinfo::{FilteredItems, Items, PriceItems, WfInfo};
use log::{debug, warn};

const RETRY_DELAY: Duration = Duration::from_secs(300);
const MAX_AGE: Duration = Duration::from_hours(48);

async fn notify_failure(message: String) {
    let mut command = tokio::process::Command::new("notify-send");
    command
        .kill_on_drop(true)
        .args(["--app-name=WFFP", "WFFP API request failed", &message]);
    match tokio::time::timeout(Duration::from_secs(2), command.status()).await {
        Ok(Ok(status)) if status.success() => {}
        Ok(Ok(status)) => warn!("notify-send exited with {status}"),
        Ok(Err(error)) => warn!("Could not send WFFP notification: {error}"),
        Err(_) => warn!("WFFP notification timed out"),
    }
}

fn read_cache<T: serde::de::DeserializeOwned>(path: &Path) -> anyhow::Result<T> {
    Ok(serde_json::from_reader(File::open(path)?)?)
}

struct Feed<T> {
    path: Option<PathBuf>,
    data: Option<T>,
    needs_refresh: bool,
    valid: fn(&T) -> bool,
}

impl<T: serde::Serialize + serde::de::DeserializeOwned> Feed<T> {
    fn open(path: Option<PathBuf>, valid: fn(&T) -> bool) -> Self {
        let data = path
            .as_deref()
            .and_then(|p| read_cache(p).ok())
            .filter(valid);
        let fresh = path
            .as_deref()
            .and_then(|p| p.metadata().and_then(|m| m.modified()).ok())
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age < MAX_AGE);
        let needs_refresh = data.is_none() || !fresh;
        Self {
            path,
            data,
            needs_refresh,
            valid,
        }
    }

    async fn refresh(
        &mut self,
        fetch: impl AsyncFnOnce() -> anyhow::Result<T>,
    ) -> anyhow::Result<()> {
        if !self.needs_refresh {
            return Ok(());
        }
        debug!("Fetching new data for {:?}", self.path);
        let data = fetch().await?;
        anyhow::ensure!((self.valid)(&data), "invalid API data for {:?}", self.path);
        if let Some(path) = &self.path
            && let Err(error) = Self::save(path, &data)
        {
            warn!("Could not cache {}: {error:#}", path.display());
        }
        self.data = Some(data);
        self.needs_refresh = false;
        Ok(())
    }

    fn save(path: &Path, data: &T) -> anyhow::Result<()> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut file, data)?;
        file.persist(path)?;
        Ok(())
    }
}

pub async fn get_or_update<T>(
    path: PathBuf,
    update: impl AsyncFnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T>
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    load_cache(&path, update, notify_failure).await
}

async fn load_cache<T>(
    path: &Path,
    update: impl AsyncFnOnce() -> anyhow::Result<T>,
    notify: impl AsyncFnOnce(String),
) -> anyhow::Result<T>
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    let mut feed = Feed::open(Some(path.to_owned()), |_| true);
    if let Err(error) = feed.refresh(update).await {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let message = format!(
            "Could not refresh {name}. {}",
            cache_status(feed.data.is_some())
        );
        warn!("{message} {error:#}");
        notify(message).await;
        return feed.data.ok_or(error);
    }
    feed.data.context("Missing data after refresh")
}

fn cache_status(available: bool) -> &'static str {
    if available {
        "Using stale cached data."
    } else {
        "No usable cached data available."
    }
}

struct Catalog {
    prices: Feed<PriceItems>,
    filtered: Feed<FilteredItems>,
}

impl Catalog {
    fn open(dir: Option<PathBuf>, prices: Option<PathBuf>, filtered: Option<PathBuf>) -> Self {
        Self {
            prices: Feed::open(
                prices.or_else(|| dir.as_ref().map(|d| d.join("prices.json"))),
                |p: &PriceItems| !p.is_empty(),
            ),
            filtered: Feed::open(
                filtered.or_else(|| dir.as_ref().map(|d| d.join("filtered_items.json"))),
                |f: &FilteredItems| !f.eqmt.is_empty(),
            ),
        }
    }

    fn items(&self) -> Option<Items> {
        Some(Items::new(
            self.prices.data.as_ref()?.clone(),
            self.filtered.data.as_ref()?.clone(),
        ))
    }

    async fn refresh(&mut self) -> anyhow::Result<()> {
        if !self.prices.needs_refresh && !self.filtered.needs_refresh {
            return Ok(());
        }
        let api = WfInfo::new()?;
        let (prices, filtered) = tokio::join!(
            self.prices.refresh(async || Ok(api.fetch_prices().await?)),
            self.filtered
                .refresh(async || Ok(api.fetch_filtered_items().await?)),
        );
        prices.context("Failed to refresh prices")?;
        filtered.context("Failed to refresh item details")
    }
}

fn cache_dir() -> Option<PathBuf> {
    dirs::cache_dir()
        .or_else(dirs::runtime_dir)
        .map(|dir| dir.join("wffp"))
}

pub async fn get_items(
    prices: Option<PathBuf>,
    filtered_items: Option<PathBuf>,
) -> anyhow::Result<Items> {
    load_items(Catalog::open(cache_dir(), prices, filtered_items)).await
}

pub async fn get_items_in(
    path: PathBuf,
    prices: Option<PathBuf>,
    filtered_items: Option<PathBuf>,
) -> anyhow::Result<Items> {
    load_items(Catalog::open(Some(path), prices, filtered_items)).await
}

async fn load_items(mut catalog: Catalog) -> anyhow::Result<Items> {
    if let Err(error) = catalog.refresh().await {
        let items = catalog.items();
        warn!("{error:#}");
        notify_failure(format!("{error}. {}", cache_status(items.is_some()))).await;
        return items.ok_or(error);
    }
    catalog.items().context("Missing item data after refresh")
}

pub type GameItems = tokio::sync::watch::Receiver<Option<Arc<Items>>>;

pub fn game_items(prices: Option<PathBuf>, filtered: Option<PathBuf>) -> GameItems {
    let catalog = Catalog::open(cache_dir(), prices, filtered);
    let (tx, rx) = tokio::sync::watch::channel(catalog.items().map(Arc::new));
    if !catalog.prices.needs_refresh && !catalog.filtered.needs_refresh {
        return rx;
    }
    tokio::spawn(keep_updated(catalog, tx, Catalog::refresh, notify_failure));
    rx
}

async fn keep_updated(
    mut catalog: Catalog,
    tx: tokio::sync::watch::Sender<Option<Arc<Items>>>,
    mut refresh: impl AsyncFnMut(&mut Catalog) -> anyhow::Result<()>,
    notify: impl AsyncFnOnce(String),
) {
    let mut notify = Some(notify);
    loop {
        let result = refresh(&mut catalog).await;
        let items = catalog.items();
        let available = items.is_some();
        if tx.send(items.map(Arc::new)).is_err() {
            return;
        }
        let Err(error) = result else { return };
        warn!("WFFP API refresh failed: {error:#}");
        if let Some(send) = notify.take() {
            let status = if available {
                "Using stale cached data."
            } else {
                "No usable cache. Reward HUD disabled until data is available."
            };
            send(format!("{status} Retrying every 5 minutes.")).await;
        }
        tokio::select! {
            _ = tx.closed() => return,
            _ = tokio::time::sleep(RETRY_DELAY) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;

    fn expire(path: &Path) -> SystemTime {
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - MAX_AGE).unwrap();
        file.metadata().unwrap().modified().unwrap()
    }

    #[tokio::test]
    async fn failed_refresh_preserves_stale_data_and_retries_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("filtered_items.json");
        std::fs::write(&path, "42").unwrap();
        let modified = expire(&path);
        let mut notification = String::new();
        let value: u32 = load_cache(
            &path,
            async || anyhow::bail!("invalid JSON"),
            async |message| notification = message,
        )
        .await
        .unwrap();
        assert_eq!(value, 42);
        assert!(notification.contains("filtered_items.json"));
        assert!(notification.contains("stale"));
        assert_eq!(path.metadata().unwrap().modified().unwrap(), modified);

        let value = get_or_update(path.clone(), async || Ok(43)).await.unwrap();
        assert_eq!(value, 43);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "43");
        let fresh: u32 = get_or_update(path, async || panic!("unexpected refresh"))
            .await
            .unwrap();
        assert_eq!(fresh, 43);
    }

    #[tokio::test]
    async fn missing_or_invalid_cache_reports_api_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prices.json");
        for corrupt in [false, true] {
            if corrupt {
                std::fs::write(&path, "{").unwrap();
                expire(&path);
            }
            let mut notification = String::new();
            let result: anyhow::Result<u32> = load_cache(
                &path,
                async || anyhow::bail!("offline"),
                async |message| notification = message,
            )
            .await;
            assert_eq!(result.unwrap_err().root_cause().to_string(), "offline");
            assert!(notification.contains("No usable cached data"));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn corrupt_cache_recovers_in_game_after_failed_and_empty_responses() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("prices.json"), "{").unwrap();
        std::fs::write(dir.path().join("filtered_items.json"), r#"{
            "errors":["partially vaulted"],"relics":{"Lith":{},"Meso":{},"Neo":{},"Axi":{}},
            "eqmt":{"Test":{"type":"Primary","vaulted":false,"parts":{"Braton Prime Barrel":{"ducats":15}}}},
            "ignored_items":{}
        }"#).unwrap();
        let catalog = Catalog::open(Some(dir.path().to_owned()), None, None);
        assert!(catalog.items().is_none());
        let (tx, rx) = tokio::sync::watch::channel(None);
        let mut notification = String::new();
        let start = tokio::time::Instant::now();
        let mut attempts = vec![];
        keep_updated(
            catalog,
            tx,
            async |catalog| {
                assert!(!catalog.filtered.needs_refresh);
                assert!(rx.borrow().is_none());
                attempts.push(start.elapsed().as_secs());
                catalog
                    .prices
                    .refresh(async || match attempts.len() {
                        1 => anyhow::bail!("offline"),
                        2 => Ok(vec![]),
                        3 => Ok(vec![lib::wfinfo::PriceItem {
                            name: "Braton Prime Barrel".into(),
                            custom_avg: 12.0,
                        }]),
                        _ => panic!("unexpected retry"),
                    })
                    .await
            },
            async |message| notification = message,
        )
        .await;
        assert_eq!(attempts, [0, 300, 600]);
        assert!(notification.contains("disabled"));
        assert_eq!(
            rx.borrow()
                .as_ref()
                .unwrap()
                .find_item("Braton Prime Barrel")
                .unwrap()
                .platinum,
            Some(12.0)
        );
        let repaired = Catalog::open(Some(dir.path().to_owned()), None, None);
        assert!(!repaired.prices.needs_refresh);
    }
}
