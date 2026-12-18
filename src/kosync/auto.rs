//! Serial background KOSync for one open book. The UI remains the sole owner
//! of live position and the local writer remains independent of the network.
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use anyhow::Result;

use super::{Client, Comparison};
use crate::config::NetworkLibraryConfig;
use crate::network::NetworkClient;
use crate::{BookFormat, LibraryBook, TextPosition};

#[derive(Debug, PartialEq)]
pub(crate) enum Update {
    Resume(TextPosition),
    Ahead,
    Conflict,
    Sent,
    Unchanged,
    Offline,
    Denied,
}

#[derive(Clone, Copy)]
struct Job {
    position: TextPosition,
    opening: bool,
    final_save: bool,
}

pub(crate) struct AutoSync {
    jobs: SyncSender<Job>,
    results: Receiver<(Job, Update)>,
    interval: Duration,
    due: Instant,
    busy: bool,
    moved: bool,
}

impl AutoSync {
    pub fn start(
        config: &NetworkLibraryConfig,
        book: &LibraryBook,
        shelf: Option<&NetworkClient>,
    ) -> Result<Option<Self>> {
        let Some(seconds) = config.kosync_interval_seconds else {
            return Ok(None);
        };
        let network = match shelf.filter(|s| s.signed_in()) {
            Some(s) => s.clone(),
            None => NetworkClient::kosync_transport(config)?,
        };
        let client = Client(network);
        let mut entry = book.clone();
        let mut last_synced = None;
        let mut expected = None;
        let sync = Self::spawn(
            Duration::from_secs(seconds.clamp(10, 86400)),
            entry.progress.position,
            move |job| {
                entry.progress.position = job.position;
                let comparison = client.compare(&entry)?;
                let decision = decide(&entry, &comparison, job.opening, last_synced)?;
                if decision != Update::Unchanged && diverged(&expected, comparison.remote.as_ref())
                {
                    return Ok(Update::Conflict);
                }
                expected = Some(if decision == Update::Sent {
                    client.push(&comparison, false)?;
                    Some(comparison.local)
                } else {
                    comparison.remote
                });
                if matches!(decision, Update::Sent | Update::Unchanged) {
                    last_synced = Some(job.position);
                }
                Ok(decision)
            },
        )?;
        Ok(Some(sync))
    }

    fn spawn(
        interval: Duration,
        initial: TextPosition,
        mut exchange: impl FnMut(Job) -> Result<Update> + Send + 'static,
    ) -> Result<Self> {
        let (jobs, rx) = mpsc::sync_channel::<Job>(1);
        let (tx, results) = mpsc::channel();
        std::thread::Builder::new()
            .name("reader-kosync".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    let update = exchange(job).unwrap_or_else(|err| {
                        if err
                            .downcast_ref::<reqwest::Error>()
                            .and_then(|e| e.status())
                            .is_some_and(|s| s.is_client_error())
                        {
                            Update::Denied
                        } else {
                            Update::Offline
                        }
                    });
                    let stopped = matches!(update, Update::Denied | Update::Conflict);
                    if tx.send((job, update)).is_err() || job.final_save || stopped {
                        break;
                    }
                }
            })?;
        jobs.send(Job {
            position: initial,
            opening: true,
            final_save: false,
        })?;
        Ok(Self {
            jobs,
            results,
            interval,
            due: Instant::now() + interval,
            busy: true,
            moved: false,
        })
    }

    pub fn moved(&mut self) {
        self.moved = true;
    }

    pub fn poll(&mut self, now: Instant, pos: TextPosition, can_resume: bool) -> Option<Update> {
        if let Ok((job, update)) = self.results.try_recv() {
            self.busy = false;
            self.due = now + self.interval;
            if matches!(update, Update::Resume(_))
                && (self.moved || !can_resume || job.position != pos)
            {
                return Some(Update::Ahead);
            }
            return Some(update);
        }
        if !self.busy && now >= self.due {
            self.due = now + self.interval;
            self.busy = self
                .jobs
                .try_send(Job {
                    position: pos,
                    opening: false,
                    final_save: false,
                })
                .is_ok();
        }
        None
    }

    /// The local writer has already flushed. A slow server cannot hold the
    /// terminal open indefinitely. A later session compares the saved position.
    pub fn finish(self, pos: TextPosition) -> Update {
        let deadline = Instant::now() + Duration::from_secs(2);
        if self.busy {
            match self
                .results
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok((job, result)) if job.position == pos => return result,
                Ok(_) => {}
                Err(_) => return Update::Offline,
            }
        }
        if self
            .jobs
            .try_send(Job {
                position: pos,
                opening: false,
                final_save: true,
            })
            .is_err()
        {
            return Update::Offline;
        }
        self.results
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_or(Update::Offline, |(_, update)| update)
    }
}

