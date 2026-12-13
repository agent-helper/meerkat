//! The Host's cache of the image variants phones read in chunks: a phone fetches one
//! thumbnail or original over many requests, and the transcript need not be read (nor
//! the thumbnail made) again for each. Memory only; least recently used goes first.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::runtime::Provider;
use meerkat_presentation::images::ImageData;

/// Total image bytes the cache keeps.
pub const CACHE_BYTES: usize = 32 * 1024 * 1024;
/// Of those, the most a read of one session's image puts in for its other images.
pub const PREFILL_BYTES: usize = CACHE_BYTES / 2;

/// Which bytes of an image a phone asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Variant {
    Thumbnail,
    Original,
}

/// A session's image variant: provider, session id, image id.
pub type Key = (Provider, String, String, Variant);

#[derive(Debug)]
pub struct Cache {
    budget: usize,
    used: usize,
    /// Least recently used first.
    entries: VecDeque<(Key, ImageData)>,
}

impl Default for Cache {
    fn default() -> Self {
        Self::with_budget(CACHE_BYTES)
    }
}

impl Cache {
    pub fn with_budget(budget: usize) -> Self {
        Self {
            budget,
            used: 0,
            entries: VecDeque::new(),
        }
    }

    pub fn get(&mut self, key: &Key) -> Option<ImageData> {
        let at = self.entries.iter().position(|(k, _)| k == key)?;
        let entry = self.entries.remove(at)?;
        let data = entry.1.clone();
        self.entries.push_back(entry);
        Some(data)
    }

    /// An image larger than the whole budget is not kept.
    pub fn insert(&mut self, key: Key, data: ImageData) {
        if let Some(at) = self.entries.iter().position(|(k, _)| *k == key)
            && let Some((_, old)) = self.entries.remove(at)
        {
            self.used -= old.bytes.len();
        }
        if data.bytes.len() > self.budget {
            return;
        }
        self.used += data.bytes.len();
        self.entries.push_back((key, data));
        while self.used > self.budget
            && let Some((_, old)) = self.entries.pop_front()
        {
            self.used -= old.bytes.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(len: usize) -> ImageData {
        ImageData {
            media_type: "image/png",
            bytes: vec![0; len].into(),
            width: 1,
            height: 1,
        }
    }

    fn key(id: &str) -> Key {
        (Provider::Claude, "s".into(), id.into(), Variant::Original)
    }

    #[test]
    fn cache_evicts_least_recent_over_budget() {
        let mut cache = Cache::with_budget(100);
        cache.insert(key("a"), data(40));
        cache.insert(key("b"), data(40));
        // Reading "a" makes "b" the least recent.
        assert!(cache.get(&key("a")).is_some());
        cache.insert(key("c"), data(40));
        assert!(cache.get(&key("b")).is_none());
        assert!(cache.get(&key("a")).is_some());
        assert!(cache.get(&key("c")).is_some());
        // Larger than the whole budget: not kept, and nothing else is lost.
        cache.insert(key("d"), data(101));
        assert!(cache.get(&key("d")).is_none());
        assert!(cache.get(&key("a")).is_some());
        // Replacing a key does not count the old bytes twice.
        cache.insert(key("a"), data(60));
        assert!(cache.get(&key("c")).is_some());
        assert!(cache.get(&key("a")).is_some());
    }
}
