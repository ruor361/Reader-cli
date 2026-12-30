//! Serial background KOSync for one open book. The UI remains the sole owner
//! of live position and the local writer remains independent of the network.
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
    /// Unix seconds when this position was written locally, when known.
    local_ts: Option<f64>,
}

pub(crate) struct AutoSync {
    jobs: SyncSender<Job>,
    results: Receiver<(Job, Update)>,
    interval: Duration,
    due: Instant,
    busy: bool,
    moved: bool,
    saved_ts: Option<f64>,
    last_move: Option<f64>,
}

fn unix_seconds(time: SystemTime) -> Option<f64> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs_f64())
}

fn now_seconds() -> f64 {
    unix_seconds(SystemTime::now()).unwrap_or(0.0)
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
        let saved_ts = book.progress_updated.and_then(unix_seconds);
        let sync = Self::spawn(
            Duration::from_secs(seconds.clamp(10, 86400)),
            entry.progress.position,
            saved_ts,
            move |job| {
                entry.progress.position = job.position;
                let comparison = client.compare(&entry)?;
                let decision = decide(&entry, &comparison, job.opening, last_synced, job.local_ts)?;
                if decision != Update::Unchanged && diverged(&expected, comparison.remote.as_ref())
                {
                    return Ok(Update::Conflict);
                }
                expected = Some(if decision == Update::Sent {
                    // decide() already gated this push; force is required for
                    // last-writer-wins uploads the remote is ahead of.
                    client.push(&comparison, true)?;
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
        initial_ts: Option<f64>,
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
            local_ts: initial_ts,
        })?;
        Ok(Self {
            jobs,
            results,
            interval,
            due: Instant::now() + interval,
            busy: true,
            moved: false,
            saved_ts: initial_ts,
            last_move: None,
        })
    }

    pub fn moved(&mut self) {
        self.moved = true;
        self.last_move = Some(now_seconds());
    }

    fn job_ts(&self) -> Option<f64> {
        self.last_move.or(self.saved_ts)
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
                    local_ts: self.job_ts(),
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
                local_ts: self.job_ts(),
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
    local_ts: Option<f64>,
) -> Result<Update> {
    let position = book.progress.position;
    if let Some(remote) = &cmp.remote {
        let target = remote.position(book)?;
        if target == position
            || (book.format == BookFormat::Pdf && target.section_index == position.section_index)
        {
            return Ok(Update::Unchanged);
        }
        if let (Some(remote_ts), Some(local_ts)) = (remote.timestamp, local_ts) {
            // Last-writer-wins on write time: a newer remote resumes or reports
            // ahead; a newer local position is pushed even when the remote
            // percentage is further along.
            if remote_ts > local_ts {
                return Ok(if opening {
                    Update::Resume(target)
                } else {
                    Update::Ahead
                });
            }
            if position == TextPosition::default() || last_synced == Some(position) {
                return Ok(Update::Unchanged);
            }
            return Ok(Update::Sent);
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
        state_at(at, None)
    }
    fn state_at(at: usize, timestamp: Option<f64>) -> Snapshot {
        Snapshot {
            document: "sample".into(),
            progress: format!("p{at}"),
            percentage: at as f64 / 100.0,
            timestamp,
        }
    }
    #[test]
    fn resume_only_on_open_no_rewind_no_empty_push() {
        let mut entry = book();
        let mut cmp = Comparison {
            local: state(0),
            remote: None,
        };
        assert_eq!(
            decide(&entry, &cmp, true, None, None).unwrap(),
            Update::Unchanged
        );
        cmp.remote = Some(state(55));
        assert_eq!(
            decide(&entry, &cmp, true, None, None).unwrap(),
            Update::Resume(TextPosition::new(0, 55))
        );
        assert_eq!(
            decide(&entry, &cmp, false, None, None).unwrap(),
            Update::Ahead
        );
        cmp.local = state(75);
        entry.progress = Progress::new(TextPosition::new(0, 75));
        assert_eq!(
            decide(&entry, &cmp, false, None, None).unwrap(),
            Update::Sent
        );
        assert_eq!(
            decide(&entry, &cmp, false, Some(entry.progress.position), None).unwrap(),
            Update::Unchanged
        );
        cmp.remote = Some(state(75));
        assert_eq!(
            decide(&entry, &cmp, false, None, None).unwrap(),
            Update::Unchanged
        );
    }

    #[test]
    fn newer_remote_timestamp_resumes_on_open_and_reports_ahead() {
        let mut entry = book();
        entry.progress = Progress::new(TextPosition::new(0, 40));
        let mut remote = state_at(55, Some(200.0));
        remote.progress = "reader-v2-0-55".into();
        let mut cmp = Comparison {
            local: state(40),
            remote: Some(remote),
        };
        assert_eq!(
            decide(&entry, &cmp, true, None, Some(100.0)).unwrap(),
            Update::Resume(TextPosition::new(0, 55))
        );
        assert_eq!(
            decide(&entry, &cmp, false, None, Some(100.0)).unwrap(),
            Update::Ahead
        );
        cmp.remote.as_mut().unwrap().timestamp = Some(50.0);
        assert_eq!(
            decide(&entry, &cmp, true, None, Some(100.0)).unwrap(),
            Update::Sent
        );
    }

    #[test]
    fn newer_local_timestamp_pushes_despite_remote_percentage_ahead() {
        let mut entry = book();
        entry.progress = Progress::new(TextPosition::new(0, 40));
        // Remote claims 55% but was written before the local 40% position.
        let remote = state_at(55, Some(100.0));
        let cmp = Comparison {
            local: state(40),
            remote: Some(remote),
        };
        assert_eq!(
            decide(&entry, &cmp, false, None, Some(200.0)).unwrap(),
            Update::Sent
        );
        assert_eq!(
            decide(&entry, &cmp, true, None, Some(200.0)).unwrap(),
            Update::Sent
        );
        assert_eq!(
            decide(
                &entry,
                &cmp,
                false,
                Some(entry.progress.position),
                Some(200.0)
            )
            .unwrap(),
            Update::Unchanged
        );
        // A default position is never pushed, even when newer.
        entry.progress = Progress::default();
        assert_eq!(
            decide(&entry, &cmp, false, None, Some(200.0)).unwrap(),
            Update::Unchanged
        );
    }

    #[test]
    fn equal_positions_stay_unchanged_before_timestamp_checks() {
        let mut entry = book();
        entry.progress = Progress::new(TextPosition::new(0, 55));
        let remote = state_at(55, Some(999.0));
        let cmp = Comparison {
            local: state(55),
            remote: Some(remote),
        };
        assert_eq!(
            decide(&entry, &cmp, true, None, Some(1.0)).unwrap(),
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
        let mut sync = AutoSync::spawn(Duration::from_secs(60), start, None, move |job| {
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
    fn moved_marks_local_write_time_for_later_jobs() {
        let pos = TextPosition::new(0, 0);
        let (tx, rx) = mpsc::channel();
        let mut sync = AutoSync::spawn(Duration::from_secs(60), pos, Some(100.0), move |job| {
            tx.send((job.opening, job.local_ts)).unwrap();
            Ok(Update::Unchanged)
        })
        .unwrap();
        let t = Instant::now();
        assert_eq!(wait(&mut sync, t, pos), Update::Unchanged);
        assert_eq!(rx.try_recv().unwrap(), (true, Some(100.0)));
        sync.moved();
        assert_eq!(
            wait(&mut sync, t + Duration::from_secs(61), pos),
            Update::Unchanged
        );
        let ts = rx.try_recv().unwrap().1;
        assert!(ts.is_some_and(|ts| ts > 100.0));
    }

    #[test]
    fn delayed_open_never_overrides_user_navigation() {
        let pos = TextPosition::new(0, 0);
        let mut sync = AutoSync::spawn(Duration::from_secs(60), pos, None, |_| {
            Ok(Update::Resume(TextPosition::new(0, 80)))
        })
        .unwrap();
        sync.moved();
        assert_eq!(wait(&mut sync, Instant::now(), pos), Update::Ahead);
    }
}
