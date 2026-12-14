//! Cache from dataset name to dataset ID, with the limits of v0.2.1.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

/// Most entries at once; beyond that the least recently used entry gives way.
const MAX_ENTRIES: usize = 500;
/// How long an entry stays valid after it was written.
const ENTRY_TTL: Duration = Duration::from_secs(30 * 60);
/// Least time between two removals of expired entries.
const CLEANUP_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Sizes of the cache, for the log line that follows a dataset listing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CacheStats {
    /// Entries stored, expired ones included.
    pub size: usize,
    /// [`MAX_ENTRIES`].
    pub max_size: usize,
    /// Stored entries whose thirty minutes are over.
    pub expired_entries: usize,
    /// `size / max_size`, as v0.2.1 computes it.
    pub utilization: f64,
}

#[derive(Debug)]
struct Entry {
    id: String,
    expires_at: Instant,
    last_used: Instant,
}

#[derive(Debug)]
struct Entries {
    by_name: HashMap<String, Entry>,
    /// Lower-cased names in the order they were first cached.
    order: Vec<String>,
    last_cleanup: Instant,
}

impl Entries {
    fn new(now: Instant) -> Self {
        Self {
            by_name: HashMap::new(),
            order: Vec::new(),
            last_cleanup: now,
        }
    }

    fn get(&mut self, name: &str, now: Instant) -> Option<&str> {
        if self.by_name.get(name)?.expires_at < now {
            self.remove(&[name]);
            return None;
        }
        let entry = self.by_name.get_mut(name)?;
        entry.last_used = now;
        Some(entry.id.as_str())
    }

    fn set(&mut self, name: String, id: String, now: Instant) {
        let entry = Entry {
            id,
            expires_at: now + ENTRY_TTL,
            last_used: now,
        };
        if self.by_name.insert(name.clone(), entry).is_none() {
            self.order.push(name);
        }
        while self.by_name.len() > MAX_ENTRIES {
            match self.least_recently_used() {
                Some(name) => {
                    let name = name.to_owned();
                    self.remove(&[&name]);
                }
                None => break,
            }
        }
    }

    /// Among entries with the same last use, the one cached first, as in v0.2.1.
    fn least_recently_used(&self) -> Option<&str> {
        self.order
            .iter()
            .filter_map(|name| {
                self.by_name
                    .get(name)
                    .map(|entry| (entry.last_used, name.as_str()))
            })
            .min_by_key(|(last_used, _)| *last_used)
            .map(|(_, name)| name)
    }

    fn remove(&mut self, names: &[&str]) {
        let mut removed = false;
        for name in names {
            removed |= self.by_name.remove(*name).is_some();
        }
        if removed {
            self.order
                .retain(|cached| !names.contains(&cached.as_str()));
        }
    }

    fn remove_expired(&mut self, now: Instant) {
        let expired: Vec<String> = self
            .by_name
            .iter()
            .filter(|(_, entry)| now > entry.expires_at)
            .map(|(name, _)| name.clone())
            .collect();
        let names: Vec<&str> = expired.iter().map(String::as_str).collect();
        self.remove(&names);
    }

    /// v0.2.1 removes expired entries at most once every five minutes.
    fn remove_expired_if_due(&mut self, now: Instant) {
        if now - self.last_cleanup > CLEANUP_INTERVAL {
            self.remove_expired(now);
            self.last_cleanup = now;
        }
    }

    fn names(&self, now: Instant) -> Vec<String> {
        self.order
            .iter()
            .filter(|name| {
                self.by_name
                    .get(*name)
                    .is_some_and(|entry| now <= entry.expires_at)
            })
            .cloned()
            .collect()
    }

    fn stats(&self, now: Instant) -> CacheStats {
        let size = self.by_name.len();
        CacheStats {
            size,
            max_size: MAX_ENTRIES,
            expired_entries: self
                .by_name
                .values()
                .filter(|entry| now > entry.expires_at)
                .count(),
            utilization: size as f64 / MAX_ENTRIES as f64,
        }
    }
}

/// Dataset IDs by lower-cased dataset name. Shared between tool calls; every method takes `&self`.
#[derive(Debug)]
pub struct DatasetCache {
    entries: Mutex<Entries>,
}

