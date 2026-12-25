//! Named Download Queues & schedule window evaluation (Phase 9, Milestone 9.3).
//!
//! Nothing calls this yet: the daemon has one queue, and no setting creates another.
//!
//! Pure, I/O-free queue registry supporting independent concurrency limits, speed caps,
//! and overnight/custom hour windows (`schedule_start_hour..schedule_end_hour`), plus
//! safe mirror URL deduplication.

use dm_protocol::v1::DownloadQueueSpec;

/// The most queues there can be, with the built-in `"default"` queue.
pub const MAX_QUEUES: usize = 16;

/// Pure in-memory registry of named download queues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRegistry {
    queues: Vec<DownloadQueueSpec>,
}

impl Default for QueueRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl QueueRegistry {
    /// Creates a registry pre-populated with the built-in `"default"` queue.
    #[must_use]
    pub fn new() -> Self {
        Self {
            queues: vec![DownloadQueueSpec::default()],
        }
    }

    /// Returns all configured queues in display order.
    #[must_use]
    pub fn list(&self) -> &[DownloadQueueSpec] {
        &self.queues
    }

    /// Looks up a queue by id, falling back to `"default"`.
    #[must_use]
    pub fn get_or_default(&self, id: &str) -> &DownloadQueueSpec {
        self.queues
            .iter()
            .find(|q| q.id == id)
            .unwrap_or(&self.queues[0])
    }

    /// Inserts or updates a named queue after validating its slug, name, bounds, and cap.
    pub fn upsert(&mut self, mut spec: DownloadQueueSpec) -> Result<(), &'static str> {
        if !is_valid_queue_id(&spec.id) {
            return Err("queue id must be 1..32 lowercase ASCII letters, digits, '-' or '_'");
        }
        spec.name = spec.name.trim().chars().take(64).collect();
        if spec.name.chars().any(char::is_control) {
            return Err("queue name must not contain control characters");
        }
        if spec.name.is_empty() {
            return Err("queue name cannot be empty");
        }
        spec.max_concurrent = spec.max_concurrent.clamp(1, 16);
        if spec.max_bps == Some(0) {
            return Err("a speed limit of 0 would never load anything");
        }
        if spec.schedule_start_hour.is_some() != spec.schedule_end_hour.is_some() {
            return Err("a schedule needs a first and a last hour");
        }
        if spec.schedule_start_hour.is_some_and(|h| h > 23)
            || spec.schedule_end_hour.is_some_and(|h| h > 23)
        {
            return Err("schedule hours must be between 0 and 23");
        }

        if let Some(existing) = self.queues.iter_mut().find(|q| q.id == spec.id) {
            *existing = spec;
            return Ok(());
        }
        if self.queues.len() >= MAX_QUEUES {
            return Err("maximum number of queues reached");
        }
        self.queues.push(spec);
        Ok(())
    }

    /// Removes a custom queue (the built-in `"default"` queue cannot be removed).
    pub fn remove(&mut self, id: &str) -> Result<bool, &'static str> {
        if id == "default" {
            return Err("cannot remove the default queue");
        }
        let before = self.queues.len();
        self.queues.retain(|q| q.id != id);
        Ok(self.queues.len() < before)
    }

    /// Returns whether `queue` is permitted to start transfers at `local_hour` (`0..=23`).
    #[must_use]
    pub fn is_active_at_hour(queue: &DownloadQueueSpec, local_hour: u8) -> bool {
        if !queue.enabled {
            return false;
        }
        match (queue.schedule_start_hour, queue.schedule_end_hour) {
            (Some(start), Some(end)) if start < end => (start..end).contains(&local_hour),
            // Overnight wrap-around (e.g. 23:00 -> 06:00). From an hour to the same hour is the
            // whole day.
            (Some(start), Some(end)) => local_hour >= start || local_hour < end,
            _ => true,
        }
    }
}

/// Validates a queue identifier slug (`1..=32` chars of `[a-z0-9_-]`).
#[must_use]
pub fn is_valid_queue_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Deduplicates candidate mirror URLs, keeping only valid `http`/`https` links in first-seen order.
#[must_use]
pub fn dedup_mirrors(urls: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in urls {
        let trimmed = raw.trim();
        if let Ok(parsed) = url::Url::parse(trimmed)
            && matches!(parsed.scheme(), "http" | "https")
            && parsed.host_str().is_some()
        {
            let norm = parsed.to_string();
            if !out.contains(&norm) {
                out.push(norm);
            }
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn queue_registry_enforces_rules_and_overnight_windows() {
        let mut reg = QueueRegistry::new();
        assert_eq!(reg.list().len(), 1);
        assert!(reg.remove("default").is_err());

        let overnight = DownloadQueueSpec {
            id: "overnight".to_owned(),
            name: "Overnight Bulk".to_owned(),
            max_concurrent: 2,
            max_bps: Some(5_000_000),
            schedule_start_hour: Some(23),
            schedule_end_hour: Some(6),
            enabled: true,
        };
        reg.upsert(overnight.clone()).unwrap();
        assert_eq!(reg.list().len(), 2);
        assert!(QueueRegistry::is_active_at_hour(&overnight, 23));
        assert!(QueueRegistry::is_active_at_hour(&overnight, 2));
        assert!(!QueueRegistry::is_active_at_hour(&overnight, 14));
        assert!(reg.remove("overnight").unwrap());

        let whole_day = DownloadQueueSpec {
            schedule_start_hour: Some(8),
            schedule_end_hour: Some(8),
            ..overnight.clone()
        };
        assert!((0..24).all(|hour| QueueRegistry::is_active_at_hour(&whole_day, hour)));

        for bad in [
            DownloadQueueSpec {
                schedule_end_hour: None,
                ..overnight.clone()
            },
            DownloadQueueSpec {
                max_bps: Some(0),
                ..overnight.clone()
            },
            DownloadQueueSpec {
                name: "a\nb".to_owned(),
                ..overnight
            },
        ] {
            assert!(reg.upsert(bad.clone()).is_err(), "{bad:?}");
        }
        assert_eq!(reg.list().len(), 1);
    }

    #[test]
    fn dedup_mirrors_keeps_unique_http_urls_only() {
        let input = vec![
            "https://mirror1.example.com/a.iso".to_owned(),
            "file:///etc/passwd".to_owned(),
            "https://mirror1.example.com/a.iso".to_owned(),
            "http://mirror2.example.com/a.iso".to_owned(),
        ];
        assert_eq!(
            dedup_mirrors(&input),
            vec![
                "https://mirror1.example.com/a.iso",
                "http://mirror2.example.com/a.iso"
            ]
        );
    }
}
