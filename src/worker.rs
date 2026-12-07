use crate::{
    config::Settings,
    mail::{self, Body, Draft, Folder, Session, Snapshot},
};
use std::{
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

pub enum Command {
    Configure(u64, Settings, String, u64),
    SelectFolder {
        folder: String,
        view: u64,
    },
    Refresh,
    Poll,
    Read {
        folder: String,
        view: u64,
        uid: u32,
        validity: u32,
    },
    Mark {
        folder: String,
        view: u64,
        uid: u32,
        validity: u32,
        unread: bool,
    },
    MarkRead {
        folder: String,
        view: u64,
        validity: u32,
        uids: Option<Vec<u32>>,
    },
    Delete {
        folder: String,
        view: u64,
        validity: u32,
        uids: Vec<u32>,
        trash: Option<String>,
    },
    Send(Draft),
}

pub enum Event {
    Busy(u64, u64),
    Snapshot(u64, u64, Snapshot),
    Inbox(u64, Snapshot),
    Folders(u64, Vec<Folder>),
    Body(u64, u64, Body),
    Marked(u64, u64, usize),
    Deleted(u64, u64, Vec<u32>, bool),
    Sent(u64),
    Error(u64, u64, String),
}

pub fn start(ctx: eframe::egui::Context) -> (Sender<Command>, Receiver<Event>) {
    let (tx, rx) = mpsc::channel();
    let (events, output) = mpsc::channel();
    thread::spawn(move || {
        let (mut settings, mut session): (Option<Settings>, Option<Session>) = (None, None);
        let mut revision = 0;
        let mut folder = "INBOX".to_string();
        let mut view = 0;
        let mut folders_due = Instant::now();
        let mut due = Instant::now();
        let mut failures: u32 = 0;
        loop {
            let wait = if settings.is_some() {
                due.saturating_duration_since(Instant::now())
            } else {
                Duration::from_secs(3600)
            };
            let command = match rx.recv_timeout(wait) {
                Ok(c) => c,
                Err(mpsc::RecvTimeoutError::Timeout) if settings.is_some() => Command::Poll,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            if let Command::Configure(rev, config, selected, epoch) = command {
                revision = rev;
                folder = selected;
                view = epoch;
                folders_due = Instant::now();
                settings = Some(config);
                // Dropping closes the socket immediately; LOGOUT can block during an outage.
                session = None;
                failures = 0;
                due = Instant::now();
                continue;
            }
            let Some(config) = &settings else {
                continue;
            };
            if matches!(command, Command::Refresh) {
                folders_due = Instant::now();
            }
            if let Command::SelectFolder {
                folder: selected,
                view: epoch,
            } = &command
            {
                folder = selected.clone();
                view = *epoch;
            }
            let command_context = match &command {
                Command::Read { folder, view, .. }
                | Command::Mark { folder, view, .. }
                | Command::MarkRead { folder, view, .. }
                | Command::Delete { folder, view, .. } => Some((folder, view)),
                _ => None,
            };
            if command_context
                .is_some_and(|(selected, epoch)| *selected != folder || *epoch != view)
            {
                continue;
            }
            let _ = events.send(Event::Busy(revision, view));
            ctx.request_repaint();
            let result: anyhow::Result<()> = (|| {
                if let Command::Send(draft) = &command {
                    mail::send(config, draft)?;
                    let _ = events.send(Event::Sent(revision));
                    return Ok(());
                }
                if session.is_none() {
                    session = Some(mail::connect(config)?);
                }
                let connection = session.as_mut().unwrap();
                let mut marked = None;
                match command {
                    Command::Read { uid, validity, .. } => {
                        let body = mail::read(connection, &folder, validity, uid)?;
                        let _ = events.send(Event::Body(revision, view, body));
                    }
                    Command::Mark {
                        uid,
                        validity,
                        unread,
                        ..
                    } => {
                        mail::mark(connection, &folder, validity, uid, unread)?;
                        if !unread {
                            marked = Some(1);
                        }
                    }
                    Command::MarkRead { validity, uids, .. } => {
                        marked = Some(mail::mark_read(
                            connection,
                            &folder,
                            validity,
                            uids.as_deref(),
                        )?)
                    }
                    Command::Delete {
                        validity,
                        uids,
                        trash,
                        ..
                    } => {
                        mail::delete(connection, &folder, validity, &uids, trash.as_deref())?;
                        // Report mutation before refreshing: a refresh failure must
                        // not leave an already deleted message open in the reader.
                        let _ = events.send(Event::Deleted(revision, view, uids, trash.is_none()));
                    }
                    _ => {}
                }
                let inbox = mail::snapshot(connection, "INBOX", false)?;
                let _ = events.send(Event::Inbox(revision, inbox));
                if Instant::now() >= folders_due {
                    let folders = mail::folders(connection)?;
                    let _ = events.send(Event::Folders(revision, folders));
                    folders_due = Instant::now() + Duration::from_secs(120);
                }
                let snapshot = mail::snapshot(connection, &folder, true)?;
                let _ = events.send(Event::Snapshot(revision, view, snapshot));
                if let Some(count) = marked {
                    let _ = events.send(Event::Marked(revision, view, count));
                }
                Ok(())
            })();
            match result {
                Ok(()) => {
                    failures = 0;
                }
                Err(error) => {
                    session = None;
                    failures = failures.saturating_add(1);
                    let _ = events.send(Event::Error(revision, view, format!("{error:#}")));
                }
            }
            let backoff = config
                .poll_seconds
                .saturating_mul(1u64 << failures.min(4))
                .min(900);
            due = Instant::now() + Duration::from_secs(backoff);
            ctx.request_repaint();
        }
    });
    (tx, output)
}

#[derive(Default)]
pub struct NewMailTracker {
    watermark: Option<(u32, u32)>,
}
impl NewMailTracker {
    pub fn observe(&mut self, snapshot: &Snapshot) -> usize {
        let count = match self.watermark {
            Some((validity, next)) if validity == snapshot.validity => snapshot
                .unseen_uids
                .iter()
                .filter(|uid| **uid >= next)
                .count(),
            _ => 0,
        };
        // Mail can arrive between SELECT (UIDNEXT) and SEARCH/FETCH. Never notify
        // twice for a UID already observed in that same snapshot.
        let observed_next = snapshot
            .unseen_uids
            .iter()
            .copied()
            .chain(snapshot.headers.iter().map(|h| h.uid))
            .max()
            .map(|uid| uid.saturating_add(1))
            .unwrap_or(0)
            .max(snapshot.next_uid);
        let next = match self.watermark {
            Some((validity, previous)) if validity == snapshot.validity => {
                previous.max(observed_next)
            }
            _ => observed_next,
        };
        self.watermark = Some((snapshot.validity, next));
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snap(validity: u32, next_uid: u32, unseen: &[u32]) -> Snapshot {
        Snapshot {
            folder: "INBOX".into(),
            headers: vec![],
            unread: unseen.len(),
            total: 0,
            validity,
            next_uid,
            unseen_uids: unseen.to_vec(),
        }
    }
    #[test]
    fn notify_new_uids_even_when_unread_count_does_not_increase() {
        let mut t = NewMailTracker::default();
        assert_eq!(t.observe(&snap(1, 10, &[2, 3])), 0);
        assert_eq!(t.observe(&snap(1, 11, &[3, 10])), 1);
        assert_eq!(t.observe(&snap(1, 11, &[3, 10])), 0);
        assert_eq!(t.observe(&snap(2, 30, &[28, 29])), 0);
    }
    #[test]
    fn arrival_between_select_and_search_is_not_announced_twice() {
        let mut tracker = NewMailTracker::default();
        assert_eq!(tracker.observe(&snap(1, 10, &[2])), 0);
        assert_eq!(tracker.observe(&snap(1, 10, &[2, 10])), 1);
        assert_eq!(tracker.observe(&snap(1, 11, &[2, 10])), 0);
    }
}