impl Default for DatasetCache {
    fn default() -> Self {
        Self::new()
    }
}

impl DatasetCache {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(Entries::new(Instant::now())),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Entries> {
        self.entries.lock().expect("dataset cache lock poisoned")
    }

    /// The ID of a dataset cached under `name`, in any letter case, while the entry is not
    /// expired.
    pub fn get_dataset_id(&self, name: &str) -> Option<String> {
        let now = Instant::now();
        let mut entries = self.lock();
        entries.remove_expired_if_due(now);
        entries.get(&name.to_lowercase(), now).map(str::to_owned)
    }

    /// Adds or overwrites an entry for each `(name, id)` and keeps every other entry
    /// (criterion 5.7).
    pub fn set_datasets(&self, datasets: impl IntoIterator<Item = (String, String)>) {
        let mut entries = self.lock();
        for (name, id) in datasets {
            entries.set(name.to_lowercase(), id, Instant::now());
        }
    }

    /// The lower-cased names of the entries that are not expired, in the order they were first
    /// cached.
    pub fn get_all_names(&self) -> Vec<String> {
        let now = Instant::now();
        let mut entries = self.lock();
        entries.remove_expired_if_due(now);
        entries.names(now)
    }

    pub fn clear(&self) {
        let mut entries = self.lock();
        entries.by_name.clear();
        entries.order.clear();
    }

