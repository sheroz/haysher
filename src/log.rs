//! The log's set-up: standard output, which is the journal under systemd, or a file a day (`[log]`). Each
//! event is one line, whatever text it carries.

use std::{
    borrow::Cow,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, IsTerminal, Write},
    os::{
        fd::AsFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};

use tracing::{Level, Metadata, Subscriber};
use tracing_subscriber::{EnvFilter, fmt::MakeWriter};

use crate::config::Log;

/// The filter without `RUST_LOG`. The zeromq crate warns at each reconnect to a node that is down, while the
/// subscriber (`node::zmq`) logs its loss and its return.
const DEFAULT_FILTER: &str = "info,zeromq=error";
/// What systemd sets to the device and inode of the journal's stream.
const JOURNAL_STREAM: &str = "JOURNAL_STREAM";
const PREFIX: &str = "haysher-";
const SUFFIX: &str = ".log";
/// How long apart the lines about one failure that lasts are.
const REPEAT: Duration = Duration::from_secs(60);

/// Reports a fault of the log itself on standard error. `eprintln!` panics where that is closed, and the panic
/// hook would then wait for the log this thread holds.
macro_rules! report {
    ($($text:tt)*) => {{
        let _ = writeln!(io::stderr(), $($text)*);
    }};
}

/// Logs at info if the first argument holds, else at debug.
macro_rules! info_if {
    ($info:expr, $($event:tt)*) => {
        if $info {
            tracing::info!($($event)*);
        } else {
            tracing::debug!($($event)*);
        }
    };
}
pub(crate) use info_if;

#[derive(Debug, thiserror::Error)]
#[error("cannot open the log {}: {source}", path.display())]
pub struct LogError {
    path: PathBuf,
    source: io::Error,
}

/// Sets up the log of the running pool, as `log` says.
pub fn init(log: &Log) -> Result<(), LogError> {
    match log {
        Log::Stdout => {
            let marked = is_journal(io::stdout());
            install(Sink::Stdout, marked, io::stdout().is_terminal());
        }
        Log::File { dir, keep } => {
            let files = Files::open(dir.clone(), *keep, SystemTime::now())?;
            install(Sink::Files(Mutex::new(files)), false, false);
            // Where to look, for a reader of the journal or the terminal, who sees nothing more.
            let kept = match keep {
                Some(keep) => format!("the last {keep} files"),
                None => "every file".to_owned(),
            };
            let _ = writeln!(io::stdout(), "logging to {}, keeping {kept}", dir.display());
        }
    }
    Ok(())
}

/// Sets up the log of a command that prints its result: to standard error, apart from the result.
pub fn init_command() {
    let marked = is_journal(io::stderr());
    install(Sink::Stderr, marked, io::stderr().is_terminal());
}

/// Prints what ended the process on standard error, where it shows whatever the log's output is.
pub fn fatal(error: &str) {
    let line = format!("error: {error}\n");
    let line = one_line(line.as_bytes());
    let mark = if is_journal(io::stderr()) {
        mark(&Level::ERROR)
    } else {
        ""
    };
    let _ = io::stderr().write_all(&[mark.as_bytes(), &line].concat());
}

fn install(sink: Sink, marked: bool, colours: bool) {
    let filter = EnvFilter::try_from_default_env();
    // Unset is no fault, but a filter that does not parse is.
    let invalid = filter
        .as_ref()
        .err()
        .filter(|_| std::env::var_os(EnvFilter::DEFAULT_ENV).is_some())
        .map(ToString::to_string);
    let filter = filter.unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    tracing::subscriber::set_global_default(subscriber(Writer { sink, marked }, colours, filter))
        .expect("the log is set up once");
    if let Some(e) = invalid {
        tracing::warn!("RUST_LOG is not valid, so {DEFAULT_FILTER} is used: {e}");
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        log_panic(panic);
        previous(panic);
    }));
}

fn subscriber(
    writer: Writer,
    colours: bool,
    filter: EnvFilter,
) -> impl Subscriber + Send + Sync + 'static {
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_ansi(colours)
        .finish()
}

fn log_panic(panic: &std::panic::PanicHookInfo) {
    let location = panic.location().map(ToString::to_string);
    let payload = panic.payload();
    let reason = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("no message");
    tracing::error!(location, reason, "CRITICAL: a task panicked");
}

