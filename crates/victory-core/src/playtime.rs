//! How long the game has been played, for the menu: kept in the file
//! `playtime` of the data folder (seconds). Without one, it starts from the
//! time the earlier run logs show the game presenting frames, from the first
//! log on; without logs, from zero.

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const FILE: &str = "playtime";
/// Said at the top of the file, for who finds the count wrong.
const NOTE: &str = "\
# VIctory playtime, in seconds: the number below. The F1 menu shows it.
# Wrong? Close the game first (it writes this file while it runs), change the
# number and save. Hours times 3600: 10 h = 36000, 40 h = 144000.
# Delete this file to have it estimated again from the logs in local/run/.
";
/// Between two frame lines of a log, more than this is not play.
const GAP_MOST: f64 = 30.0;
const SAVE_EVERY: Duration = Duration::from_secs(30);

/// Not known yet.
const UNKNOWN: u64 = u64::MAX;
static TOTAL: AtomicU64 = AtomicU64::new(UNKNOWN);

/// Starts counting, at the first call: when the game presents its first
/// frame. Time with the menu open or the game paused or minimized counts too. The earlier logs are read on a thread of its own.
pub fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let Some(file) = file() else { return };
        let logs = crate::menu::state_dir().map(|state| state.join("run"));
        let began = Instant::now();
        let spawned = std::thread::Builder::new()
            .name("playtime".into())
            .spawn(move || {
                let before =
                    read(&file).unwrap_or_else(|| logs.as_deref().map_or(0, seconds_in_logs));
                let mut saved: Option<Instant> = None;
                loop {
                    let total = before + began.elapsed().as_secs();
                    TOTAL.store(total, Ordering::Relaxed);
                    if saved.is_none_or(|at| at.elapsed() >= SAVE_EVERY) {
                        write(&file, total);
                        saved = Some(Instant::now());
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            });
        if let Err(e) = spawned {
            eprintln!("VIctory: playtime is not counted: {e}");
        }
    });
}

/// Seconds played, once known.
pub fn seconds() -> Option<u64> {
    Some(TOTAL.load(Ordering::Relaxed)).filter(|&s| s != UNKNOWN)
}

/// Writes the count now: before the game is left. Nothing before the count
/// is known (the thread writes it as soon as it is).
pub fn save() {
    if let (Some(file), Some(total)) = (file(), seconds()) {
        write(&file, total);
    }
}

/// `hh:mm`, and `1d hh:mm` from a day on.
pub fn text(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86400, seconds / 3600 % 24, seconds / 60 % 60);
    match days {
        0 => format!("{hours:02}:{minutes:02}"),
        _ => format!("{days}d {hours:02}:{minutes:02}"),
    }
}

/// The file, in the data folder the rest of the game uses
/// (`VICTORY_DATA_DIR`, `victory.toml`, else the user's folder).
fn file() -> Option<PathBuf> {
    static AT: OnceLock<Option<PathBuf>> = OnceLock::new();
    AT.get_or_init(|| match crate::Config::load() {
        Ok(config) => Some(config.data_dir.join(FILE)),
        Err(e) => {
            eprintln!("VIctory: playtime is not counted: {e:#}");
            None
        }
    })
    .clone()
}

fn read(file: &Path) -> Option<u64> {
    std::fs::read_to_string(file)
        .ok()?
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))?
        .parse()
        .ok()
}

fn write(file: &Path, seconds: u64) {
    let aside = file.with_extension("new");
    let written = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&aside, format!("{NOTE}{seconds}\n")))
        .and_then(|()| std::fs::rename(&aside, file));
    if let Err(e) = written {
        eprintln!("VIctory: playtime was not saved: {e}");
    }
}

/// The play the `play-*.log` files of `dir` show.
fn seconds_in_logs(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with("play-") && name.ends_with(".log")
        })
        .filter_map(|e| std::fs::File::open(e.path()).ok())
        .map(|f| seconds_in_log(std::io::BufReader::new(f)))
        .sum::<f64>() as u64
}

