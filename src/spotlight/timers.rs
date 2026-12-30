use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use super::eval::{
    civil_from_days, format_clock_12_and_24, local_tz_offset_mins, parse_clock_or_named,
    parse_duration_seconds, parse_named_date, weekday_from_days,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimedKind {
    Timer {
        duration_secs: u64,
        end_epoch_secs: u64,
        paused_rem_secs: Option<u64>,
    },
    Alarm {
        target_epoch_secs: u64,
        hour: u32,
        minute: u32,
    },
    Reminder {
        due_epoch_secs: u64,
    },
    Stopwatch {
        started_epoch_ms: u64,
        acc_ms: u64,
        running: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryState {
    Active,
    Paused,
    Fired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimedEntry {
    pub id: u64,
    pub kind: TimedKind,
    pub label: String,
    pub state: EntryState,
    pub fired_epoch_secs: Option<u64>,
    pub notified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CreateTimedSpec {
    Timer {
        duration_secs: u64,
        label: String,
    },
    Alarm {
        target_epoch_secs: u64,
        hour: u32,
        minute: u32,
        label: String,
    },
    Reminder {
        due_epoch_secs: u64,
        label: String,
    },
    Stopwatch {
        label: String,
    },
}

pub struct SpotlightTimerStore {
    path: Option<PathBuf>,
    next_id: u64,
    entries: Vec<TimedEntry>,
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn store_path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Velum")
        .join("spotlight_timers.txt")
}

fn escape_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

impl SpotlightTimerStore {
    pub fn in_memory() -> Self {
        Self {
            path: None,
            next_id: 1,
            entries: Vec::new(),
        }
    }

    pub fn load_default() -> Self {
        Self::load_from(store_path())
    }

    pub fn load_from(path: PathBuf) -> Self {
        let mut store = Self {
            path: Some(path),
            next_id: 1,
            entries: Vec::new(),
        };
        if let Some(ref p) = store.path {
            if let Ok(raw) = std::fs::read_to_string(p) {
                store.parse_body(&raw);
            }
        }
        store
    }

    fn parse_body(&mut self, raw: &str) {
        self.entries.clear();
        let mut max_id = 0u64;
        for line in raw.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(val) = line.strip_prefix("next_id=") {
                if let Ok(id) = val.parse::<u64>() {
                    self.next_id = id.max(1);
                }
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() < 7 {
                continue;
            }
            let Ok(id) = parts[0].parse::<u64>() else { continue };
            let state = match parts[2] {
                "active" => EntryState::Active,
                "paused" => EntryState::Paused,
                "fired" => EntryState::Fired,
                _ => continue,
            };
            let notified = parts[3] == "1";
            let fired_epoch_secs = parts[4].parse::<u64>().ok().filter(|_| parts[4] != "-");
            let label = unescape_field(parts[5]);
            let kind = match parts[1] {
                "timer" if parts.len() >= 9 => {
                    let Ok(duration_secs) = parts[6].parse::<u64>() else { continue };
                    let Ok(end_epoch_secs) = parts[7].parse::<u64>() else { continue };
                    let paused_rem_secs = if parts[8] == "-" {
                        None
                    } else {
                        parts[8].parse::<u64>().ok()
                    };
                    TimedKind::Timer {
                        duration_secs,
                        end_epoch_secs,
                        paused_rem_secs,
                    }
                }
                "alarm" if parts.len() >= 9 => {
                    let Ok(target_epoch_secs) = parts[6].parse::<u64>() else { continue };
                    let Ok(hour) = parts[7].parse::<u32>() else { continue };
                    let Ok(minute) = parts[8].parse::<u32>() else { continue };
                    if hour > 23 || minute > 59 {
                        continue;
                    }
                    TimedKind::Alarm {
                        target_epoch_secs,
                        hour,
                        minute,
                    }
                }
                "reminder" => {
                    let Ok(due_epoch_secs) = parts[6].parse::<u64>() else { continue };
                    TimedKind::Reminder { due_epoch_secs }
                }
                "stopwatch" if parts.len() >= 9 => {
                    let Ok(started_epoch_ms) = parts[6].parse::<u64>() else { continue };
                    let Ok(acc_ms) = parts[7].parse::<u64>() else { continue };
                    let running = parts[8] == "1";
                    TimedKind::Stopwatch {
                        started_epoch_ms,
                        acc_ms,
                        running,
                    }
                }
                _ => continue,
            };
            max_id = max_id.max(id);
            self.entries.push(TimedEntry {
                id,
                kind,
                label,
                state,
                fired_epoch_secs,
                notified,
            });
        }
        if self.next_id <= max_id {
            self.next_id = max_id + 1;
        }
    }

    fn serialize_body(&self) -> String {
        use std::fmt::Write;
        let mut out = String::new();
        let _ = writeln!(out, "next_id={}", self.next_id);
        for e in &self.entries {
            let st = match e.state {
                EntryState::Active => "active",
                EntryState::Paused => "paused",
                EntryState::Fired => "fired",
            };
            let notif = u8::from(e.notified);
            let fired_s = e
                .fired_epoch_secs
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string());
            let lbl = escape_field(&e.label);
            match &e.kind {
                TimedKind::Timer {
                    duration_secs,
                    end_epoch_secs,
                    paused_rem_secs,
                } => {
                    let ps = paused_rem_secs
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "-".to_string());
                    let _ = writeln!(
                        out,
                        "{}\ttimer\t{st}\t{notif}\t{fired_s}\t{lbl}\t{duration_secs}\t{end_epoch_secs}\t{ps}",
                        e.id
                    );
                }
                TimedKind::Alarm {
                    target_epoch_secs,
                    hour,
                    minute,
                } => {
                    let _ = writeln!(
                        out,
                        "{}\talarm\t{st}\t{notif}\t{fired_s}\t{lbl}\t{target_epoch_secs}\t{hour}\t{minute}",
                        e.id
                    );
                }
                TimedKind::Reminder { due_epoch_secs } => {
                    let _ = writeln!(
                        out,
                        "{}\treminder\t{st}\t{notif}\t{fired_s}\t{lbl}\t{due_epoch_secs}",
                        e.id
                    );
                }
                TimedKind::Stopwatch {
                    started_epoch_ms,
                    acc_ms,
                    running,
                } => {
                    let _ = writeln!(
                        out,
                        "{}\tstopwatch\t{st}\t{notif}\t{fired_s}\t{lbl}\t{started_epoch_ms}\t{acc_ms}\t{}",
                        e.id,
                        u8::from(*running)
                    );
                }
            }
        }
        out
    }

    pub fn save(&self) {
        use std::io::Write;
        static TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let Some(ref p) = self.path else {
            return;
        };
        if let Some(parent) = p.parent() {
            if std::fs::create_dir_all(parent).is_err() {
                return;
            }
        }
        let body = self.serialize_body();
        let seq = TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = p.with_extension(format!("tmp.{}.{}", std::process::id(), seq));
        let Ok(mut f) = std::fs::File::create(&tmp) else {
            return;
        };
        if f.write_all(body.as_bytes()).is_ok() && f.sync_all().is_ok() {
            drop(f);
            if std::fs::rename(&tmp, p).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        } else {
            drop(f);
            let _ = std::fs::remove_file(&tmp);
        }
    }

    pub fn entries(&self) -> &[TimedEntry] {
        &self.entries
    }

    pub fn has_any(&self) -> bool {
        !self.entries.is_empty()
    }

    pub fn create(&mut self, spec: CreateTimedSpec, now_ms: u64) -> u64 {
        let now_secs = now_ms / 1000;
        let id = self.next_id;
        self.next_id += 1;
        let entry = match spec {
            CreateTimedSpec::Timer { duration_secs, label } => TimedEntry {
                id,
                kind: TimedKind::Timer {
                    duration_secs,
                    end_epoch_secs: now_secs.saturating_add(duration_secs),
                    paused_rem_secs: None,
                },
                label,
                state: EntryState::Active,
                fired_epoch_secs: None,
                notified: false,
            },
            CreateTimedSpec::Alarm {
                target_epoch_secs,
                hour,
                minute,
                label,
            } => TimedEntry {
                id,
                kind: TimedKind::Alarm {
                    target_epoch_secs,
                    hour,
                    minute,
                },
                label,
                state: EntryState::Active,
                fired_epoch_secs: None,
                notified: false,
            },
            CreateTimedSpec::Reminder { due_epoch_secs, label } => TimedEntry {
                id,
                kind: TimedKind::Reminder { due_epoch_secs },
                label,
                state: EntryState::Active,
                fired_epoch_secs: None,
                notified: false,
            },
            CreateTimedSpec::Stopwatch { label } => TimedEntry {
                id,
                kind: TimedKind::Stopwatch {
                    started_epoch_ms: now_ms,
                    acc_ms: 0,
                    running: true,
                },
                label,
                state: EntryState::Active,
                fired_epoch_secs: None,
                notified: false,
            },
        };
        self.entries.insert(0, entry);
        self.save();
        id
    }

    pub fn tick_at(&mut self, now_ms: u64) -> Vec<(u64, String, String)> {
        let now_secs = now_ms / 1000;
        let mut notifications = Vec::new();
        let mut changed = false;

        for e in &mut self.entries {
            if e.state == EntryState::Active {
                let due = match &e.kind {
                    TimedKind::Timer {
                        end_epoch_secs,
                        paused_rem_secs: None,
                        ..
                    } if now_secs >= *end_epoch_secs => Some(*end_epoch_secs),
                    TimedKind::Alarm { target_epoch_secs, .. } if now_secs >= *target_epoch_secs => {
                        Some(*target_epoch_secs)
                    }
                    TimedKind::Reminder { due_epoch_secs } if now_secs >= *due_epoch_secs => {
                        Some(*due_epoch_secs)
                    }
                    _ => None,
                };
                if let Some(ts) = due {
                    e.state = EntryState::Fired;
                    e.fired_epoch_secs = Some(ts);
                    changed = true;
                }
            }
            if e.state == EntryState::Fired && !e.notified {
                e.notified = true;
                changed = true;
                let (title, body) = match &e.kind {
                    TimedKind::Timer { duration_secs, .. } => (
                        format!("Timer finished · {}", e.label),
                        format!("{} countdown complete", format_hms(*duration_secs)),
                    ),
                    TimedKind::Alarm { hour, minute, .. } => {
                        let (t12, _) = format_clock_12_and_24((*hour * 60 + *minute) as i32);
                        (format!("Alarm · {t12}"), e.label.clone())
                    }
                    TimedKind::Reminder { .. } => ("Reminder due".to_string(), e.label.clone()),
                    TimedKind::Stopwatch { .. } => ("Stopwatch".to_string(), e.label.clone()),
                };
                notifications.push((e.id, title, body));
            }
        }

        if changed {
            self.save();
        }
        notifications
    }

    pub fn toggle_pause_at(&mut self, id: u64, now_ms: u64) -> bool {
        let now_secs = now_ms / 1000;
        let Some(e) = self.entries.iter_mut().find(|e| e.id == id) else {
            return false;
        };
        let handled = match (&mut e.kind, e.state) {
            (
                TimedKind::Timer {
                    end_epoch_secs,
                    paused_rem_secs,
                    ..
                },
                EntryState::Active,
            ) => {
                let rem = end_epoch_secs.saturating_sub(now_secs);
                *paused_rem_secs = Some(rem);
                e.state = EntryState::Paused;
                true
            }
            (
                TimedKind::Timer {
                    end_epoch_secs,
                    paused_rem_secs,
                    ..
                },
                EntryState::Paused,
            ) => {
                let rem = paused_rem_secs.take().unwrap_or(0);
                *end_epoch_secs = now_secs.saturating_add(rem);
                e.state = EntryState::Active;
                true
            }
            (
                TimedKind::Stopwatch {
                    started_epoch_ms,
                    acc_ms,
                    running,
                },
                EntryState::Active,
            ) if *running => {
                *acc_ms = acc_ms.saturating_add(now_ms.saturating_sub(*started_epoch_ms));
                *running = false;
                e.state = EntryState::Paused;
                true
            }
            (
                TimedKind::Stopwatch {
                    started_epoch_ms,
                    running,
                    ..
                },
                EntryState::Paused,
            ) if !*running => {
                *started_epoch_ms = now_ms;
                *running = true;
                e.state = EntryState::Active;
                true
            }
            _ => false,
        };
        if handled {
            self.save();
        }
        handled
    }

    pub fn restart_at(&mut self, id: u64, now_ms: u64) {
        let now_secs = now_ms / 1000;
        let Some(e) = self.entries.iter_mut().find(|e| e.id == id) else {
            return;
        };
        match &mut e.kind {
            TimedKind::Timer {
                duration_secs,
                end_epoch_secs,
                paused_rem_secs,
            } => {
                *end_epoch_secs = now_secs.saturating_add(*duration_secs);
                *paused_rem_secs = None;
                e.state = EntryState::Active;
                e.fired_epoch_secs = None;
                e.notified = false;
            }
            TimedKind::Stopwatch {
                started_epoch_ms,
                acc_ms,
                running,
            } => {
                *acc_ms = 0;
                *started_epoch_ms = now_ms;
                *running = true;
                e.state = EntryState::Active;
            }
            _ => return,
        }
        self.save();
    }

    pub fn add_seconds_at(&mut self, id: u64, extra_secs: u64, now_ms: u64) {
        let now_secs = now_ms / 1000;
        let Some(e) = self.entries.iter_mut().find(|e| e.id == id) else {
            return;
        };
        match &mut e.kind {
            TimedKind::Timer {
                duration_secs,
                end_epoch_secs,
                paused_rem_secs,
            } => {
                if e.state == EntryState::Fired {
                    *duration_secs = extra_secs;
                    *end_epoch_secs = now_secs.saturating_add(extra_secs);
                    *paused_rem_secs = None;
                    e.state = EntryState::Active;
                    e.fired_epoch_secs = None;
                    e.notified = false;
                } else if let Some(rem) = paused_rem_secs.as_mut() {
                    *rem = rem.saturating_add(extra_secs);
                    *duration_secs = duration_secs.saturating_add(extra_secs);
                } else {
                    *end_epoch_secs = end_epoch_secs.saturating_add(extra_secs);
                    *duration_secs = duration_secs.saturating_add(extra_secs);
                }
            }
            TimedKind::Alarm { target_epoch_secs, .. } => {
                let base = if e.state == EntryState::Fired { now_secs } else { *target_epoch_secs };
                *target_epoch_secs = base.saturating_add(extra_secs);
                e.state = EntryState::Active;
                e.fired_epoch_secs = None;
                e.notified = false;
            }
            TimedKind::Reminder { due_epoch_secs } => {
                let base = if e.state == EntryState::Fired { now_secs } else { *due_epoch_secs };
                *due_epoch_secs = base.saturating_add(extra_secs);
                e.state = EntryState::Active;
                e.fired_epoch_secs = None;
                e.notified = false;
            }
            TimedKind::Stopwatch { .. } => return,
        }
        self.save();
    }

    pub fn remove(&mut self, id: u64) {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        if self.entries.len() != before {
            self.save();
        }
    }

    pub fn next_event_wakeup_ms(&self, now_ms: u64, is_visible: bool) -> Option<u32> {
        let now_secs = now_ms / 1000;
        let mut best: Option<u32> = None;
        let mut consider = |ms: u32| {
            let ms = ms.max(16);
            best = Some(match best {
                Some(cur) => cur.min(ms),
                None => ms,
            });
        };

        let mut has_visible_countdown = false;
        let mut has_running_stopwatch = false;
        let bg_cap_ms: u64 = if is_visible { 30_000 } else { 3_600_000 };

        for e in &self.entries {
            if e.state != EntryState::Active {
                continue;
            }
            match &e.kind {
                TimedKind::Timer {
                    end_epoch_secs,
                    paused_rem_secs: None,
                    ..
                } => {
                    has_visible_countdown = true;
                    let rem_ms = end_epoch_secs.saturating_mul(1000).saturating_sub(now_ms);
                    consider((rem_ms.min(bg_cap_ms)) as u32);
                }
                TimedKind::Alarm { target_epoch_secs, .. } => {
                    has_visible_countdown = true;
                    let rem_ms = target_epoch_secs.saturating_mul(1000).saturating_sub(now_ms);
                    consider((rem_ms.min(bg_cap_ms)) as u32);
                }
                TimedKind::Reminder { due_epoch_secs } => {
                    let rem_secs = due_epoch_secs.saturating_sub(now_secs);
                    if rem_secs < 86_400 {
                        has_visible_countdown = true;
                    }
                    let rem_ms = due_epoch_secs.saturating_mul(1000).saturating_sub(now_ms);
                    consider((rem_ms.min(bg_cap_ms)) as u32);
                }
                TimedKind::Stopwatch { running: true, .. } => {
                    has_running_stopwatch = true;
                }
                _ => {}
            }
        }

        if is_visible {
            if has_running_stopwatch {
                consider(100);
            } else if has_visible_countdown {
                let to_next_sec = (1000 - (now_ms % 1000)) as u32;
                consider(to_next_sec.max(50));
            }
        }

        best
    }
}

pub fn format_hms(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub fn format_stopwatch_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let tenths = (ms % 1000) / 100;
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{tenths}")
    } else {
        format!("{m:02}:{s:02}.{tenths}")
    }
}

pub fn format_relative_short(secs: u64) -> String {
    if secs < 60 {
        return format!("{secs} sec");
    }
    let mins = (secs + 59) / 60;
    if mins < 60 {
        return format!("{mins} min");
    }
    let days = secs / 86_400;
    let hrs = (secs % 86_400) / 3600;
    let rem_m = (secs % 3600) / 60;
    if days > 0 {
        if hrs > 0 {
            format!("{days} d {hrs} hr")
        } else {
            format!("{days} d")
        }
    } else if rem_m > 0 {
        format!("{hrs} hr {rem_m} min")
    } else {
        format!("{hrs} hr")
    }
}

pub fn format_local_datetime(epoch_secs: u64, now_secs: u64) -> String {
    const MONTHS: &[&str] = &["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    const WDAYS: &[&str] = &["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let off = local_tz_offset_mins(epoch_secs) as i64;
    let target_local = epoch_secs as i64 + off * 60;
    let target_days = target_local.div_euclid(86_400);
    let now_local = now_secs as i64 + (local_tz_offset_mins(now_secs) as i64) * 60;
    let today_days = now_local.div_euclid(86_400);
    let mins_in_day = (target_local.rem_euclid(86_400) / 60) as i32;
    let (t12, _) = format_clock_12_and_24(mins_in_day);
    if target_days == today_days {
        format!("Today {t12}")
    } else if target_days == today_days + 1 {
        format!("Tomorrow {t12}")
    } else {
        let (_, m, d) = civil_from_days(target_days);
        let wd = WDAYS[weekday_from_days(target_days)];
        let mon = MONTHS[(m.saturating_sub(1) as usize).min(11)];
        format!("{wd} {mon} {d} · {t12}")
    }
}

pub fn format_entry_display(entry: &TimedEntry, now_ms: u64) -> (String, String, &'static str, bool) {
    let now_secs = now_ms / 1000;
    match &entry.kind {
        TimedKind::Timer {
            duration_secs,
            end_epoch_secs,
            paused_rem_secs,
        } => {
            if entry.state == EntryState::Fired {
                let ago = now_secs.saturating_sub(entry.fired_epoch_secs.unwrap_or(now_secs));
                let ago_s = if ago < 5 { "just now".to_string() } else { format!("{} ago", format_relative_short(ago)) };
                (
                    format!("Done · {}", entry.label),
                    format!("Timer ({}) finished {ago_s} · Enter to dismiss", format_hms(*duration_secs)),
                    "Timer",
                    true,
                )
            } else if entry.state == EntryState::Paused {
                let rem = paused_rem_secs.unwrap_or(0);
                (
                    format!("{} · {} (Paused)", format_hms(rem), entry.label),
                    "Timer paused · Enter to resume · Ctrl+K restart / remove".to_string(),
                    "Timer",
                    false,
                )
            } else {
                let rem = end_epoch_secs.saturating_sub(now_secs);
                let ends_at = format_local_datetime(*end_epoch_secs, now_secs);
                (
                    format!("{} · {}", format_hms(rem), entry.label),
                    format!("Timer · Ends {ends_at} · Enter to pause · Ctrl+K actions"),
                    "Timer",
                    false,
                )
            }
        }
        TimedKind::Alarm {
            target_epoch_secs,
            hour,
            minute,
        } => {
            let (t12, _) = format_clock_12_and_24((*hour * 60 + *minute) as i32);
            if entry.state == EntryState::Fired {
                let ago = now_secs.saturating_sub(entry.fired_epoch_secs.unwrap_or(now_secs));
                let ago_s = if ago < 5 { "just now".to_string() } else { format!("{} ago", format_relative_short(ago)) };
                (
                    format!("Alarm · {t12} · {}", entry.label),
                    format!("Rang {ago_s} · Enter to dismiss · Ctrl+K snooze"),
                    "Alarm",
                    true,
                )
            } else {
                let rem = target_epoch_secs.saturating_sub(now_secs);
                let when = format_local_datetime(*target_epoch_secs, now_secs);
                (
                    format!("{t12} · {}", entry.label),
                    format!("In {} · {when} · Enter to dismiss", format_relative_short(rem)),
                    "Alarm",
                    false,
                )
            }
        }
        TimedKind::Reminder { due_epoch_secs } => {
            if entry.state == EntryState::Fired {
                let ago = now_secs.saturating_sub(entry.fired_epoch_secs.unwrap_or(now_secs));
                let ago_s = if ago < 5 { "just now".to_string() } else { format!("{} ago", format_relative_short(ago)) };
                (
                    format!("Due · {}", entry.label),
                    format!("Reminder due {ago_s} · Enter to complete · Ctrl+K snooze"),
                    "Reminder",
                    true,
                )
            } else {
                let rem = due_epoch_secs.saturating_sub(now_secs);
                let when = format_local_datetime(*due_epoch_secs, now_secs);
                (
                    entry.label.clone(),
                    format!("{when} · in {} · Enter to complete", format_relative_short(rem)),
                    "Reminder",
                    false,
                )
            }
        }
        TimedKind::Stopwatch {
            started_epoch_ms,
            acc_ms,
            running,
        } => {
            let elapsed = if *running {
                acc_ms.saturating_add(now_ms.saturating_sub(*started_epoch_ms))
            } else {
                *acc_ms
            };
            let clock = format_stopwatch_ms(elapsed);
            if *running {
                (
                    format!("{clock} · {}", entry.label),
                    "Stopwatch running · Enter to pause · Ctrl+K reset / remove".to_string(),
                    "Stopwatch",
                    false,
                )
            } else {
                (
                    format!("{clock} · {} (Paused)", entry.label),
                    "Stopwatch paused · Enter to resume · Ctrl+K reset / remove".to_string(),
                    "Stopwatch",
                    false,
                )
            }
        }
    }
}

pub fn format_chip_text(entry: &TimedEntry, now_ms: u64) -> String {
    let now_secs = now_ms / 1000;
    match &entry.kind {
        TimedKind::Timer { end_epoch_secs, paused_rem_secs, .. } => {
            if entry.state == EntryState::Fired {
                format!("{} Done!", truncate_label(&entry.label, 10))
            } else {
                let rem = paused_rem_secs.unwrap_or_else(|| end_epoch_secs.saturating_sub(now_secs));
                let short = truncate_label(&entry.label, 10);
                if short == "Timer" || short.starts_with("Timer ") {
                    format_hms(rem)
                } else {
                    format!("{short} {}", format_hms(rem))
                }
            }
        }
        TimedKind::Alarm { hour, minute, .. } => {
            let (t12, _) = format_clock_12_and_24((*hour * 60 + *minute) as i32);
            if entry.state == EntryState::Fired {
                format!("Alarm {t12}!")
            } else {
                format!("Alarm {t12}")
            }
        }
        TimedKind::Reminder { .. } => {
            format!("Due: {}", truncate_label(&entry.label, 14))
        }
        TimedKind::Stopwatch { started_epoch_ms, acc_ms, running } => {
            let elapsed = if *running {
                acc_ms.saturating_add(now_ms.saturating_sub(*started_epoch_ms))
            } else {
                *acc_ms
            };
            format_hms(elapsed / 1000)
        }
    }
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.trim().chars();
    match chars.next() {
        Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn clean_label(raw: &str, fallback: String) -> String {
    let mut s = raw.trim();
    loop {
        let low = s.to_ascii_lowercase();
        if let Some(r) = low.strip_prefix("for ") {
            s = s[4..].trim_start();
            let _ = r;
        } else if let Some(r) = low.strip_prefix("to ") {
            s = s[3..].trim_start();
            let _ = r;
        } else if let Some(r) = low.strip_prefix("about ") {
            s = s[6..].trim_start();
            let _ = r;
        } else if s.starts_with('-') || s.starts_with(':') {
            s = s[1..].trim_start();
        } else {
            break;
        }
    }
    if s.is_empty() {
        fallback
    } else {
        capitalize_first(s)
    }
}

fn parse_colon_duration_secs(tok: &str) -> Option<u64> {
    let parts: Vec<&str> = tok.split(':').collect();
    match parts.as_slice() {
        [m_s, s_s] => {
            if s_s.len() != 2 {
                return None;
            }
            let m: u64 = m_s.parse().ok()?;
            let s: u64 = s_s.parse().ok()?;
            if s >= 60 {
                return None;
            }
            let total = m * 60 + s;
            (total > 0).then_some(total)
        }
        [h_s, m_s, s_s] => {
            if m_s.len() != 2 || s_s.len() != 2 {
                return None;
            }
            let h: u64 = h_s.parse().ok()?;
            let m: u64 = m_s.parse().ok()?;
            let s: u64 = s_s.parse().ok()?;
            if m >= 60 || s >= 60 {
                return None;
            }
            let total = h * 3600 + m * 60 + s;
            (total > 0).then_some(total)
        }
        _ => None,
    }
}

fn next_local_clock_epoch(hh: u32, mm: u32, now_secs: u64) -> u64 {
    let off = local_tz_offset_mins(now_secs) as i64;
    let now_local = now_secs as i64 + off * 60;
    let today_days = now_local.div_euclid(86_400);
    let wanted_secs = (hh as i64) * 3600 + (mm as i64) * 60;
    let mut target_utc = today_days * 86_400 + wanted_secs - off * 60;
    if target_utc <= now_secs as i64 {
        let tom_off = local_tz_offset_mins((now_secs + 86_400).max(0)) as i64;
        target_utc = (today_days + 1) * 86_400 + wanted_secs - tom_off * 60;
    }
    target_utc.max(0) as u64
}

fn parse_weekday_name(tok: &str) -> Option<usize> {
    match tok {
        "sun" | "sunday" => Some(0),
        "mon" | "monday" => Some(1),
        "tue" | "tues" | "tuesday" => Some(2),
        "wed" | "wednesday" => Some(3),
        "thu" | "thur" | "thurs" | "thursday" => Some(4),
        "fri" | "friday" => Some(5),
        "sat" | "saturday" => Some(6),
        _ => None,
    }
}

fn parse_duration_prefix_tokens(toks: &[&str]) -> Option<(u64, usize)> {
    if toks.is_empty() {
        return None;
    }
    if let Some(secs) = parse_colon_duration_secs(toks[0]) {
        return Some((secs, 1));
    }
    let max_take = toks.len().min(6);
    for take in (1..=max_take).rev() {
        let slice_str = toks[..take].join(" ");
        if let Some(secs) = parse_duration_seconds(&slice_str) {
            let rounded = secs.round() as u64;
            if rounded > 0 && rounded <= 31_536_000 {
                return Some((rounded, take));
            }
        }
    }
    None
}

fn parse_timer_query(raw: &str) -> Option<CreateTimedSpec> {
    let trimmed = raw.trim();
    let low = trimmed.to_ascii_lowercase();
    let rest = [
        "set a timer for ",
        "set timer for ",
        "set timer ",
        "start a timer for ",
        "start timer for ",
        "start timer ",
        "timer for ",
        "timer ",
        "countdown for ",
        "countdown ",
    ]
    .iter()
    .find_map(|p| low.strip_prefix(p).map(|_| trimmed[p.len()..].trim()));

    if let Some(body) = rest {
        if body.is_empty() {
            return None;
        }
        let body = if body.to_ascii_lowercase().starts_with("for ") {
            body[4..].trim_start()
        } else {
            body
        };
        let toks: Vec<&str> = body.split_whitespace().collect();
        if let Some((dur, used)) = parse_duration_prefix_tokens(&toks) {
            let label_raw = toks[used..].join(" ");
            let label = clean_label(&label_raw, format!("Timer {}", format_relative_short(dur)));
            return Some(CreateTimedSpec::Timer {
                duration_secs: dur,
                label,
            });
        }
        for i in 1..toks.len() {
            let tail = toks[i..].join(" ");
            if let Some(secs) = parse_duration_seconds(&tail) {
                let dur = secs.round() as u64;
                if dur > 0 {
                    let label = clean_label(&toks[..i].join(" "), format!("Timer {}", format_relative_short(dur)));
                    return Some(CreateTimedSpec::Timer {
                        duration_secs: dur,
                        label,
                    });
                }
            }
        }
        return None;
    }

    let toks: Vec<&str> = trimmed.split_whitespace().collect();
    for i in 1..toks.len() {
        let tl = toks[i].to_ascii_lowercase();
        if tl == "timer" || tl == "countdown" {
            let dur_str = toks[..i].join(" ");
            let dur = parse_colon_duration_secs(&dur_str).or_else(|| {
                parse_duration_seconds(&dur_str).map(|s| s.round() as u64).filter(|&d| d > 0)
            })?;
            let label = clean_label(&toks[i + 1..].join(" "), format!("Timer {}", format_relative_short(dur)));
            return Some(CreateTimedSpec::Timer {
                duration_secs: dur,
                label,
            });
        }
    }
    None
}

fn parse_alarm_query(raw: &str, now_secs: u64) -> Option<CreateTimedSpec> {
    let trimmed = raw.trim();
    let low = trimmed.to_ascii_lowercase();
    let rest = [
        "set an alarm for ",
        "set alarm for ",
        "set alarm at ",
        "set alarm ",
        "alarm for ",
        "alarm at ",
        "alarm ",
        "wake me up at ",
        "wake me at ",
    ]
    .iter()
    .find_map(|p| low.strip_prefix(p).map(|_| trimmed[p.len()..].trim()))?;

    if rest.is_empty() {
        return None;
    }
    let toks: Vec<&str> = rest.split_whitespace().collect();
    let (hh, mm, used) = if toks.len() >= 2 {
        if let Some(hm) = parse_clock_or_named(&format!("{} {}", toks[0], toks[1])) {
            (hm.0, hm.1, 2)
        } else if let Some(hm) = parse_clock_or_named(toks[0]) {
            (hm.0, hm.1, 1)
        } else {
            return None;
        }
    } else if let Some(hm) = parse_clock_or_named(toks[0]) {
        (hm.0, hm.1, 1)
    } else {
        return None;
    };

    let target = next_local_clock_epoch(hh, mm, now_secs);
    let (t12, _) = format_clock_12_and_24((hh * 60 + mm) as i32);
    let label = clean_label(&toks[used..].join(" "), format!("Alarm {t12}"));
    Some(CreateTimedSpec::Alarm {
        target_epoch_secs: target,
        hour: hh,
        minute: mm,
        label,
    })
}

fn parse_stopwatch_query(raw: &str) -> Option<CreateTimedSpec> {
    let trimmed = raw.trim();
    let low = trimmed.to_ascii_lowercase();
    if matches!(
        low.as_str(),
        "stopwatch" | "sw" | "start stopwatch" | "new stopwatch"
    ) {
        return Some(CreateTimedSpec::Stopwatch {
            label: "Stopwatch".to_string(),
        });
    }
    for p in ["start stopwatch ", "new stopwatch ", "stopwatch "] {
        if low.starts_with(p) {
            let lbl = clean_label(&trimmed[p.len()..], "Stopwatch".to_string());
            return Some(CreateTimedSpec::Stopwatch { label: lbl });
        }
    }
    None
}

fn parse_clock_tokens(toks: &[&str]) -> Option<(u32, u32, usize)> {
    if toks.is_empty() {
        return None;
    }
    let first_low = toks[0].to_ascii_lowercase();
    if (first_low == "at" || first_low == "@") && toks.len() >= 2 {
        if toks.len() >= 3 {
            if let Some(hm) = parse_clock_or_named(&format!("{} {}", toks[1], toks[2])) {
                return Some((hm.0, hm.1, 3));
            }
        }
        if let Some(hm) = parse_clock_or_named(toks[1]) {
            return Some((hm.0, hm.1, 2));
        }
        return None;
    }
    if toks.len() >= 2 {
        if let Some(hm) = parse_clock_or_named(&format!("{} {}", toks[0], toks[1])) {
            return Some((hm.0, hm.1, 2));
        }
    }
    parse_clock_or_named(toks[0]).map(|hm| (hm.0, hm.1, 1))
}

fn parse_time_clause(toks: &[&str], now_secs: u64) -> Option<(u64, usize)> {
    if toks.is_empty() {
        return None;
    }
    let off = local_tz_offset_mins(now_secs) as i64;
    let now_local = now_secs as i64 + off * 60;
    let today_days = now_local.div_euclid(86_400);
    let (cur_year, _, _) = civil_from_days(today_days);
    let today_wd = weekday_from_days(today_days);

    let first = toks[0].to_ascii_lowercase();

    if first == "in" && toks.len() >= 2 {
        if let Some((dur, used)) = parse_duration_prefix_tokens(&toks[1..]) {
            return Some((now_secs.saturating_add(dur), 1 + used));
        }
    }

    if first == "tonight" {
        let mut target_day = today_days;
        let (hh, mm, extra) = parse_clock_tokens(&toks[1..]).unwrap_or((20, 0, 0));
        let mut utc = target_day * 86_400 + (hh as i64) * 3600 + (mm as i64) * 60 - off * 60;
        if utc <= now_secs as i64 {
            target_day += 1;
            utc = target_day * 86_400 + (hh as i64) * 3600 + (mm as i64) * 60 - off * 60;
        }
        return Some((utc.max(0) as u64, 1 + extra));
    }

    if first == "today" || first == "tomorrow" || first == "tmr" || first == "tmrw" {
        let is_tom = first != "today";
        let target_day = if is_tom { today_days + 1 } else { today_days };
        let (hh, mm, extra) = parse_clock_tokens(&toks[1..]).unwrap_or_else(|| {
            if !is_tom {
                let cur_secs_day = now_local.rem_euclid(86_400);
                let next_h = ((cur_secs_day / 3600) + 1).min(23) as u32;
                (next_h, 0, 0)
            } else {
                (9, 0, 0)
            }
        });
        let target_off = local_tz_offset_mins((now_secs + if is_tom { 86_400 } else { 0 }) as u64) as i64;
        let mut utc = target_day * 86_400 + (hh as i64) * 3600 + (mm as i64) * 60 - target_off * 60;
        if !is_tom && utc <= now_secs as i64 {
            utc = (today_days + 1) * 86_400 + (hh as i64) * 3600 + (mm as i64) * 60 - target_off * 60;
        }
        return Some((utc.max(0) as u64, 1 + extra));
    }

    let (wd_opt, wd_used, force_next) = if let Some(wd) = parse_weekday_name(&first) {
        (Some(wd), 1, false)
    } else if toks.len() >= 2 && (first == "this" || first == "next" || first == "on") {
        let second = toks[1].to_ascii_lowercase();
        (parse_weekday_name(&second), 2, first == "next")
    } else {
        (None, 0, false)
    };

    if let Some(target_wd) = wd_opt {
        let (hh, mm, clock_used) = parse_clock_tokens(&toks[wd_used..]).unwrap_or((9, 0, 0));
        let mut delta = (target_wd as i64 - today_wd as i64).rem_euclid(7);
        if delta == 0 {
            let today_candidate = today_days * 86_400 + (hh as i64) * 3600 + (mm as i64) * 60 - off * 60;
            if force_next || today_candidate <= now_secs as i64 {
                delta = 7;
            }
        } else if force_next && delta < 7 {
            let _ = force_next;
        }
        let target_day = today_days + delta;
        let target_utc = target_day * 86_400 + (hh as i64) * 3600 + (mm as i64) * 60 - off * 60;
        return Some((target_utc.max(0) as u64, wd_used + clock_used));
    }

    if let Some((hh, mm, clock_used)) = parse_clock_tokens(toks) {
        return Some((next_local_clock_epoch(hh, mm, now_secs), clock_used));
    }

    let date_start = if first == "on" && toks.len() >= 2 { 1 } else { 0 };
    for date_take in (1..=3.min(toks.len() - date_start)).rev() {
        let expr = toks[date_start..date_start + date_take].join(" ").to_ascii_lowercase();
        if let Some(target_day) = parse_named_date(&expr, cur_year, today_days, false) {
            let after = date_start + date_take;
            let (hh, mm, clock_used) = parse_clock_tokens(&toks[after..]).unwrap_or((9, 0, 0));
            let mut target_utc = target_day * 86_400 + (hh as i64) * 3600 + (mm as i64) * 60 - off * 60;
            if target_day == today_days && target_utc <= now_secs as i64 {
                target_utc += 86_400;
            }
            return Some((target_utc.max(0) as u64, after + clock_used));
        }
    }

    None
}

fn parse_reminder_query(raw: &str, now_secs: u64) -> Option<CreateTimedSpec> {
    let trimmed = raw.trim();
    let low = trimmed.to_ascii_lowercase();
    let rest = [
        "remind me to ",
        "remind me ",
        "add reminder to ",
        "add a reminder to ",
        "add reminder ",
        "reminder to ",
        "reminder: ",
        "reminder ",
        "remind ",
    ]
    .iter()
    .find_map(|p| low.strip_prefix(p).map(|_| trimmed[p.len()..].trim()))?;

    if rest.is_empty() {
        return None;
    }

    let toks: Vec<&str> = rest.split_whitespace().collect();
    if toks.len() < 2 {
        return None;
    }

    if let Some((due_secs, used)) = parse_time_clause(&toks, now_secs) {
        if used < toks.len() {
            let label = clean_label(&toks[used..].join(" "), String::new());
            if !label.is_empty() {
                return Some(CreateTimedSpec::Reminder { due_epoch_secs: due_secs, label });
            }
        }
    }

    for i in 1..toks.len() {
        if let Some((due_secs, used)) = parse_time_clause(&toks[i..], now_secs) {
            if used == toks.len() - i {
                let mut task_toks = &toks[..i];
                if let Some(last) = task_toks.last() {
                    let ll = last.to_ascii_lowercase();
                    if ll == "on" || ll == "at" || ll == "by" {
                        task_toks = &task_toks[..task_toks.len() - 1];
                    }
                }
                let label = clean_label(&task_toks.join(" "), String::new());
                if !label.is_empty() {
                    return Some(CreateTimedSpec::Reminder { due_epoch_secs: due_secs, label });
                }
            }
        }
    }

    None
}

pub fn parse_timed_query(raw: &str, now_ms: u64) -> Option<CreateTimedSpec> {
    let now_secs = now_ms / 1000;
    parse_timer_query(raw)
        .or_else(|| parse_alarm_query(raw, now_secs))
        .or_else(|| parse_stopwatch_query(raw))
        .or_else(|| parse_reminder_query(raw, now_secs))
}

pub fn is_timer_related_query(raw: &str) -> bool {
    let low = raw.trim().to_ascii_lowercase();
    matches!(
        low.as_str(),
        "timer" | "timers" | "alarm" | "alarms" | "stopwatch" | "sw" | "reminder" | "reminders" | "remind"
    ) || low.starts_with("timer ")
        || low.starts_with("timers ")
        || low.starts_with("alarm ")
        || low.starts_with("alarms ")
        || low.starts_with("stopwatch ")
        || low.starts_with("remind ")
        || low.starts_with("reminder ")
        || low.starts_with("reminders ")
        || low.starts_with("set timer")
        || low.starts_with("set alarm")
        || low.starts_with("countdown ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timer_alarm_stopwatch_and_reminder_queries() {
        let fixed_ms = 1_766_966_400_000u64;

        assert_eq!(
            parse_timed_query("timer 25 min tea", fixed_ms),
            Some(CreateTimedSpec::Timer {
                duration_secs: 1500,
                label: "Tea".to_string(),
            })
        );
        assert_eq!(
            parse_timed_query("timer 1h 30m study", fixed_ms),
            Some(CreateTimedSpec::Timer {
                duration_secs: 5400,
                label: "Study".to_string(),
            })
        );
        assert_eq!(
            parse_timed_query("stopwatch", fixed_ms),
            Some(CreateTimedSpec::Stopwatch {
                label: "Stopwatch".to_string(),
            })
        );

        match parse_timed_query("alarm 7am", fixed_ms) {
            Some(CreateTimedSpec::Alarm { hour, minute, target_epoch_secs, .. }) => {
                assert_eq!((hour, minute), (7, 0));
                assert!(target_epoch_secs > fixed_ms / 1000);
            }
            other => panic!("unexpected alarm parse: {other:?}"),
        }

        match parse_timed_query("remind me friday to pay rent", fixed_ms) {
            Some(CreateTimedSpec::Reminder { due_epoch_secs, label }) => {
                assert_eq!(label, "Pay rent");
                assert!(due_epoch_secs > fixed_ms / 1000);
            }
            other => panic!("unexpected reminder parse: {other:?}"),
        }

        match parse_timed_query("remind me to call mom tomorrow at 5pm", fixed_ms) {
            Some(CreateTimedSpec::Reminder { due_epoch_secs, label }) => {
                assert_eq!(label, "Call mom");
                assert!(due_epoch_secs > fixed_ms / 1000);
            }
            other => panic!("unexpected trailing reminder parse: {other:?}"),
        }

        match parse_timed_query("remind me in 20 mins check oven", fixed_ms) {
            Some(CreateTimedSpec::Reminder { due_epoch_secs, label }) => {
                assert_eq!(due_epoch_secs, fixed_ms / 1000 + 1200);
                assert_eq!(label, "Check oven");
            }
            other => panic!("unexpected relative reminder parse: {other:?}"),
        }

        assert!(parse_timed_query("remind me pay rent", fixed_ms).is_none());
        assert!(parse_timed_query("deadstream.exe", fixed_ms).is_none());
        assert!(parse_timed_query("party", fixed_ms).is_none());
    }

    #[test]
    fn persists_and_ticks_across_reloads() {
        let dir = std::env::temp_dir().join(format!("velum_timer_test_{}", std::process::id()));
        let path = dir.join("timers.txt");
        let _ = std::fs::remove_dir_all(&dir);

        let start_ms = 1_766_966_400_000u64;
        {
            let mut store = SpotlightTimerStore::load_from(path.clone());
            let t_id = store.create(
                CreateTimedSpec::Timer {
                    duration_secs: 60,
                    label: "Tea".to_string(),
                },
                start_ms,
            );
            let _sw_id = store.create(
                CreateTimedSpec::Stopwatch {
                    label: "Focus".to_string(),
                },
                start_ms,
            );
            let _r_id = store.create(
                CreateTimedSpec::Reminder {
                    due_epoch_secs: start_ms / 1000 + 3600,
                    label: "Pay rent".to_string(),
                },
                start_ms,
            );
            assert!(t_id > 0);
        }

        let mut reloaded = SpotlightTimerStore::load_from(path.clone());
        assert_eq!(reloaded.entries().len(), 3);

        let none_yet = reloaded.tick_at(start_ms + 30_000);
        assert!(none_yet.is_empty());

        let fired = reloaded.tick_at(start_ms + 65_000);
        assert_eq!(fired.len(), 1);
        assert!(fired[0].1.contains("Tea"));

        let reloaded_again = SpotlightTimerStore::load_from(path);
        assert_eq!(reloaded_again.entries()[2].state, EntryState::Fired);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skips_invalid_alarm_time_on_load() {
        let dir = std::env::temp_dir().join(format!("velum_timer_bounds_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("timers.txt");
        let body = "V1\t2\n1\talarm\tactive\t1766966400\t1766966400\tBad\t1766966400\t25\t99\n";
        std::fs::write(&path, body).unwrap();
        let store = SpotlightTimerStore::load_from(path);
        assert!(store.entries().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