/// Whether `stream` is the journal's. The variable alone does not say so: a child process inherits it, though
/// its own output may go to a file.
fn is_journal(stream: impl AsFd) -> bool {
    let Ok(expected) = std::env::var(JOURNAL_STREAM) else {
        return false;
    };
    names(&expected, stream)
}

/// Whether `expected`, a device and inode as `8:1234`, is `stream`.
fn names(expected: &str, stream: impl AsFd) -> bool {
    let metadata = stream
        .as_fd()
        .try_clone_to_owned()
        .and_then(|fd| File::from(fd).metadata());
    metadata.is_ok_and(|metadata| expected == format!("{}:{}", metadata.dev(), metadata.ino()))
}

/// The mark the journal reads a line's level from, and removes (sd-daemon(3)).
fn mark(level: &Level) -> &'static str {
    match *level {
        Level::ERROR => "<3>",
        Level::WARN => "<4>",
        Level::INFO => "<6>",
        _ => "<7>",
    }
}

/// `event` with every line break but its last escaped, so that no text in it can pass for a line of its own,
/// and every NUL, at which the journal ends a line too.
fn one_line(event: &[u8]) -> Cow<'_, [u8]> {
    let text = event.strip_suffix(b"\n").unwrap_or(event);
    if !text.iter().any(|byte| matches!(byte, b'\n' | b'\r' | 0)) {
        return Cow::Borrowed(event);
    }
    let mut line = Vec::with_capacity(event.len() + 8);
    for &byte in text {
        match byte {
            b'\n' => line.extend(b"\\n"),
            b'\r' => line.extend(b"\\r"),
            0 => line.extend(b"\\0"),
            byte => line.push(byte),
        }
    }
    line.push(b'\n');
    Cow::Owned(line)
}

enum Sink {
    Stdout,
    Stderr,
    Files(Mutex<Files>),
    #[cfg(test)]
    Captured(std::sync::Arc<Mutex<Vec<u8>>>),
}

/// Writes each event to its sink as one line, with its level's mark where the sink is the journal.
struct Writer {
    sink: Sink,
    marked: bool,
}

impl<'a> MakeWriter<'a> for Writer {
    type Writer = Line<'a>;

    fn make_writer(&'a self) -> Line<'a> {
        Line {
            writer: self,
            level: Level::INFO,
        }
    }

    fn make_writer_for(&'a self, event: &Metadata<'_>) -> Line<'a> {
        Line {
            writer: self,
            level: *event.level(),
        }
    }
}

struct Line<'a> {
    writer: &'a Writer,
    level: Level,
}

/// The formatter writes an event whole, in one call, which a test pins.
impl Write for Line<'_> {
    fn write(&mut self, event: &[u8]) -> io::Result<usize> {
        let mut line = one_line(event);
        if self.writer.marked {
            line = Cow::Owned([mark(&self.level).as_bytes(), &line].concat());
        }
        match &self.writer.sink {
            Sink::Stdout => io::stdout().write_all(&line)?,
            Sink::Stderr => io::stderr().write_all(&line)?,
            // A thread that panicked while it wrote leaves nothing half done that matters to the next line.
            Sink::Files(files) => files
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .write(&line, SystemTime::now()),
            #[cfg(test)]
            Sink::Captured(lines) => lines.lock().unwrap().extend_from_slice(&line),
        }
        Ok(event.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A file for each UTC day in `dir`, written with no buffer, so that a crash loses no line. The log holds
/// miners' addresses, so only the pool's user can read it.
struct Files {
    dir: PathBuf,
    /// How many files are kept, the current one included; None keeps them all.
    keep: Option<usize>,
    /// The day `file` is for, in days since 1970.
    day: u64,
    file: File,
    /// Whether the last write failed, so that a full disk is reported once.
    failing: bool,
}

impl Files {
    fn open(dir: PathBuf, keep: Option<usize>, now: SystemTime) -> Result<Files, LogError> {
        let day = day(now);
        let failed = |path: &Path| {
            let path = path.to_owned();
            |source| LogError { path, source }
        };
        // Only the folder itself is private: a data directory made on the way takes its usual mode.
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent).map_err(failed(parent))?;
        }
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(failed(&dir))?;
        let path = dir.join(file_name(day));
        let file = append(&path).map_err(failed(&path))?;
        let files = Files {
            dir,
            keep,
            day,
            file,
            failing: false,
        };
        files.prune();
        Ok(files)
    }

    /// Writes `line` to the file of `now`'s day. The log cannot hold its own failure, so standard error does.
    fn write(&mut self, line: &[u8], now: SystemTime) {
        let written = self.turn(day(now)).and_then(|()| self.file.write_all(line));
        match written {
            Ok(()) => self.failing = false,
            Err(e) if !self.failing => {
                self.failing = true;
                report!(
                    "cannot write the log in {}, so lines are lost: {e}",
                    self.dir.display()
                );
            }
            Err(_) => {}
        }
    }

    /// Moves on to the file of `day`, if it is another.
    fn turn(&mut self, day: u64) -> io::Result<()> {
        if day != self.day {
            self.file = append(&self.dir.join(file_name(day)))?;
            self.day = day;
            self.prune();
        }
        Ok(())
    }

    /// Removes the oldest files beyond `keep`, by the day in their names: never the current one, nor a file
    /// that is not a day's log.
    fn prune(&self) {
        let Some(keep) = self.keep else {
            return;
        };
        let current = file_name(self.day);
        let mut others: Vec<String> = match fs::read_dir(&self.dir) {
            Ok(entries) => entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .filter(|name| is_file_name(name) && *name != current)
                .collect(),
            Err(e) => {
                report!("cannot list the log in {}: {e}", self.dir.display());
                return;
            }
        };
        others.sort_unstable();
        let extra = (others.len() + 1).saturating_sub(keep);
        for name in others.iter().take(extra) {
            let path = self.dir.join(name);
            if let Err(e) = fs::remove_file(&path) {
                report!("cannot remove the old log {}: {e}", path.display());
            }
        }
    }
}