/// The time between a log's frame lines, which come while frames are
/// presented (loading and preparing pipelines before that do not count).
fn seconds_in_log(mut log: impl BufRead) -> f64 {
    let (mut line, mut last, mut sum) = (Vec::new(), None::<f64>, 0.0);
    while {
        line.clear();
        log.read_until(b'\n', &mut line).is_ok_and(|n| n != 0)
    } {
        if !line.windows(5).any(|w| w == b"stats") {
            continue;
        }
        let plain = without_colours(&String::from_utf8_lossy(&line));
        if !plain.contains(" stats: frame fps=") {
            continue;
        }
        let Some(at) = time_of(&plain) else { continue };
        if let Some(gap) = last.map(|l| at - l)
            && gap > 0.0
            && gap <= GAP_MOST
        {
            sum += gap;
        }
        last = Some(at);
    }
    sum
}

fn without_colours(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            chars.by_ref().find(char::is_ascii_alphabetic);
        } else {
            out.push(c);
        }
    }
    out
}

/// Seconds since 1970 of the `YYYY-MM-DDTHH:MM:SS.ffffffZ` a line starts with.
fn time_of(line: &str) -> Option<f64> {
    let stamp = line.split_whitespace().next()?.strip_suffix('Z')?;
    let (date, time) = stamp.split_once('T')?;
    let mut date = date.split('-').map(|p| p.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let mut time = time.split(':').map(|p| p.parse::<f64>().ok());
    let (hour, minute, second) = (time.next()??, time.next()??, time.next()??);
    // Days from 1970-01-01, counting years from March.
    let year = if month <= 2 { year - 1 } else { year };
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = year.div_euclid(400) * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year
        - 719_468;
    Some(days as f64 * 86400.0 + hour * 3600.0 + minute * 60.0 + second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_and_minutes_then_days() {
        assert_eq!(text(0), "00:00");
        assert_eq!(text(3 * 3600 + 5 * 60 + 59), "03:05");
        assert_eq!(text(86399), "23:59");
        assert_eq!(text(86400), "1d 00:00");
        assert_eq!(text(2 * 86400 + 3660), "2d 01:01");
    }

    #[test]
    fn times_are_read_across_days_and_leap_years() {
        assert_eq!(time_of("1970-01-01T00:00:00.0Z x"), Some(0.0));
        assert_eq!(time_of("2000-03-01T00:00:00Z x"), Some(951_868_800.0));
        assert_eq!(time_of("2026-12-04T01:23:14.5Z x"), Some(1_796_347_394.5));
        assert_eq!(time_of("not a time"), None);
    }

    #[test]
    fn logs_count_the_time_between_frame_lines() {
        let line = |t: &str| {
            format!(
                "\x1b[2m2026-12-03T{t}Z\x1b[0m \x1b[32m INFO\x1b[0m \x1b[2mstats\x1b[0m\x1b[2m:\x1b[0m frame \x1b[3mfps\x1b[0m=30\n"
            )
        };
        let log = [
            "2026-12-03T23:00:00Z  INFO stats: clock idle_ms=1\n".to_owned(),
            line("23:59:50.0"),
            line("23:59:51.0"),
            // A stop of ten minutes is not play.
            line("23:59:59.0").replace("12-03T23:59:59", "12-04T00:09:59"),
            line("00:00:00.0").replace("12-03T00:00:00", "12-04T00:10:01"),
        ]
        .concat();
        assert_eq!(seconds_in_log(log.as_bytes()), 3.0);
    }

    #[test]
    fn logs_of_play_are_summed_and_the_file_wins() {
        let dir = tempfile::tempdir().unwrap();
        let two = "2026-12-03T10:00:00Z  INFO stats: frame fps=1\n2026-12-03T10:00:20Z  INFO stats: frame fps=1\n";
        for name in ["play-a.log", "play-b.log", "warm-c.log"] {
            std::fs::write(dir.path().join(name), two).unwrap();
        }
        assert_eq!(seconds_in_logs(dir.path()), 40);
        let file = dir.path().join(FILE);
        assert_eq!(read(&file), None);
        write(&file, 125);
        assert_eq!(read(&file), Some(125));
        assert!(std::fs::read_to_string(&file).unwrap().starts_with("# "));
        // A number alone, as earlier files hold, or typed under the note.
        for text in ["96523\n", "# note\n\n 96523 \n"] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(read(&file), Some(96523));
        }
    }
}
