//! What a start does with the copies that AutoRecover left (`localslides_engine::recovery`), and what the
//! end of the system's session (Windows: a sign-out, a shutdown) adds to them.
//!
//! AutoRecover writes a copy of each unsaved presentation every few minutes. When the session ends there is
//! no question to ask and no other minute: [`Recovery::session_ending`] writes what each presentation holds
//! now, the text being typed included.
//!
//! A copy that ends the app when it is opened, or in the first frames that draw it, must not do so at every
//! start, nor keep the good ones closed: `<uid>.opening` counts the starts in a row that did not get past
//! it. The copies without one are opened together. A copy that was open when a start ended is a suspect, and
//! those are opened one at a time, each after the frames of the one before: the next crash is its own doing,
//! and after [`TRIES`] the copy is left alone. One interrupted start (the computer lost power) blocks
//! nothing. A copy that is not opened stays on the disk, and the app says which and where. The person can ask for
//! it (File ▸ Open ▸ Recover Unsaved Presentations, `file.recovery.open`): something else may have ended the app.
//! Those come one at a time too, and what each does is counted as before.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use localslides_engine::recovery::{self as copies, MAX_REOPEN, TRIES, Unsaved, Waiting};
use localslides_ui_egui::SlideApp;

/// The app has shown what it opened, and goes on.
const FIRST_FRAMES: u32 = 10;
/// How long one phase of the end of the session waits for the copies. Windows gives the app about five
/// seconds for everything; what is not done goes on being written until the system ends the process.
pub const WAIT: Duration = Duration::from_millis(1500);

/// A presentation to copy, and who waits to know that it is on the disk.
type Job = (Unsaved, Sender<bool>);

pub struct Recovery {
    dir: PathBuf,
    /// The thread that writes the copies at the end of the session, one after the other: a big presentation
    /// must not hold the answer the system waits for.
    writer: Option<Sender<Job>>,
    /// The presentations just opened from copies and being drawn for the first time, with the tries each had,
    /// and for how many frames, up to [`FIRST_FRAMES`].
    drawing: Vec<(u64, u32)>,
    frames: u32,
    /// The copies that were open when an earlier start ended, to be opened one at a time.
    suspects: VecDeque<Waiting>,
    /// The copies that were not opened, by title and file, until the person is told.
    left: Vec<(String, PathBuf)>,
}

/// Opens a copy, which this instance has taken, in the app.
type Open<'a> = &'a dyn Fn(&mut SlideApp, &Path, &Waiting) -> Result<(), String>;

fn open_copy(app: &mut SlideApp, dir: &Path, copy: &Waiting) -> Result<(), String> {
    match copies::open_entry(&mut app.session, dir, copy.uid) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err("another instance has it".into()),
        Err(e) => Err(e.to_string()),
    }
}

impl Recovery {
    /// The copies in the folder `dir`, which AutoRecover uses from here on. Nothing is read or made yet.
    pub fn new(dir: PathBuf, app: &mut SlideApp) -> Self {
        app.session.recovery_dir = Some(dir.clone());
        Self { dir, writer: None, drawing: Vec::new(), frames: 0, suspects: VecDeque::new(), left: Vec::new() }
    }

    /// Opens every copy that no running app holds, but for the suspects, which come one at a time.
    pub fn reopen(&mut self, app: &mut SlideApp) {
        self.reopen_with(app, &open_copy);
    }

    fn reopen_with(&mut self, app: &mut SlideApp, open: Open<'_>) {
        let (blocked, mut waiting): (Vec<_>, Vec<_>) = copies::waiting(&app.session, &self.dir).into_iter().partition(|copy| copy.tries >= TRIES);
        for copy in blocked {
            self.leave(copy, "the app ended each time it was opened");
        }
        if waiting.len() > MAX_REOPEN {
            log::warn!("recovery: {} copies wait for the next start", waiting.len() - MAX_REOPEN);
            waiting.truncate(MAX_REOPEN);
        }
        let (suspects, clean): (Vec<_>, Vec<_>) = waiting.into_iter().partition(|copy| copy.tries > 0);
        self.suspects = suspects.into();
        for copy in clean {
            self.open(app, copy, open);
        }
        // Something to start with, in the place of the start screen.
        while self.drawing.is_empty()
            && let Some(copy) = self.suspects.pop_front()
        {
            self.open(app, copy, open);
        }
        copies::tidy(&self.dir);
        app.tell_recovered(self.drawing.len());
    }

    /// Opens one copy, to be watched while it is drawn for the first time.
    fn open(&mut self, app: &mut SlideApp, copy: Waiting, open: Open<'_>) {
        // Another instance may have it by now, and then the mark is that one's too.
        if !copies::take(&self.dir, copy.uid) {
            return;
        }
        // Before the presentation is read: what ends the process runs nothing after it.
        copies::mark(&self.dir, copy.uid, copy.tries.saturating_add(1));
        let opened = catch_unwind(AssertUnwindSafe(|| open(app, &self.dir, &copy))).unwrap_or_else(|_| Err("internal error".into()));
        // Another copy that ends the app is not this one's doing. The frames that draw it count next.
        copies::mark(&self.dir, copy.uid, if opened.is_ok() { copy.tries } else { 0 });
        match opened {
            Ok(()) => self.drawing.push((copy.uid, copy.tries)),
            Err(e) => self.leave(copy, &e),
        }
    }