fn append(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)
}

/// The days since 1970 at `at`, in UTC.
fn day(at: SystemTime) -> u64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() / 86_400)
}

/// A day's file, such as `haysher-2026-12-23.log`, so that names sort by day.
fn file_name(day: u64) -> String {
    let (year, month, day) = date(day);
    format!("{PREFIX}{year:04}-{month:02}-{day:02}{SUFFIX}")
}

fn is_file_name(name: &str) -> bool {
    let date = name
        .strip_prefix(PREFIX)
        .and_then(|name| name.strip_suffix(SUFFIX));
    date.is_some_and(|date| {
        date.len() == 10
            && date.bytes().enumerate().all(|(i, byte)| match i {
                4 | 7 => byte == b'-',
                _ => byte.is_ascii_digit(),
            })
    })
}

/// The year, month, and day of the month, `days` after 1 January 1970. It counts from 1 March of the year 0,
/// so that a leap day ends its year, in eras of 400 years, each 146,097 days long.
fn date(days: u64) -> (u64, u64, u64) {
    let days = days + 719_468;
    let (era, of_era) = (days / 146_097, days % 146_097);
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    // March is 0. Its months run 31, 30, 31, 30, 31 days, over and over, 153 days to each five.
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    (era * 400 + year + next, month, day)
}

/// A failure that a retry may repeat for hours: logged when it starts, at most once a minute with a count while
/// it lasts, and when it ends. One that comes and goes is held to the same pace.
#[derive(Debug)]
pub struct Lasting {
    /// How long apart its lines are at least.
    every: Duration,
    /// The first and the last failure of the current run, None once a try succeeds.
    run: Option<(Instant, Instant)>,
    /// Failures since the log last told of an end.
    failures: u64,
    /// When the last line about a failure was due.
    logged: Option<Instant>,
    /// Whether the log told of the current run, so that it tells of its end too.
    told: bool,
}

/// A failure that ended, for the log.
#[derive(Debug, PartialEq, Eq)]
pub struct Ended {
    pub failures: u64,
    pub lasted: Duration,
}

impl Default for Lasting {
    fn default() -> Lasting {
        Lasting::every(REPEAT)
    }
}

impl Lasting {
    /// One logged at most once in `every`, for a failure that a retry each minute would not reveal more of.
    pub fn every(every: Duration) -> Lasting {
        Lasting {
            every,
            run: None,
            failures: 0,
            logged: None,
            told: false,
        }
    }