    pub fn stats(&self) -> CacheStats {
        let entries = self.lock();
        entries.stats(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::advance;

    const MINUTE: Duration = Duration::from_secs(60);
    const SECOND: Duration = Duration::from_secs(1);

    fn pairs(range: std::ops::Range<usize>) -> impl Iterator<Item = (String, String)> {
        range.map(|number| (format!("KB {number:03}"), format!("ds{number:03}")))
    }

    fn cache_with(range: std::ops::Range<usize>) -> DatasetCache {
        let cache = DatasetCache::new();
        cache.set_datasets(pairs(range));
        cache
    }

    #[tokio::test(start_paused = true)]
    async fn a_lookup_ignores_letter_case() {
        let cache = DatasetCache::new();
        cache.set_datasets([("Demo KB".to_owned(), "ds1".to_owned())]);
        assert_eq!(cache.get_dataset_id("demo kb").as_deref(), Some("ds1"));
        assert_eq!(cache.get_dataset_id("DEMO KB").as_deref(), Some("ds1"));
        assert!(cache.get_dataset_id("other").is_none());
        assert_eq!(cache.get_all_names(), ["demo kb"]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_entry_lives_thirty_minutes() {
        let cache = cache_with(0..2);
        advance(ENTRY_TTL).await;
        assert_eq!(cache.get_dataset_id("kb 000").as_deref(), Some("ds000"));
        advance(Duration::from_millis(1)).await;
        assert!(cache.get_dataset_id("kb 000").is_none());
        assert_eq!(
            cache.stats().size,
            1,
            "the lookup removed the entry it found expired"
        );
        assert!(cache.get_all_names().is_empty());
        advance(CLEANUP_INTERVAL).await;
        assert!(cache.get_dataset_id("kb 001").is_none());
        assert_eq!(
            cache.stats().size,
            0,
            "five minutes after the last cleanup it ran again"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_full_cache_gives_up_the_least_recently_used_entry() {
        let cache = cache_with(0..MAX_ENTRIES);
        advance(SECOND).await;
        assert_eq!(cache.get_dataset_id("kb 000").as_deref(), Some("ds000"));
        advance(SECOND).await;
        cache.set_datasets([("new".to_owned(), "ds-new".to_owned())]);

        let stats = cache.stats();
        assert_eq!(stats.size, MAX_ENTRIES);
        assert!(
            cache.get_dataset_id("kb 001").is_none(),
            "kb 001 was used least recently"
        );
        assert_eq!(cache.get_dataset_id("kb 000").as_deref(), Some("ds000"));
        assert_eq!(cache.get_dataset_id("new").as_deref(), Some("ds-new"));
        assert_eq!(cache.get_all_names().len(), MAX_ENTRIES);
    }

    #[tokio::test(start_paused = true)]
    async fn a_full_cache_evicts_the_entry_cached_first_among_equals() {
        // No time passes, so every entry was last used at the same instant.
        let cache = cache_with(0..MAX_ENTRIES);
        cache.set_datasets([("new".to_owned(), "ds-new".to_owned())]);
        assert!(cache.get_dataset_id("kb 000").is_none());
        assert_eq!(cache.get_dataset_id("kb 001").as_deref(), Some("ds001"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_listing_adds_and_overwrites_without_removing() {
        let cache = DatasetCache::new();
        cache.set_datasets([
            ("Finance".to_owned(), "ds1".to_owned()),
            ("Legal".to_owned(), "ds2".to_owned()),
        ]);
        advance(10 * MINUTE).await;
        cache.set_datasets([
            ("finance".to_owned(), "ds9".to_owned()),
            ("Demo KB".to_owned(), "ds3".to_owned()),
        ]);
        cache.set_datasets([]);

        assert_eq!(cache.get_dataset_id("FINANCE").as_deref(), Some("ds9"));
        assert_eq!(cache.get_all_names(), ["finance", "legal", "demo kb"]);
        // "Legal" expired thirty minutes after its write; the two entries of minute 10 live
        // until minute 40.
        advance(21 * MINUTE).await;
        assert_eq!(cache.get_all_names(), ["finance", "demo kb"]);
        assert_eq!(cache.stats().size, 2);
        advance(9 * MINUTE).await;
        assert_eq!(
            cache.get_all_names().len(),
            2,
            "forty minutes after their write"
        );
        advance(Duration::from_millis(1)).await;
        assert!(cache.get_all_names().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn names_leave_out_expired_entries() {
        let cache = cache_with(0..2);
        // Thirty-one minutes in: a lookup runs the cleanup and starts the five minutes anew.
        advance(31 * MINUTE).await;
        assert!(cache.get_dataset_id("kb 000").is_none());
        assert_eq!(cache.stats().size, 0);
        cache.set_datasets(pairs(2..4));

        // The entries of the second write expire before the next cleanup is due.
        advance(29 * MINUTE).await;
        cache.set_datasets([("kb 004".to_owned(), "ds004".to_owned())]);
        advance(2 * MINUTE).await;
        let stats = cache.stats();
        assert_eq!(stats.size, 3);
        assert_eq!(stats.expired_entries, 2);
        assert_eq!(cache.get_all_names(), ["kb 004"]);
    }

    #[tokio::test(start_paused = true)]
    async fn expired_entries_are_removed_at_most_every_five_minutes() {
        let cache = cache_with(0..2);
        advance(4 * MINUTE).await;
        assert!(cache.get_dataset_id("kb 001").is_some());
        assert_eq!(cache.stats().size, 2);

        // An expired entry a lookup meets is removed by that lookup, whatever the interval.
        advance(27 * MINUTE).await;
        assert!(cache.get_dataset_id("kb 000").is_none());
        assert_eq!(
            cache.stats().size,
            0,
            "31 minutes after the start, the cleanup ran as well"
        );

        cache.set_datasets(pairs(2..3));
        // Twenty-nine minutes later the entry is still valid and no cleanup is due.
        advance(29 * MINUTE).await;
        assert!(cache.get_dataset_id("kb 002").is_some());
        advance(2 * MINUTE).await;
        let stats = cache.stats();
        assert_eq!(
            stats.size, 1,
            "two minutes after the last cleanup, the expired entry stays"
        );
        assert_eq!(stats.expired_entries, 1);
        assert!(cache.get_all_names().is_empty());
        assert!(cache.get_dataset_id("kb 002").is_none());
        assert_eq!(cache.stats().size, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn clearing_removes_every_entry() {
        let cache = cache_with(0..3);
        cache.clear();
        assert!(cache.get_all_names().is_empty());
        assert_eq!(
            cache.stats(),
            CacheStats {
                size: 0,
                max_size: MAX_ENTRIES,
                expired_entries: 0,
                utilization: 0.0
            }
        );
    }
}