    /// `copy` stays where it is, for the person to be told of.
    fn leave(&mut self, copy: Waiting, why: &str) {
        log::warn!("recovery: {} is not opened, and stays there: {why}", copy.file.display());
        self.left.push((copy.title, copy.file));
    }

    /// The person asked for the copies, and the app has just opened `asked`, with the tries each had: they are
    /// watched as those of the start, and the others that ended the app come after them, the least tried first.
    fn watch(&mut self, app: &SlideApp, asked: Vec<(u64, u32)>) {
        self.drawing.extend(asked);
        self.frames = 0;
        let waiting = copies::waiting(&app.session, &self.dir);
        self.left.retain(|(_, file)| waiting.iter().any(|copy| copy.tries == 0 && copy.file == *file));
        let mut suspects: Vec<_> = waiting.into_iter().filter(|copy| copy.tries > 0).collect();
        suspects.sort_by_key(|copy| copy.tries);
        self.suspects = suspects.into();
    }

    /// Called every frame, before it is drawn. Whether the next frame should come by itself.
    pub fn tick(&mut self, app: &mut SlideApp) -> bool {
        let asked = std::mem::take(&mut app.session.recovered);
        if !asked.is_empty() {
            self.watch(app, asked);
        }
        // All of them at once: the suspects still to be opened may add to it.
        if self.suspects.is_empty() && !self.left.is_empty() && app.tell_unopened_copies(&self.left) {
            self.left.clear();
        }
        if self.drawing.is_empty() {
            let Some(copy) = self.suspects.pop_front() else { return false };
            self.open(app, copy, &open_copy);
            app.tell_recovered(self.drawing.len());
            if self.drawing.is_empty() {
                // It was not opened: the next frame says so, and goes on to the next one.
                return true;
            }
        }
        // Only now: a start that finds no graphics never gets here, and says nothing about the copies.
        if self.frames == 0 {
            self.drawing.iter().for_each(|(uid, tries)| copies::mark(&self.dir, *uid, tries.saturating_add(1)));
        }
        self.frames += 1;
        if self.frames >= FIRST_FRAMES {
            self.got_past_the_copies();
        }
        true
    }

    /// The app got here with these copies open: they are harmless.
    fn got_past_the_copies(&mut self) {
        self.drawing.drain(..).for_each(|(uid, _)| copies::mark(&self.dir, uid, 0));
        self.frames = 0;
    }

    /// The session of the system is ending: hands every unsaved presentation of `app` to the thread that
    /// writes the copies. [`Self::wait`] waits for them. Asks nothing and changes no presentation.
    pub fn session_ending(&mut self, app: &SlideApp) -> (usize, Receiver<bool>) {
        self.got_past_the_copies();
        let mut works = app.unsaved_work();
        // One full of video must not keep the others from the disk.
        works.sort_by_key(Unsaved::weight);
        let (tell, done) = channel();
        let count = works.len();
        for work in works {
            self.write((work, tell.clone()));
        }
        (count, done)
    }

    fn write(&mut self, job: Job) {
        let writer = match &self.writer {
            Some(writer) => writer,
            None => {
                let (give, jobs) = channel::<Job>();
                let dir = self.dir.clone();
                let write = move || {
                    for (work, tell) in jobs {
                        let written = copies::write(&dir, &work).inspect_err(|e| log::warn!("recovery: a copy was not written: {e}"));
                        // Nobody waits any more once the time is over.
                        let _ = tell.send(written.is_ok());
                    }
                };
                match std::thread::Builder::new().name("recovery".into()).spawn(write) {
                    Ok(_) => self.writer.insert(give),
                    Err(e) => return log::warn!("recovery: no thread to write the copies: {e}"),
                }
            }
        };
        if writer.send(job).is_err() {
            log::warn!("recovery: the thread that writes the copies is gone");
            self.writer = None;
        }
    }

    /// Waits until `deadline` for the `count` copies of [`Self::session_ending`], and gives back how many are
    /// not on the disk. Those still go on being written.
    pub fn wait((count, done): (usize, Receiver<bool>), deadline: Instant) -> usize {
        let mut written = 0;
        for _ in 0..count {
            match done.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(true) => written += 1,
                Ok(false) => {}
                Err(_) => break,
            }
        }
        let missing = count - written;
        if missing > 0 {
            log::warn!("recovery: {missing} unsaved presentations have no copy of this moment yet");
        }
        missing
    }

    /// The app closes in the usual way: the presentations with nothing to save leave no copy, one still being
    /// written included. (Those the person chose not to save lost theirs with that answer.)
    pub fn close(&mut self, app: &SlideApp) {
        self.got_past_the_copies();
        app.session.documents().iter().filter(|d| !d.is_dirty()).for_each(|d| copies::discard(&self.dir, d.uid));
    }
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