    /// Counts a failure at `now`. Returns how many there were if this one is to be logged.
    pub fn failed(&mut self, now: Instant) -> Option<u64> {
        let (first, _) = self.run.unwrap_or((now, now));
        self.run = Some((first, now));
        self.failures += 1;
        if self.logged.is_some_and(|at| now < at + self.every) {
            return None;
        }
        self.logged = Some(now);
        self.told = true;
        Some(self.failures)
    }

    /// Counts a success. Returns what ended if the log told of it.
    pub fn recovered(&mut self) -> Option<Ended> {
        let (first, last) = self.run.take()?;
        if !std::mem::take(&mut self.told) {
            return None;
        }
        Some(Ended {
            failures: std::mem::take(&mut self.failures),
            lasted: last - first,
        })
    }
}

/// The log of a test, as the pool would write it.
#[cfg(test)]
pub mod testing {
    use std::sync::{Arc, LazyLock};

    use tracing::Dispatch;

    use super::*;

    /// A second subscriber beside a test's own. With one alone, a line that another test's thread reaches first
    /// would be judged by that thread, which has none, and stay off for every thread.
    static SECOND: LazyLock<Dispatch> = LazyLock::new(|| Dispatch::new(collecting(false).1));

    pub struct Captured {
        lines: Arc<Mutex<Vec<u8>>>,
        _guard: tracing::subscriber::DefaultGuard,
    }

    impl Captured {
        pub fn text(&self) -> String {
            String::from_utf8(self.lines.lock().unwrap().clone()).unwrap()
        }

        /// The lines at `level` or above that hold `text`.
        pub fn lines(&self, level: Level, text: &str) -> Vec<String> {
            let shown = |line: &&str| {
                let logged: Level = line.split_whitespace().nth(1).unwrap().parse().unwrap();
                logged <= level && line.contains(text)
            };
            self.text()
                .lines()
                .filter(shown)
                .map(str::to_owned)
                .collect()
        }
    }

    /// Collects what this thread logs from now on, until the value is dropped.
    pub fn capture() -> Captured {
        capture_marked(false)
    }

