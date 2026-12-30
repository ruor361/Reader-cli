//! Progress exchange with Calibre-Web Automated's KOSync endpoint.
pub(crate) mod auto;

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Instant;

use anyhow::{bail, ensure, Context, Result};
use md5::{Digest, Md5};
use reqwest::{blocking::RequestBuilder, Method};
use serde::Deserialize;
use serde_json::Value;
use time::OffsetDateTime;

use crate::book::{BookFormat, TextPosition, CURRENT_PARSER_VERSION};
use crate::config::NetworkLibraryConfig;
use crate::network::NetworkClient;
use crate::{LibraryBook, SessionCheckpoint, SessionTracker};

/// KOReader / Readest File Content ID. Never used as a local library ID.
fn partial_md5(path: &Path) -> Result<String> {
    let mut file = File::open(path).context("Cannot read book for KOSync")?;
    let len = file.metadata()?.len();
    let mut hash = Md5::new();
    let mut buf = [0; 1024];
    for start in std::iter::once(0).chain((0..=10).map(|i| 1024_u64 << (2 * i))) {
        if start >= len {
            break;
        }
        file.seek(SeekFrom::Start(start))?;
        let count = (len - start).min(1024) as usize;
        file.read_exact(&mut buf[..count])?;
        hash.update(&buf[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn response(request: RequestBuilder) -> Result<Value> {
    let reply = request
        .send()
        .map_err(|e| e.without_url())
        .context("KOSync request failed")?;
    match reply.status().as_u16() {
        200 => {}
        400 | 401 | 403 => {
            reply
                .error_for_status_ref()
                .map_err(|err| err.without_url())
                .context("CWA rejected the request. Check your login and sync settings.")?;
        }
        503 => bail!("KOSync unavailable. Check KOReader Sync in CWA settings."),
        code => bail!("KOSync returned HTTP {code}."),
    }
    let mut bytes = Vec::new();
    reply.take(65537).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 65536, "KOSync response exceeds 64 KiB");
    let json: Value = serde_json::from_slice(&bytes).context("Expected KOSync JSON from CWA")?;
    ensure!(
        json.is_object() && json.get("error").is_none(),
        "Unexpected KOSync response"
    );
    Ok(json)
}

pub struct Client(NetworkClient);

impl Client {
    pub fn connect(config: &NetworkLibraryConfig) -> Result<Self> {
        let network = NetworkClient::kosync_transport(config)?;
        Self::verify(&network)?;
        Ok(Self(network))
    }

    pub(crate) fn verify(network: &NetworkClient) -> Result<()> {
        let reply = response(network.kosync_request(Method::GET, "users/auth")?)?;
        ensure!(
            reply["authorized"] == "OK",
            "CWA did not confirm KOSync login"
        );
        Ok(())
    }

    pub fn compare(&self, book: &LibraryBook) -> Result<Comparison> {
        let local = Snapshot::local(book)?;
        let path = format!("syncs/progress/{}", local.document);
        let json = response(self.0.kosync_request(Method::GET, &path)?)?;
        Comparison::from_reply(local, json)
    }

    pub fn push(&self, comparison: &Comparison, force: bool) -> Result<bool> {
        if !comparison.should_push(force)? {
            return Ok(false);
        }
        let local = &comparison.local;
        let payload = serde_json::json!({
            "document":local.document,
            "progress":local.progress,
            "percentage":local.percentage,
            "device":"Reader CLI",
            "device_id":"reader-cli"
        });
        let request = self
            .0
            .kosync_request(Method::PUT, "syncs/progress")?
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(&payload)?);
        let ack = response(request)?;
        ensure!(
            ack["document"] == local.document && ack["timestamp"].is_number(),
            "CWA did not confirm the update. Check status before retrying."
        );
        Ok(true)
    }
}

#[derive(Deserialize)]
struct Snapshot {
    document: String,
    progress: String,
    percentage: f64,
    /// CWA reports the remote write time as unix seconds. Missing on records
    /// written by non-standard servers; callers fall back to percentage order.
    #[serde(default)]
    timestamp: Option<f64>,
}

impl Snapshot {
    fn local(book: &LibraryBook) -> Result<Self> {
        ensure!(
            book.parser_version == CURRENT_PARSER_VERSION && book.content_metrics.total_chars() > 0,
            "Open the book locally first to update its content metrics."
        );
        let document = partial_md5(&book.path)?;
        ensure!(
            crate::bookshelf::file_sha256(&book.path)? == book.id,
            "Book file changed. Refresh the bookshelf before syncing."
        );
        let pos = book.progress.position;
        let metrics = &book.content_metrics;
        ensure!(metrics.clamp(pos) == pos, "Invalid local reading position");
        let (progress, percentage) = if book.format == BookFormat::Pdf {
            let page = pos.section_index + 1;
            (
                page.to_string(),
                page as f64 / metrics.section_char_counts.len() as f64,
            )
        } else {
            // Readest falls back to percentage for non-XPointer/non-CFI locations.
            let anchor = format!(
                "reader-v{}-{}-{}",
                book.parser_version, pos.section_index, pos.char_offset
            );
            (
                anchor,
                metrics.global_char_offset(pos) as f64 / metrics.total_chars() as f64,
            )
        };
        Ok(Self {
            document,
            progress,
            percentage,
            timestamp: None,
        })
    }

    fn position(&self, book: &LibraryBook) -> Result<TextPosition> {
        let metrics = &book.content_metrics;
        if book.format == BookFormat::Pdf {
            let page = self
                .progress
                .parse::<usize>()
                .context("Expected a physical PDF page")?;
            ensure!(
                (1..=metrics.section_char_counts.len()).contains(&page),
                "Remote PDF page out of range"
            );
            return Ok(TextPosition::new(page - 1, 0));
        }
        let prefix = format!("reader-v{}-", book.parser_version);
        if let Some((section, offset)) = self
            .progress
            .strip_prefix(&prefix)
            .and_then(|s| s.split_once('-'))
        {
            let pos = TextPosition::new(section.parse()?, offset.parse()?);
            let fraction = metrics.global_char_offset(pos) as f64 / metrics.total_chars() as f64;
            if metrics.clamp(pos) == pos && (fraction - self.percentage).abs() < 1e-8 {
                return Ok(pos);
            }
        }
        let offset = (self.percentage * metrics.total_chars() as f64).round() as usize;
        Ok(metrics.position_at_offset(offset))
    }
}

pub struct Comparison {
    local: Snapshot,
    remote: Option<Snapshot>,
}

impl Comparison {
    fn from_reply(local: Snapshot, json: Value) -> Result<Self> {
        // CWA returns exactly {} when the account has no position for this file.
        let remote = if json.as_object().is_some_and(|obj| obj.is_empty()) {
            None
        } else {
            let state: Snapshot =
                serde_json::from_value(json).context("Invalid CWA progress record")?;
            ensure!(
                state.document == local.document
                    && !state.progress.is_empty()
                    && (0.0..=1.0).contains(&state.percentage),
                "Invalid or mismatched remote progress"
            );
            Some(state)
        };
        Ok(Self { local, remote })
    }

    pub fn summary(&self) -> String {
        let remote = self.remote.as_ref().map_or_else(
            || "none".to_string(),
            |s| format!("{:.3}%", s.percentage * 100.0),
        );
        format!(
            "Local {:.3}% | CWA {}",
            self.local.percentage * 100.0,
            remote
        )
    }

    fn should_push(&self, force: bool) -> Result<bool> {
        if let Some(remote) = &self.remote {
            let diff = self.local.percentage - remote.percentage;
            if diff.abs() < 1e-10 {
                return Ok(false);
            }
            ensure!(
                force || diff > 0.0,
                "CWA is further ahead. Pull first or use push --force."
            );
        }
        Ok(true)
    }

    pub fn pull(&self, book: &LibraryBook, force: bool) -> Result<Option<SessionCheckpoint>> {
        let remote = self
            .remote
            .as_ref()
            .context("No CWA progress found for this file and account")?;
        let target = remote.position(book)?;
        let current = book.progress.position;
        if target == current
            || (book.format == BookFormat::Pdf && target.section_index == current.section_index)
        {
            return Ok(None);
        }
        ensure!(
            force || target >= current,
            "Local position is further ahead. Push first or use pull --force."
        );
        // The user chose to adopt this position now. Record a zero-duration
        // checkpoint so reconciliation cannot replay an older reading session.
        let (_, checkpoint) = SessionTracker::start(
            book.id.clone(),
            target,
            OffsetDateTime::now_utc(),
            Instant::now(),
        );
        Ok(Some(checkpoint))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{book::load_txt, Progress, ReadingDataStore, Store};
    use serde_json::json;

    fn fixture() -> (tempfile::TempDir, Store, LibraryBook) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixture.txt");
        std::fs::write(&path, "汉🙂".repeat(5000)).unwrap();
        let mut store = Store::open(dir.path().join("library.json")).unwrap();
        let entry = store
            .add_book(&load_txt(&path).unwrap(), path)
            .unwrap()
            .clone();
        (dir, store, entry)
    }

    fn compare(book: &LibraryBook, progress: &str, fraction: f64) -> Comparison {
        let local = Snapshot::local(book).unwrap();
        let reply = json!({"document":local.document,"progress":progress,"percentage":fraction});
        Comparison::from_reply(local, reply).unwrap()
    }

    #[test]
    fn partial_md5_matches_koreader_ranges_and_short_last_chunk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample");
        std::fs::write(
            &path,
            (0..5000).map(|i| (i % 251) as u8).collect::<Vec<_>>(),
        )
        .unwrap();
        assert_eq!(
            partial_md5(&path).unwrap(),
            "e77dcca7f22a949ae8492c260ca19f32"
        );
        std::fs::write(&path, b"abc").unwrap();
        assert_eq!(
            partial_md5(&path).unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
    }

    #[test]
    fn readest_fraction_replays_after_restart_without_fake_read_time() {
        let (dir, mut store, book) = fixture();
        let cmp = compare(&book, "/body/DocFragment[2]/body/p/text().0", 0.5013);
        assert!(cmp.should_push(false).is_err());
        assert!(cmp.should_push(true).unwrap());
        let cp = cmp.pull(&book, false).unwrap().unwrap();
        assert_eq!(cp.event.started_at, cp.event.ended_at);
        let data = ReadingDataStore::new(dir.path().join("sync"), None);
        data.upsert_event(&cp).unwrap();
        data.synchronize_store(&mut store).unwrap();
        store.save().unwrap();
        let mut reloaded = Store::open(dir.path().join("library.json")).unwrap();
        data.synchronize_store(&mut reloaded).unwrap();
        let entry = reloaded.book_by_id(&book.id).unwrap();
        assert_eq!(entry.progress.position, TextPosition::new(0, 5013));
        assert!(cmp.pull(entry, false).unwrap().is_none());
        let local = Snapshot::local(entry).unwrap();
        assert_eq!(local.position(entry).unwrap(), entry.progress.position);
        let behind = compare(entry, "old", 0.1);
        assert!(behind.pull(entry, false).is_err());
        assert!(behind.pull(entry, true).unwrap().is_some());
        assert!(behind.should_push(false).unwrap());
        assert!(!compare(entry, "same", 0.5013).should_push(false).unwrap());
    }

    #[test]
    fn empty_or_invalid_records_do_not_reset_progress() {
        let (_dir, _store, book) = fixture();
        let snapshot = || Snapshot::local(&book).unwrap();
        let cmp = Comparison::from_reply(snapshot(), json!({})).unwrap();
        assert!(cmp.pull(&book, true).is_err());
        assert!(cmp.should_push(false).unwrap());
        for bad in [
            json!({"document":"other","progress":"p","percentage":0.4}),
            json!({"document":snapshot().document,"progress":"p","percentage":1.2}),
            json!({"error":2001}),
            json!(null),
        ] {
            assert!(Comparison::from_reply(snapshot(), bad).is_err());
        }
        std::fs::write(&book.path, "changed").unwrap();
        assert!(Snapshot::local(&book).is_err());
    }

    #[test]
    fn pdf_pages_are_one_based_and_preserve_local_in_page_offset() {
        let (_dir, _store, mut book) = fixture();
        book.format = BookFormat::Pdf;
        book.content_metrics.section_char_counts = vec![500, 100, 300];
        book.progress = Progress::new(TextPosition::new(1, 50));
        let cmp = compare(&book, "2", 2.0 / 3.0);
        assert_eq!(cmp.local.progress, "2");
        assert!(cmp.pull(&book, false).unwrap().is_none());
        assert!(compare(&book, "4", 1.0).pull(&book, true).is_err());
        let cp = compare(&book, "3", 1.0)
            .pull(&book, false)
            .unwrap()
            .unwrap();
        assert_eq!(cp.event.end_position, TextPosition::new(2, 0));
    }
}