// Outer None means no successful comparison yet. Inner None is CWA's empty record.
fn diverged(expected: &Option<Option<super::Snapshot>>, current: Option<&super::Snapshot>) -> bool {
    match (expected, current) {
        (None, _) | (Some(None), None) => false,
        (Some(Some(old)), Some(new)) => {
            old.progress != new.progress || (old.percentage - new.percentage).abs() > 1e-8
        }
        _ => true,
    }
}

fn decide(
    book: &LibraryBook,
    cmp: &Comparison,
    opening: bool,
    last_synced: Option<TextPosition>,
) -> Result<Update> {
    let position = book.progress.position;
    if let Some(remote) = &cmp.remote {
        let target = remote.position(book)?;
        if target == position
            || (book.format == BookFormat::Pdf && target.section_index == position.section_index)
        {
            return Ok(Update::Unchanged);
        }
        if target > position {
            return Ok(if opening {
                Update::Resume(target)
            } else {
                Update::Ahead
            });
        }
    }
    if position == TextPosition::default() || last_synced == Some(position) {
        return Ok(Update::Unchanged);
    }
    if cmp.should_push(false)? {
        Ok(Update::Sent)
    } else {
        Ok(Update::Unchanged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kosync::Snapshot;
    use crate::{book::load_txt, Progress, Store};

    fn book() -> LibraryBook {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mock.txt");
        std::fs::write(&path, "字".repeat(100)).unwrap();
        Store::open(dir.path().join("library.json"))
            .unwrap()
            .add_book(&load_txt(&path).unwrap(), path)
            .unwrap()
            .clone()
    }
    fn state(at: usize) -> Snapshot {
        Snapshot {
            document: "sample".into(),
            progress: format!("p{at}"),
            percentage: at as f64 / 100.0,
        }
    }
    #[test]
    fn resume_only_on_open_no_rewind_no_empty_push() {
        let mut entry = book();
        let mut cmp = Comparison {
            local: state(0),
            remote: None,
        };
        assert_eq!(decide(&entry, &cmp, true, None).unwrap(), Update::Unchanged);
        cmp.remote = Some(state(55));
        assert_eq!(
            decide(&entry, &cmp, true, None).unwrap(),
            Update::Resume(TextPosition::new(0, 55))
        );
        assert_eq!(decide(&entry, &cmp, false, None).unwrap(), Update::Ahead);
        cmp.local = state(75);
        entry.progress = Progress::new(TextPosition::new(0, 75));
        assert_eq!(decide(&entry, &cmp, false, None).unwrap(), Update::Sent);
        assert_eq!(
            decide(&entry, &cmp, false, Some(entry.progress.position)).unwrap(),
            Update::Unchanged
        );
        cmp.remote = Some(state(75));
        assert_eq!(
            decide(&entry, &cmp, false, None).unwrap(),
            Update::Unchanged
        );
    }

    #[test]
    fn changed_remote_pauses_writes_even_if_phone_moved_backwards() {
        let before = Some(Some(state(50)));
        assert!(diverged(&before, Some(&state(10))));
        assert!(diverged(&before, None));
        assert!(diverged(&Some(None), Some(&state(25))));
        assert!(!diverged(&None, Some(&state(50))));
        assert!(!diverged(&before, Some(&state(50))));
    }

    #[test]
    fn timer_respects_interval_retries_and_flushes_latest_position() {
        let start = TextPosition::new(0, 10);
        let mut n = 0;
        let mut sync = AutoSync::spawn(Duration::from_secs(60), start, move |job| {
            n += 1;
            match n {
                1 => {
                    assert!(job.opening);
                    anyhow::bail!("offline")
                }
                2 => {
                    assert!(!job.opening && !job.final_save);
                    assert_eq!(job.position.char_offset, 20);
                }
                3 => {
                    assert!(job.final_save);
                    assert_eq!(job.position.char_offset, 30);
                }
                _ => panic!("extra sync"),
            }
            Ok(Update::Sent)
        })
        .unwrap();
        let t = Instant::now();
        assert_eq!(wait(&mut sync, t, start), Update::Offline);
        assert_eq!(sync.poll(t + Duration::from_secs(59), start, true), None);
        assert!(!sync.busy);
        assert_eq!(
            wait(
                &mut sync,
                t + Duration::from_secs(60),
                TextPosition::new(0, 20)
            ),
            Update::Sent
        );
        assert_eq!(sync.finish(TextPosition::new(0, 30)), Update::Sent);
    }

    fn wait(sync: &mut AutoSync, t: Instant, pos: TextPosition) -> Update {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(result) = sync.poll(t, pos, true) {
                return result;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    #[test]
    fn delayed_open_never_overrides_user_navigation() {
        let pos = TextPosition::new(0, 0);
        let mut sync = AutoSync::spawn(Duration::from_secs(60), pos, |_| {
            Ok(Update::Resume(TextPosition::new(0, 80)))
        })
        .unwrap();
        sync.moved();
        assert_eq!(wait(&mut sync, Instant::now(), pos), Update::Ahead);
    }
}