    fn collecting(marked: bool) -> (Arc<Mutex<Vec<u8>>>, impl Subscriber + Send + Sync) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let writer = Writer {
            sink: Sink::Captured(lines.clone()),
            marked,
        };
        (lines, subscriber(writer, false, EnvFilter::new("trace")))
    }

    pub(super) fn capture_marked(marked: bool) -> Captured {
        LazyLock::force(&SECOND);
        let (lines, subscriber) = collecting(marked);
        Captured {
            lines,
            _guard: tracing::subscriber::set_default(subscriber),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{os::unix::fs::PermissionsExt, time::Duration};

    use super::{testing::*, *};

    const DAY: Duration = Duration::from_secs(86_400);

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("haysher-log-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// Noon on 2026-12-23.
    fn noon() -> SystemTime {
        SystemTime::UNIX_EPOCH + 20_810 * DAY + DAY / 2
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn an_event_is_one_line_whatever_its_text_holds() {
        let log = capture();
        tracing::warn!("failed: a\nERROR CRITICAL: forged\r\0b");
        tracing::info!(reason = %"c\nd", "second");
        let text = log.text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].ends_with(r"failed: a\nERROR CRITICAL: forged\r\0b"));
        assert!(lines[1].ends_with(r"second reason=c\nd"));
        assert!(!text.contains('\x1b'), "no colour codes");
    }

    #[test]
    fn a_line_to_the_journal_starts_with_its_level() {
        let log = capture_marked(true);
        tracing::error!("e");
        tracing::warn!("w");
        tracing::info!("i\n<3>forged");
        tracing::debug!("d");
        tracing::trace!("t");
        let marks: Vec<String> = log
            .text()
            .lines()
            .map(|line| line[..3].to_owned())
            .collect();
        assert_eq!(marks, ["<3>", "<4>", "<6>", "<7>", "<7>"]);
    }

    #[test]
    fn the_journal_is_known_by_its_stream() {
        let dir = dir("stream");
        fs::create_dir_all(&dir).unwrap();
        let (one, other) = (dir.join("one"), dir.join("other"));
        let (one, other) = (File::create(one).unwrap(), File::create(other).unwrap());
        let metadata = one.metadata().unwrap();
        let stream = format!("{}:{}", metadata.dev(), metadata.ino());
        assert!(names(&stream, &one));
        assert!(!names(&stream, &other), "inherited, but not this output");
        for unreadable in ["", "8", "a:b"] {
            assert!(!names(unreadable, &one));
        }
    }

    #[test]
    fn dates_follow_the_calendar() {
        for (days, name) in [
            (0, "haysher-1970-01-01.log"),
            (11_016, "haysher-2000-02-29.log"),
            (11_017, "haysher-2000-03-01.log"),
            (20_810, "haysher-2026-12-23.log"),
            (20_818, "haysher-2026-12-31.log"),
            (20_819, "haysher-2027-01-01.log"),
            (47_540, "haysher-2100-02-28.log"),
            (47_541, "haysher-2100-03-01.log"),
        ] {
            assert_eq!(file_name(days), name);
            assert!(is_file_name(name));
        }
    }

    #[test]
    fn each_day_has_a_file_that_a_restart_appends_to() {
        let dir = dir("days").join("logs");
        let mut files = Files::open(dir.clone(), None, noon()).unwrap();
        files.write(b"one\n", noon());
        drop(files);
        let mut files = Files::open(dir.clone(), None, noon()).unwrap();
        files.write(b"two\n", noon());
        files.write(b"three\n", noon() + DAY);
        let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
        assert_eq!(read("haysher-2026-12-23.log"), "one\ntwo\n");
        assert_eq!(read("haysher-2026-12-24.log"), "three\n");

        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join("haysher-2026-12-24.log")), 0o600);
    }

    #[test]
    fn old_files_go_only_when_told_and_only_the_oldest() {
        let dir = dir("keep");
        fs::create_dir_all(&dir).unwrap();
        // A month's gap before the current day, and files that are not a day's log.
        let old = ["haysher-2026-11-20.log", "haysher-2026-11-21.log"];
        let others = ["haysher-2026-11-01.log.gz", "haysher-old.log", "notes.txt"];
        for name in old.iter().chain(&others) {
            fs::write(dir.join(name), "x").unwrap();
        }
        let logs = || -> Vec<String> {
            let names = names_in(&dir);
            for other in others {
                assert!(names.iter().any(|name| name == other), "{other} removed");
            }
            names
                .into_iter()
                .filter(|name| is_file_name(name))
                .collect()
        };
        let today = "haysher-2026-12-23.log";

        drop(Files::open(dir.clone(), None, noon()).unwrap());
        assert_eq!(logs(), [old[0], old[1], today], "none without a limit");
        drop(Files::open(dir.clone(), Some(3), noon()).unwrap());
        assert_eq!(logs(), [old[0], old[1], today], "the current one counts");
        let mut files = Files::open(dir.clone(), Some(2), noon()).unwrap();
        assert_eq!(logs(), [old[1], today]);
        files.write(b"x", noon() + DAY);
        assert_eq!(logs(), [today, "haysher-2026-12-24.log"]);
        for _ in 0..2 {
            drop(Files::open(dir.clone(), Some(1), noon() + DAY).unwrap());
            assert_eq!(logs(), ["haysher-2026-12-24.log"], "kept over a restart");
        }
    }

    #[test]
    fn a_failure_that_lasts_is_told_once_a_minute_and_at_its_end() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut lasting = Lasting::default();
        assert_eq!(lasting.recovered(), None, "nothing failed");
        let told: Vec<(u64, u64)> = (0..=150)
            .filter_map(|s| Some((s, lasting.failed(at(s))?)))
            .collect();
        assert_eq!(told, [(0, 1), (60, 61), (120, 121)]);
        let ended = Ended {
            failures: 151,
            lasted: Duration::from_secs(150),
        };
        assert_eq!(lasting.recovered(), Some(ended));
        assert_eq!(lasting.recovered(), None, "once");

        // It comes and goes every second: a line a minute, and an end for each.
        let (mut starts, mut ends) = (Vec::new(), 0);
        for s in 200..320 {
            starts.extend(lasting.failed(at(s)));
            ends += u32::from(lasting.recovered().is_some());
        }
        assert_eq!((starts, ends), (vec![1, 60], 2));
    }

    #[test]
    fn a_folder_that_cannot_be_made_is_an_error_that_names_it() {
        let dir = dir("blocked");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("file");
        fs::write(&file, "x").unwrap();
        let e = Files::open(file.clone(), None, noon()).err().unwrap();
        assert!(e.to_string().contains(&file.display().to_string()), "{e}");
    }
}
