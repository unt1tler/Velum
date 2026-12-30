use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvalKind {
    Conversion,
    Currency,
    Calculation,
    Color,
    DateTime,
    Utility,
    Password,
    ShellCommand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    Auto,
    Cmd,
    PowerShell,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellCommandSpec {
    pub shell: ShellKind,
    pub command: String,
    pub display: String,
    pub shell_label: &'static str,
}

#[derive(Clone, Debug)]
pub struct ColorSwatch {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub hex: String,
    pub rgb_str: String,
    pub hsl_str: String,
}

#[derive(Clone, Debug)]
pub struct EvalMatch {
    pub kind: EvalKind,
    pub title: String,
    pub subtitle: String,
    pub category: &'static str,
    pub copy_value: String,
    pub color: Option<ColorSwatch>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemCmdKind {
    OpenVelum,
    OpenTerminal,
    Settings,
    DisplaySettings,
    SoundSettings,
    NetworkSettings,
    BluetoothSettings,
    TaskManager,
    DeviceManager,
    ControlPanel,
    Screenshot,
    LockScreen,
    SleepPc,
    EmptyRecycleBin,
    OpenRecycleBin,
    OpenDownloads,
    OpenDesktop,
    OpenDocuments,
    ClearClipboard,
    ToggleWindowsTheme,
    CopyLocalIp,
    NewGuid,
    SnapLeft,
    SnapRight,
    SnapMaximize,
    SnapCenter,
    SnapMinimize,
    VolumeMute,
    MediaPlayPause,
    MediaNext,
    OpenPowerShell,
    FlushDns,
    PublicIp,
    EnvVars,
    HostsFile,
    RestartExplorer,
    QuitSpotlight,
}

#[derive(Clone, Copy, Debug)]
pub struct SystemCommandSpec {
    pub name: &'static str,
    pub subtitle: &'static str,
    pub keywords: &'static str,
    pub kind: SystemCmdKind,
}

pub const SYSTEM_COMMANDS: &[SystemCommandSpec] = &[
    SystemCommandSpec { name: "Open Velum File Explorer", subtitle: "Launch Velum window", keywords: "velum files explorer open", kind: SystemCmdKind::OpenVelum },
    SystemCommandSpec { name: "Windows Terminal", subtitle: "Launch wt.exe or PowerShell", keywords: "terminal wt cmd shell console", kind: SystemCmdKind::OpenTerminal },
    SystemCommandSpec { name: "PowerShell Terminal", subtitle: "Open interactive PowerShell window", keywords: "powershell pwsh ps terminal shell", kind: SystemCmdKind::OpenPowerShell },
    SystemCommandSpec { name: "Flush DNS Cache", subtitle: "Clear Windows DNS resolver cache silently", keywords: "flush dns cache network ipconfig reset", kind: SystemCmdKind::FlushDns },
    SystemCommandSpec { name: "Copy Public IP Address", subtitle: "Fetch external IPv4 address and copy", keywords: "public external wan ip address copy", kind: SystemCmdKind::PublicIp },
    SystemCommandSpec { name: "Copy Local IP Address", subtitle: "Copy primary IPv4 address", keywords: "ip network address ipv4 copy local", kind: SystemCmdKind::CopyLocalIp },
    SystemCommandSpec { name: "Environment Variables", subtitle: "Open Windows System Environment Variables", keywords: "env environment variables path system", kind: SystemCmdKind::EnvVars },
    SystemCommandSpec { name: "Open Hosts File", subtitle: "Open Windows hosts file for editing", keywords: "hosts dns etc file edit", kind: SystemCmdKind::HostsFile },
    SystemCommandSpec { name: "Snap Window Left Half", subtitle: "Tile previous active window to left half", keywords: "window snap left half tile split", kind: SystemCmdKind::SnapLeft },
    SystemCommandSpec { name: "Snap Window Right Half", subtitle: "Tile previous active window to right half", keywords: "window snap right half tile split", kind: SystemCmdKind::SnapRight },
    SystemCommandSpec { name: "Maximize Active Window", subtitle: "Maximize previous active window", keywords: "window maximize full screen expand", kind: SystemCmdKind::SnapMaximize },
    SystemCommandSpec { name: "Center Active Window", subtitle: "Resize and center previous active window", keywords: "window center resize middle", kind: SystemCmdKind::SnapCenter },
    SystemCommandSpec { name: "Minimize Active Window", subtitle: "Minimize previous active window", keywords: "window minimize hide", kind: SystemCmdKind::SnapMinimize },
    SystemCommandSpec { name: "Mute / Unmute Audio", subtitle: "Toggle system audio mute", keywords: "mute unmute volume sound audio speaker", kind: SystemCmdKind::VolumeMute },
    SystemCommandSpec { name: "Play / Pause Media", subtitle: "Toggle media playback", keywords: "play pause media music spotify audio", kind: SystemCmdKind::MediaPlayPause },
    SystemCommandSpec { name: "Next Media Track", subtitle: "Skip to next track", keywords: "next skip track media music", kind: SystemCmdKind::MediaNext },
    SystemCommandSpec { name: "Screenshot & Snip", subtitle: "Open Windows Snipping overlay", keywords: "snip capture screenshot clip", kind: SystemCmdKind::Screenshot },
    SystemCommandSpec { name: "Lock Screen", subtitle: "Lock this PC immediately", keywords: "lock screen workstation security", kind: SystemCmdKind::LockScreen },
    SystemCommandSpec { name: "Sleep PC", subtitle: "Put computer to sleep", keywords: "sleep suspend power", kind: SystemCmdKind::SleepPc },
    SystemCommandSpec { name: "Empty Recycle Bin", subtitle: "Permanently clear deleted items", keywords: "empty trash recycle bin clean", kind: SystemCmdKind::EmptyRecycleBin },
    SystemCommandSpec { name: "Open Recycle Bin", subtitle: "Inspect deleted files", keywords: "trash recycle bin", kind: SystemCmdKind::OpenRecycleBin },
    SystemCommandSpec { name: "Open Downloads in Velum", subtitle: "Browse Downloads folder", keywords: "downloads folder", kind: SystemCmdKind::OpenDownloads },
    SystemCommandSpec { name: "Open Desktop in Velum", subtitle: "Browse Desktop folder", keywords: "desktop folder", kind: SystemCmdKind::OpenDesktop },
    SystemCommandSpec { name: "Open Documents in Velum", subtitle: "Browse Documents folder", keywords: "documents folder", kind: SystemCmdKind::OpenDocuments },
    SystemCommandSpec { name: "Windows Settings", subtitle: "Open system Settings", keywords: "settings preferences system", kind: SystemCmdKind::Settings },
    SystemCommandSpec { name: "Display Settings", subtitle: "Resolution, scaling & monitors", keywords: "display monitor screen resolution hdr", kind: SystemCmdKind::DisplaySettings },
    SystemCommandSpec { name: "Sound Settings", subtitle: "Audio output, mic & mixer", keywords: "sound audio volume speaker mic", kind: SystemCmdKind::SoundSettings },
    SystemCommandSpec { name: "Network & Wi-Fi Settings", subtitle: "Adapters, Wi-Fi & proxy", keywords: "network wifi ethernet internet proxy", kind: SystemCmdKind::NetworkSettings },
    SystemCommandSpec { name: "Bluetooth & Devices", subtitle: "Manage paired Bluetooth devices", keywords: "bluetooth devices headphones mouse", kind: SystemCmdKind::BluetoothSettings },
    SystemCommandSpec { name: "Task Manager", subtitle: "Processes, CPU, memory & startup", keywords: "task manager processes cpu ram gpu", kind: SystemCmdKind::TaskManager },
    SystemCommandSpec { name: "Device Manager", subtitle: "Hardware drivers & controllers", keywords: "device manager drivers hardware", kind: SystemCmdKind::DeviceManager },
    SystemCommandSpec { name: "Control Panel", subtitle: "Classic Windows Control Panel", keywords: "control panel", kind: SystemCmdKind::ControlPanel },
    SystemCommandSpec { name: "Toggle Windows Dark / Light Mode", subtitle: "Switch system app theme", keywords: "theme dark light mica mode", kind: SystemCmdKind::ToggleWindowsTheme },
    SystemCommandSpec { name: "Restart Windows Explorer", subtitle: "Reload taskbar, tray and shell", keywords: "restart explorer taskbar shell reload", kind: SystemCmdKind::RestartExplorer },
    SystemCommandSpec { name: "Clear Clipboard", subtitle: "Empty current system clipboard", keywords: "clear clipboard copy wipe", kind: SystemCmdKind::ClearClipboard },
    SystemCommandSpec { name: "Generate UUID / GUID", subtitle: "Create and copy a fresh v4 UUID", keywords: "uuid guid random id", kind: SystemCmdKind::NewGuid },
    SystemCommandSpec { name: "Quit Velum Spotlight", subtitle: "Stop background Alt+Space daemon", keywords: "quit exit stop spotlight", kind: SystemCmdKind::QuitSpotlight },
];

pub fn format_number_clean(val: f64) -> String {
    if !val.is_finite() {
        return "Undefined".into();
    }
    let rounded = if val.abs() < 1e-12 { 0.0 } else { val };
    if (rounded.abs() >= 1e12 || (rounded != 0.0 && rounded.abs() < 1e-6)) && rounded.fract() != 0.0 {
        return format!("{rounded:.6e}");
    }
    let s = format!("{rounded:.4}");
    if let Some(dot) = s.find('.') {
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        let _ = dot;
        if trimmed == "-0" { "0".into() } else { trimmed.to_string() }
    } else {
        s
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UnitGroup {
    Mass,
    Length,
    Data,
    DataRate,
    Time,
    Temp,
    Speed,
    Volume,
    Angle,
}

struct UnitDef {
    group: UnitGroup,
    canonical: &'static str,
    factor: f64,
    aliases: &'static [&'static str],
}

const UNITS: &[UnitDef] = &[
    UnitDef { group: UnitGroup::Mass, canonical: "kg", factor: 1.0, aliases: &["kg", "kgs", "kilogram", "kilograms"] },
    UnitDef { group: UnitGroup::Mass, canonical: "g", factor: 0.001, aliases: &["g", "gram", "grams"] },
    UnitDef { group: UnitGroup::Mass, canonical: "mg", factor: 1e-6, aliases: &["mg", "milligram", "milligrams"] },
    UnitDef { group: UnitGroup::Mass, canonical: "ug", factor: 1e-9, aliases: &["ug", "mcg", "microgram", "micrograms"] },
    UnitDef { group: UnitGroup::Mass, canonical: "lbs", factor: 0.453_592_37, aliases: &["lb", "lbs", "pound", "pounds"] },
    UnitDef { group: UnitGroup::Mass, canonical: "oz", factor: 0.028_349_523_125, aliases: &["oz", "ounce", "ounces"] },
    UnitDef { group: UnitGroup::Mass, canonical: "t", factor: 1000.0, aliases: &["t", "ton", "tons", "tonne", "tonnes"] },
    UnitDef { group: UnitGroup::Mass, canonical: "st", factor: 6.350_293_18, aliases: &["st", "stone", "stones"] },

    UnitDef { group: UnitGroup::Length, canonical: "m", factor: 1.0, aliases: &["m", "meter", "meters", "metre", "metres"] },
    UnitDef { group: UnitGroup::Length, canonical: "km", factor: 1000.0, aliases: &["km", "kms", "kilometer", "kilometers"] },
    UnitDef { group: UnitGroup::Length, canonical: "cm", factor: 0.01, aliases: &["cm", "centimeter", "centimeters"] },
    UnitDef { group: UnitGroup::Length, canonical: "mm", factor: 0.001, aliases: &["mm", "millimeter", "millimeters"] },
    UnitDef { group: UnitGroup::Length, canonical: "um", factor: 1e-6, aliases: &["um", "micrometer", "micron"] },
    UnitDef { group: UnitGroup::Length, canonical: "nm", factor: 1e-9, aliases: &["nm", "nanometer", "nanometers"] },
    UnitDef { group: UnitGroup::Length, canonical: "mi", factor: 1609.344, aliases: &["mi", "mile", "miles"] },
    UnitDef { group: UnitGroup::Length, canonical: "yd", factor: 0.9144, aliases: &["yd", "yds", "yard", "yards"] },
    UnitDef { group: UnitGroup::Length, canonical: "ft", factor: 0.3048, aliases: &["ft", "foot", "feet"] },
    UnitDef { group: UnitGroup::Length, canonical: "in", factor: 0.0254, aliases: &["in", "inch", "inches"] },

    UnitDef { group: UnitGroup::Data, canonical: "B", factor: 1.0, aliases: &["b", "byte", "bytes"] },
    UnitDef { group: UnitGroup::Data, canonical: "KB", factor: 1_000.0, aliases: &["kb", "kilobyte", "kilobytes"] },
    UnitDef { group: UnitGroup::Data, canonical: "MB", factor: 1_000_000.0, aliases: &["mb", "megabyte", "megabytes"] },
    UnitDef { group: UnitGroup::Data, canonical: "GB", factor: 1_000_000_000.0, aliases: &["gb", "gigabyte", "gigabytes"] },
    UnitDef { group: UnitGroup::Data, canonical: "TB", factor: 1_000_000_000_000.0, aliases: &["tb", "terabyte", "terabytes"] },
    UnitDef { group: UnitGroup::Data, canonical: "PB", factor: 1_000_000_000_000_000.0, aliases: &["pb", "petabyte", "petabytes"] },
    UnitDef { group: UnitGroup::Data, canonical: "KiB", factor: 1024.0, aliases: &["kib", "kibibyte"] },
    UnitDef { group: UnitGroup::Data, canonical: "MiB", factor: 1_048_576.0, aliases: &["mib", "mebibyte"] },
    UnitDef { group: UnitGroup::Data, canonical: "GiB", factor: 1_073_741_824.0, aliases: &["gib", "gibibyte"] },
    UnitDef { group: UnitGroup::Data, canonical: "TiB", factor: 1_099_511_627_776.0, aliases: &["tib", "tebibyte"] },

    UnitDef { group: UnitGroup::Time, canonical: "s", factor: 1.0, aliases: &["s", "sec", "secs", "second", "seconds"] },
    UnitDef { group: UnitGroup::Time, canonical: "ms", factor: 0.001, aliases: &["ms", "msec", "millisecond", "milliseconds"] },
    UnitDef { group: UnitGroup::Time, canonical: "min", factor: 60.0, aliases: &["min", "mins", "minute", "minutes"] },
    UnitDef { group: UnitGroup::Time, canonical: "hr", factor: 3600.0, aliases: &["h", "hr", "hrs", "hour", "hours"] },
    UnitDef { group: UnitGroup::Time, canonical: "d", factor: 86_400.0, aliases: &["d", "day", "days"] },
    UnitDef { group: UnitGroup::Time, canonical: "wk", factor: 604_800.0, aliases: &["w", "wk", "wks", "week", "weeks"] },
    UnitDef { group: UnitGroup::Time, canonical: "yr", factor: 31_557_600.0, aliases: &["y", "yr", "yrs", "year", "years"] },

    UnitDef { group: UnitGroup::Temp, canonical: "°C", factor: 0.0, aliases: &["c", "degc", "celsius", "°c"] },
    UnitDef { group: UnitGroup::Temp, canonical: "°F", factor: 1.0, aliases: &["f", "degf", "fahrenheit", "°f"] },
    UnitDef { group: UnitGroup::Temp, canonical: "K", factor: 2.0, aliases: &["k", "kelvin"] },

    UnitDef { group: UnitGroup::Speed, canonical: "m/s", factor: 1.0, aliases: &["m/s", "mps"] },
    UnitDef { group: UnitGroup::Speed, canonical: "km/h", factor: 1.0 / 3.6, aliases: &["km/h", "km/hr", "kmh", "kph"] },
    UnitDef { group: UnitGroup::Speed, canonical: "km/min", factor: 1000.0 / 60.0, aliases: &["km/min"] },
    UnitDef { group: UnitGroup::Speed, canonical: "m/min", factor: 1.0 / 60.0, aliases: &["m/min"] },
    UnitDef { group: UnitGroup::Speed, canonical: "mph", factor: 0.44704, aliases: &["mph", "mi/h", "mi/hr"] },
    UnitDef { group: UnitGroup::Speed, canonical: "ft/s", factor: 0.3048, aliases: &["ft/s", "fps"] },
    UnitDef { group: UnitGroup::Speed, canonical: "kn", factor: 0.514_444, aliases: &["kn", "kt", "kts", "knot", "knots"] },

    UnitDef { group: UnitGroup::DataRate, canonical: "B/s", factor: 1.0, aliases: &["b/s", "byte/s", "bytes/s"] },
    UnitDef { group: UnitGroup::DataRate, canonical: "KB/s", factor: 1_000.0, aliases: &["kb/s"] },
    UnitDef { group: UnitGroup::DataRate, canonical: "MB/s", factor: 1_000_000.0, aliases: &["mb/s"] },
    UnitDef { group: UnitGroup::DataRate, canonical: "GB/s", factor: 1_000_000_000.0, aliases: &["gb/s"] },
    UnitDef { group: UnitGroup::DataRate, canonical: "KiB/s", factor: 1024.0, aliases: &["kib/s"] },
    UnitDef { group: UnitGroup::DataRate, canonical: "MiB/s", factor: 1_048_576.0, aliases: &["mib/s"] },
    UnitDef { group: UnitGroup::DataRate, canonical: "GiB/s", factor: 1_073_741_824.0, aliases: &["gib/s"] },
    UnitDef { group: UnitGroup::DataRate, canonical: "bps", factor: 0.125, aliases: &["bps", "bit/s", "bits/s"] },
    UnitDef { group: UnitGroup::DataRate, canonical: "kbps", factor: 125.0, aliases: &["kbps"] },
    UnitDef { group: UnitGroup::DataRate, canonical: "Mbps", factor: 125_000.0, aliases: &["mbps"] },
    UnitDef { group: UnitGroup::DataRate, canonical: "Gbps", factor: 125_000_000.0, aliases: &["gbps"] },

    UnitDef { group: UnitGroup::Volume, canonical: "L", factor: 1.0, aliases: &["l", "liter", "liters", "litre", "litres"] },
    UnitDef { group: UnitGroup::Volume, canonical: "mL", factor: 0.001, aliases: &["ml", "milliliter", "milliliters"] },
    UnitDef { group: UnitGroup::Volume, canonical: "gal", factor: 3.785_411_784, aliases: &["gal", "gallon", "gallons"] },
    UnitDef { group: UnitGroup::Volume, canonical: "qt", factor: 0.946_352_946, aliases: &["qt", "quart", "quarts"] },
    UnitDef { group: UnitGroup::Volume, canonical: "pt", factor: 0.473_176_473, aliases: &["pt", "pint", "pints"] },
    UnitDef { group: UnitGroup::Volume, canonical: "cup", factor: 0.236_588_236_5, aliases: &["cup", "cups"] },
    UnitDef { group: UnitGroup::Volume, canonical: "fl oz", factor: 0.029_573_529_562_5, aliases: &["floz", "ozfl"] },

    UnitDef { group: UnitGroup::Angle, canonical: "°", factor: 1.0, aliases: &["deg", "degs", "degree", "degrees", "°"] },
    UnitDef { group: UnitGroup::Angle, canonical: "rad", factor: 180.0 / std::f64::consts::PI, aliases: &["rad", "rads", "radian", "radians"] },
];

fn lookup_unit(token: &str) -> Option<&'static UnitDef> {
    let clean = token.trim().to_ascii_lowercase();
    if clean.is_empty() {
        return None;
    }
    UNITS.iter().find(|u| u.aliases.contains(&clean.as_str()))
}

fn convert_temp(val: f64, from_id: f64, to_id: f64) -> f64 {
    let celsius = match from_id as i32 {
        0 => val,
        1 => (val - 32.0) * (5.0 / 9.0),
        _ => val - 273.15,
    };
    match to_id as i32 {
        0 => celsius,
        1 => celsius * (9.0 / 5.0) + 32.0,
        _ => celsius + 273.15,
    }
}

pub struct FxRates {
    rates: HashMap<String, f64>,
    pub source_label: &'static str,
}

impl FxRates {
    pub fn baseline() -> Self {
        const DEFAULTS: &[(&str, f64)] = &[
            ("USD", 1.0),
            ("INR", 92.95),
            ("EUR", 0.9344),
            ("GBP", 0.7820),
            ("JPY", 161.92),
            ("CAD", 1.4348),
            ("AUD", 1.5336),
            ("CHF", 0.8633),
            ("CNY", 6.6903),
            ("HKD", 7.8382),
            ("SGD", 1.2993),
            ("KRW", 1335.21),
            ("AED", 3.6725),
            ("SAR", 3.75),
            ("QAR", 3.64),
            ("KWD", 0.3117),
            ("BHD", 0.376),
            ("OMR", 0.3845),
            ("RUB", 82.17),
            ("BRL", 5.6483),
            ("MXN", 19.8627),
            ("ZAR", 17.7378),
            ("TRY", 51.6486),
            ("SEK", 10.4931),
            ("NOK", 9.9545),
            ("DKK", 6.9840),
            ("PLN", 4.1351),
            ("CZK", 22.8610),
            ("HUF", 341.80),
            ("THB", 33.9315),
            ("IDR", 18431.03),
            ("MYR", 4.1585),
            ("PHP", 64.1127),
            ("VND", 25961.01),
            ("TWD", 33.0343),
            ("NZD", 1.8549),
            ("ILS", 3.2972),
            ("EGP", 53.8783),
            ("NGN", 1395.27),
            ("PKR", 276.44),
            ("BDT", 124.93),
            ("LKR", 333.24),
            ("NPR", 148.72),
            ("UAH", 44.8928),
            ("RON", 4.9990),
            ("CLP", 1013.97),
            ("COP", 3427.19),
            ("PEN", 3.4864),
            ("ARS", 1629.93),
        ];
        let mut rates = HashMap::with_capacity(DEFAULTS.len() + 8);
        for &(code, val) in DEFAULTS {
            rates.insert(code.to_string(), val);
        }
        Self {
            rates,
            source_label: "Baseline FX rate",
        }
    }

    fn cache_path() -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Velum").join("fx_rates.json"))
    }

    pub fn load_cached_only() -> Option<Self> {
        let path = Self::cache_path()?;
        let body = std::fs::read_to_string(&path).ok()?;
        let mut rates = parse_fx_rates_json(&body)?;
        if !rates.contains_key("USD") {
            rates.insert("USD".into(), 1.0);
        }
        Some(Self {
            rates,
            source_label: "Cached FX rate",
        })
    }

    pub fn cache_is_fresh() -> bool {
        let Some(path) = Self::cache_path() else {
            return false;
        };
        let Ok(meta) = std::fs::metadata(&path) else {
            return false;
        };
        let Ok(mod_t) = meta.modified() else {
            return false;
        };
        SystemTime::now()
            .duration_since(mod_t)
            .map(|d| d.as_secs() < 6 * 3600)
            .unwrap_or(false)
    }

    pub fn fetch_live_or_cached() -> Option<Self> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let output = std::process::Command::new("curl.exe")
            .args(["-fsSL", "--max-time", "4", "https://open.er-api.com/v6/latest/USD"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let body = String::from_utf8(output.stdout).ok()?;
        let mut rates = parse_fx_rates_json(&body)?;
        if !rates.contains_key("USD") {
            rates.insert("USD".into(), 1.0);
        }
        if let Some(path) = Self::cache_path() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&path, &body);
        }
        Some(Self {
            rates,
            source_label: "Live FX rate",
        })
    }

    fn resolve_currency(&self, token: &str) -> Option<String> {
        let t = token.trim();
        match t {
            "$" | "US$" | "USD$" => return self.rates.contains_key("USD").then(|| "USD".into()),
            "₹" | "Rs" | "rs" | "Rs." | "rs." => return self.rates.contains_key("INR").then(|| "INR".into()),
            "€" => return self.rates.contains_key("EUR").then(|| "EUR".into()),
            "£" => return self.rates.contains_key("GBP").then(|| "GBP".into()),
            "¥" => return self.rates.contains_key("JPY").then(|| "JPY".into()),
            _ => {}
        }
        let low = t.to_ascii_lowercase();
        let mapped = match low.as_str() {
            "dollar" | "dollars" => "USD",
            "rupee" | "rupees" => "INR",
            "euro" | "euros" => "EUR",
            "pound" | "pounds" | "sterling" => "GBP",
            "yen" => "JPY",
            "yuan" | "rmb" => "CNY",
            "dirham" | "dirhams" => "AED",
            "riyal" | "riyals" => "SAR",
            _ => {
                if low.len() == 3 && low.bytes().all(|b| b.is_ascii_alphabetic()) {
                    let up = low.to_ascii_uppercase();
                    if self.rates.contains_key(&up) {
                        return Some(up);
                    }
                }
                return None;
            }
        };
        self.rates.contains_key(mapped).then(|| mapped.to_string())
    }
}

fn parse_fx_rates_json(json: &str) -> Option<HashMap<String, f64>> {
    let idx = json.find("\"rates\"")?;
    let rest = &json[idx..];
    let brace = rest.find('{')?;
    let body = &rest[brace + 1..];
    let end = body.find('}')?;
    let obj = &body[..end];
    let mut rates = HashMap::with_capacity(170);
    for entry in obj.split(',') {
        let Some((k, v)) = entry.split_once(':') else {
            continue;
        };
        let code = k.trim().trim_matches('"').trim();
        if code.len() == 3 && code.bytes().all(|b| b.is_ascii_alphabetic()) {
            if let Ok(rate) = v.trim().parse::<f64>() {
                if rate.is_finite() && rate > 0.0 {
                    rates.insert(code.to_ascii_uppercase(), rate);
                }
            }
        }
    }
    if rates.len() >= 10 {
        Some(rates)
    } else {
        None
    }
}

fn strip_convert_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    let low = trimmed.to_ascii_lowercase();
    if low.starts_with("convert ") {
        trimmed[8..].trim_start()
    } else {
        trimmed
    }
}

fn split_conversion_sides(expr: &str) -> Option<(&str, &str)> {
    let trimmed = strip_convert_prefix(expr).trim_end_matches('=').trim();
    let low = trimmed.to_ascii_lowercase();
    for kw in [" into ", " in ", " to ", " -> ", " = "] {
        if let Some(pos) = low.rfind(kw) {
            let lhs = trimmed[..pos].trim();
            let rhs = trimmed[pos + kw.len()..].trim();
            if !lhs.is_empty() && !rhs.is_empty() {
                return Some((lhs, rhs));
            }
        }
    }
    None
}

fn eval_scaled_number(raw: &str) -> Option<f64> {
    let s = raw.trim().replace(',', "");
    if s.is_empty() {
        return None;
    }
    let last = s.as_bytes()[s.len() - 1];
    let (base, mult) = match last {
        b'k' | b'K' => (&s[..s.len() - 1], 1_000.0),
        b'm' | b'M' => (&s[..s.len() - 1], 1_000_000.0),
        b'b' | b'B' => (&s[..s.len() - 1], 1_000_000_000.0),
        _ => (s.as_str(), 1.0),
    };
    let val = eval_math_expr(base)?;
    let scaled = val * mult;
    scaled.is_finite().then_some(scaled)
}

fn format_grouped_clean(val: f64, decimals: usize) -> (String, String) {
    if !val.is_finite() {
        return ("Undefined".into(), "0".into());
    }
    let neg = val < 0.0;
    let abs = val.abs();
    let raw_fixed = format!("{abs:.decimals$}");
    let (int_part, frac_part) = raw_fixed.split_once('.').unwrap_or((raw_fixed.as_str(), ""));
    let frac_trimmed = frac_part.trim_end_matches('0');
    let mut grouped = String::with_capacity(int_part.len() + int_part.len() / 3 + 6);
    if neg {
        grouped.push('-');
    }
    let bytes = int_part.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(b as char);
    }
    let mut plain = String::with_capacity(int_part.len() + frac_trimmed.len() + 2);
    if neg {
        plain.push('-');
    }
    plain.push_str(int_part);
    if !frac_trimmed.is_empty() {
        grouped.push('.');
        grouped.push_str(frac_trimmed);
        plain.push('.');
        plain.push_str(frac_trimmed);
    }
    (grouped, plain)
}

fn try_currency_conversion(raw: &str, fx: &FxRates) -> Option<EvalMatch> {
    let (lhs, rhs) = split_conversion_sides(raw)?;
    let to_code = fx.resolve_currency(rhs)?;

    let (val_expr, from_code) = if let Some((sym, rest)) = lhs
        .strip_prefix('$')
        .map(|r| ("USD", r))
        .or_else(|| lhs.strip_prefix('₹').map(|r| ("INR", r)))
        .or_else(|| lhs.strip_prefix('€').map(|r| ("EUR", r)))
        .or_else(|| lhs.strip_prefix('£').map(|r| ("GBP", r)))
        .or_else(|| lhs.strip_prefix('¥').map(|r| ("JPY", r)))
    {
        let r = rest.trim();
        let (num_s, code) = if let Some((n, u)) = r.rsplit_once(|c: char| c.is_whitespace()) {
            if let Some(c) = fx.resolve_currency(u) {
                (n.trim(), c)
            } else {
                (r, sym.to_string())
            }
        } else {
            (r, sym.to_string())
        };
        (num_s, code)
    } else if let Some((num_part, unit_part)) = lhs.rsplit_once(|c: char| c.is_whitespace()) {
        let code = fx.resolve_currency(unit_part)?;
        (num_part.trim(), code)
    } else {
        let split_at = lhs.char_indices().find(|&(_, ch)| ch.is_ascii_alphabetic()).map(|(i, _)| i)?;
        let num_part = lhs[..split_at].trim();
        let tail = lhs[split_at..].trim();
        if let Some(code) = fx.resolve_currency(tail) {
            (num_part, code)
        } else {
            let tail_ch = tail.chars().next()?;
            if matches!(tail_ch, 'k' | 'K' | 'm' | 'M' | 'b' | 'B') && tail.len() > 1 {
                let after = tail[tail_ch.len_utf8()..].trim();
                let code = fx.resolve_currency(after)?;
                (&lhs[..split_at + tail_ch.len_utf8()], code)
            } else {
                return None;
            }
        }
    };

    if from_code == to_code {
        return None;
    }
    let input_val = eval_scaled_number(val_expr)?;
    let from_rate = *fx.rates.get(&from_code)?;
    let to_rate = *fx.rates.get(&to_code)?;
    let out_val = input_val / from_rate * to_rate;
    let decimals = if out_val.abs() >= 1.0 { 2 } else { 4 };
    let (in_disp, _) = format_grouped_clean(input_val, 2);
    let (out_disp, out_plain) = format_grouped_clean(out_val, decimals);
    Some(EvalMatch {
        kind: EvalKind::Currency,
        title: format!("= {out_disp} {to_code}"),
        subtitle: format!("{in_disp} {from_code} = {out_disp} {to_code} · {}", fx.source_label),
        category: "Currency",
        copy_value: out_plain,
        color: None,
    })
}

fn parse_quantity_with_unit(raw: &str) -> Option<(f64, &'static UnitDef)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (val_expr, unit_str) = if let Some((num_p, unit_p)) = trimmed.rsplit_once(|c: char| c.is_whitespace()) {
        (num_p.trim(), unit_p.trim())
    } else {
        let split_at = trimmed
            .char_indices()
            .find(|&(_, ch)| ch.is_ascii_alphabetic() || ch == '°')?
            .0;
        let num_p = trimmed[..split_at].trim();
        let unit_p = trimmed[split_at..].trim();
        if lookup_unit(unit_p).is_some() {
            (num_p, unit_p)
        } else {
            let tail_ch = unit_p.chars().next()?;
            if matches!(tail_ch, 'k' | 'K' | 'm' | 'M' | 'b' | 'B') && unit_p.len() > 1 {
                (&trimmed[..split_at + tail_ch.len_utf8()], unit_p[tail_ch.len_utf8()..].trim())
            } else {
                return None;
            }
        }
    };
    if val_expr.is_empty() || unit_str.is_empty() {
        return None;
    }
    let unit = lookup_unit(unit_str)?;
    let val = eval_scaled_number(val_expr)?;
    Some((val, unit))
}

pub(crate) fn parse_duration_seconds(raw: &str) -> Option<f64> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }
    let mut total_secs = 0.0_f64;
    let mut count = 0usize;
    let mut i = 0usize;
    while i < tokens.len() {
        let tok = tokens[i];
        let split_at = tok.char_indices().find(|&(_, ch)| ch.is_ascii_alphabetic()).map(|(idx, _)| idx);
        let (num_s, unit_s) = match split_at {
            Some(0) => return None,
            Some(idx) => (&tok[..idx], &tok[idx..]),
            None => {
                if i + 1 >= tokens.len() {
                    return None;
                }
                i += 1;
                (tok, tokens[i])
            }
        };
        let n = eval_math_expr(num_s)?;
        if n < 0.0 || !n.is_finite() {
            return None;
        }
        let u_low = unit_s.to_ascii_lowercase();
        let factor = if u_low == "m" {
            60.0
        } else {
            let u = lookup_unit(unit_s)?;
            if u.group != UnitGroup::Time {
                return None;
            }
            u.factor
        };
        total_secs += n * factor;
        count += 1;
        i += 1;
    }
    (count > 0 && total_secs > 0.0 && total_secs.is_finite()).then_some(total_secs)
}

fn format_duration_human(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "0 sec".into();
    }
    if secs < 1.0 {
        return format!("{} ms", format_number_clean(secs * 1000.0));
    }
    if secs < 60.0 {
        return format!("{} sec", format_number_clean(secs));
    }
    let whole = secs.round() as u64;
    let frac = (secs - secs.floor()).abs();
    if whole < 3600 && (secs < 300.0 && frac > 0.05 && (secs * 10.0).fract().abs() < 0.2) {
        let mins = (secs / 60.0).floor() as u64;
        let rem = secs - (mins as f64) * 60.0;
        return format!("{mins} min {} sec", format_number_clean(rem));
    }
    let days = whole / 86_400;
    let hrs = (whole % 86_400) / 3600;
    let mins = (whole % 3600) / 60;
    let s = whole % 60;
    let mut parts = Vec::with_capacity(4);
    if days > 0 {
        parts.push(format!("{days} d"));
    }
    if hrs > 0 {
        parts.push(format!("{hrs} hr"));
    }
    if mins > 0 {
        parts.push(format!("{mins} min"));
    }
    if s > 0 && days == 0 && hrs == 0 {
        parts.push(format!("{s} sec"));
    }
    if parts.is_empty() {
        "0 sec".into()
    } else {
        parts.join(" ")
    }
}

fn format_pace_mmss(secs_per_unit: f64, suffix: &str) -> String {
    if !secs_per_unit.is_finite() || secs_per_unit <= 0.0 || secs_per_unit > 360_000.0 {
        return String::new();
    }
    let rounded = secs_per_unit.round() as u64;
    let h = rounded / 3600;
    let m = (rounded % 3600) / 60;
    let s = rounded % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02} {suffix}")
    } else {
        format!("{m}:{s:02} {suffix}")
    }
}

#[derive(Clone, Copy)]
enum PaceTarget {
    MinPerKm,
    MinPerMile,
}

fn lookup_pace_target(raw: &str) -> Option<PaceTarget> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "pace" | "min/km" | "mins/km" => Some(PaceTarget::MinPerKm),
        "min/mi" | "min/mile" | "mins/mi" | "mins/mile" => Some(PaceTarget::MinPerMile),
        _ => None,
    }
}

fn split_rate_pair(raw: &str) -> Option<(&str, &str)> {
    let trimmed = strip_convert_prefix(raw).trim_end_matches('=').trim();
    let low = trimmed.to_ascii_lowercase();
    for sep in [" in ", " per ", " every ", " / ", "/"] {
        if let Some(pos) = low.find(sep) {
            let lhs = trimmed[..pos].trim();
            let rhs = trimmed[pos + sep.len()..].trim();
            if !lhs.is_empty() && !rhs.is_empty() {
                return Some((lhs, rhs));
            }
        }
    }
    None
}

fn pick_best_data_rate(bytes_per_sec: f64) -> (&'static str, f64) {
    if bytes_per_sec >= 1_000_000_000.0 {
        ("GB/s", bytes_per_sec / 1_000_000_000.0)
    } else if bytes_per_sec >= 1_000_000.0 {
        ("MB/s", bytes_per_sec / 1_000_000.0)
    } else if bytes_per_sec >= 1_000.0 {
        ("KB/s", bytes_per_sec / 1_000.0)
    } else {
        ("B/s", bytes_per_sec)
    }
}

fn pick_best_distance(meters: f64, prefer_imperial: bool) -> (&'static str, f64) {
    if prefer_imperial {
        if meters >= 1609.344 * 0.25 {
            ("mi", meters / 1609.344)
        } else {
            ("ft", meters / 0.3048)
        }
    } else if meters >= 1000.0 {
        ("km", meters / 1000.0)
    } else {
        ("m", meters)
    }
}

fn pick_best_data_size(bytes: f64) -> (&'static str, f64) {
    if bytes >= 1_000_000_000_000.0 {
        ("TB", bytes / 1_000_000_000_000.0)
    } else if bytes >= 1_000_000_000.0 {
        ("GB", bytes / 1_000_000_000.0)
    } else if bytes >= 1_000_000.0 {
        ("MB", bytes / 1_000_000.0)
    } else if bytes >= 1_000.0 {
        ("KB", bytes / 1_000.0)
    } else {
        ("B", bytes)
    }
}

fn try_rate_calculation(raw: &str) -> Option<EvalMatch> {
    let stripped = strip_convert_prefix(raw).trim_end_matches('=').trim();
    if stripped.is_empty() {
        return None;
    }

    let (base_expr, target_unit, target_pace) = if let Some((lhs, rhs)) = split_conversion_sides(stripped) {
        if let Some(u) = lookup_unit(rhs) {
            if matches!(u.group, UnitGroup::Speed | UnitGroup::DataRate | UnitGroup::Length | UnitGroup::Data | UnitGroup::Time) {
                (lhs, Some(u), None)
            } else {
                (stripped, None, None)
            }
        } else if let Some(p) = lookup_pace_target(rhs) {
            (lhs, None, Some(p))
        } else {
            (stripped, None, None)
        }
    } else {
        (stripped, None, None)
    };

    if let Some((qty_raw, dur_raw)) = split_rate_pair(base_expr) {
        if let (Some((qty_val, qty_u)), Some(dur_secs)) = (parse_quantity_with_unit(qty_raw), parse_duration_seconds(dur_raw)) {
            if qty_val > 0.0 && dur_secs > 0.0 {
                let dur_label = format_duration_human(dur_secs);
                let qty_label = format!("{} {}", format_number_clean(qty_val), qty_u.canonical);
                if qty_u.group == UnitGroup::Length {
                    let mps = (qty_val * qty_u.factor) / dur_secs;
                    if let Some(pace_t) = target_pace {
                        let (secs_unit, suf) = match pace_t {
                            PaceTarget::MinPerKm => (1000.0 / mps, "min/km"),
                            PaceTarget::MinPerMile => (1609.344 / mps, "min/mi"),
                        };
                        let pace_str = format_pace_mmss(secs_unit, suf);
                        return (!pace_str.is_empty()).then(|| EvalMatch {
                            kind: EvalKind::Conversion,
                            title: format!("= {pace_str}"),
                            subtitle: format!("{qty_label} in {dur_label} · {} km/h · {} mph", format_number_clean(mps * 3.6), format_number_clean(mps / 0.44704)),
                            category: "Speed & Pace",
                            copy_value: pace_str,
                            color: None,
                        });
                    }
                    if let Some(tu) = target_unit {
                        if tu.group == UnitGroup::Speed {
                            let out_val = mps / tu.factor;
                            let out_fmt = format_number_clean(out_val);
                            return Some(EvalMatch {
                                kind: EvalKind::Conversion,
                                title: format!("= {out_fmt} {}", tu.canonical),
                                subtitle: format!("{qty_label} in {dur_label} = {out_fmt} {}", tu.canonical),
                                category: "Speed & Pace",
                                copy_value: out_fmt,
                                color: None,
                            });
                        }
                    } else {
                        let primary_unit = match qty_u.canonical {
                            "km" => lookup_unit("km/h")?,
                            "mi" | "yd" | "ft" | "in" => lookup_unit("mph")?,
                            _ => lookup_unit("m/s")?,
                        };
                        let out_val = mps / primary_unit.factor;
                        let out_fmt = format_number_clean(out_val);
                        let mut alts = Vec::with_capacity(3);
                        if primary_unit.canonical != "km/h" {
                            alts.push(format!("{} km/h", format_number_clean(mps * 3.6)));
                        }
                        if primary_unit.canonical != "m/s" {
                            alts.push(format!("{} m/s", format_number_clean(mps)));
                        }
                        if primary_unit.canonical != "mph" {
                            alts.push(format!("{} mph", format_number_clean(mps / 0.44704)));
                        }
                        let pace_km = format_pace_mmss(1000.0 / mps, "/km");
                        if !pace_km.is_empty() {
                            alts.push(pace_km);
                        }
                        return Some(EvalMatch {
                            kind: EvalKind::Conversion,
                            title: format!("= {out_fmt} {}", primary_unit.canonical),
                            subtitle: format!("{qty_label} in {dur_label} · {}", alts.join(" · ")),
                            category: "Speed & Pace",
                            copy_value: out_fmt,
                            color: None,
                        });
                    }
                } else if qty_u.group == UnitGroup::Data {
                    let bytes_per_s = (qty_val * qty_u.factor) / dur_secs;
                    if let Some(tu) = target_unit {
                        if tu.group == UnitGroup::DataRate {
                            let out_val = bytes_per_s / tu.factor;
                            let out_fmt = format_number_clean(out_val);
                            return Some(EvalMatch {
                                kind: EvalKind::Conversion,
                                title: format!("= {out_fmt} {}", tu.canonical),
                                subtitle: format!("{qty_label} in {dur_label} = {out_fmt} {}", tu.canonical),
                                category: "Throughput",
                                copy_value: out_fmt,
                                color: None,
                            });
                        }
                    } else {
                        let (unit_lbl, out_val) = pick_best_data_rate(bytes_per_s);
                        let out_fmt = format_number_clean(out_val);
                        let mbps = format_number_clean(bytes_per_s / 125_000.0);
                        return Some(EvalMatch {
                            kind: EvalKind::Conversion,
                            title: format!("= {out_fmt} {unit_lbl}"),
                            subtitle: format!("{qty_label} in {dur_label} · {mbps} Mbps"),
                            category: "Throughput",
                            copy_value: out_fmt,
                            color: None,
                        });
                    }
                }
            }
        }
    }

    let base_low = base_expr.to_ascii_lowercase();
    let (lhs, rhs, swapped_for) = if let Some(pos) = base_low.find(" at ") {
        (&base_expr[..pos], &base_expr[pos + 4..], false)
    } else if let Some(pos) = base_low.find(" for ") {
        (&base_expr[..pos], &base_expr[pos + 5..], true)
    } else {
        return None;
    };

    if swapped_for {
        let (rate_val, rate_u) = parse_quantity_with_unit(lhs.trim())?;
        let dur_secs = parse_duration_seconds(rhs.trim())?;
        if rate_val <= 0.0 || dur_secs <= 0.0 {
            return None;
        }
        let dur_label = format_duration_human(dur_secs);
        if rate_u.group == UnitGroup::Speed {
            let meters = (rate_val * rate_u.factor) * dur_secs;
            let (unit_lbl, out_val) = if let Some(tu) = target_unit.filter(|u| u.group == UnitGroup::Length) {
                (tu.canonical, meters / tu.factor)
            } else {
                pick_best_distance(meters, matches!(rate_u.canonical, "mph" | "ft/s"))
            };
            let out_fmt = format_number_clean(out_val);
            return Some(EvalMatch {
                kind: EvalKind::Conversion,
                title: format!("= {out_fmt} {unit_lbl}"),
                subtitle: format!("{} {} for {dur_label} = {out_fmt} {unit_lbl}", format_number_clean(rate_val), rate_u.canonical),
                category: "Speed & Pace",
                copy_value: out_fmt,
                color: None,
            });
        } else if rate_u.group == UnitGroup::DataRate {
            let bytes = (rate_val * rate_u.factor) * dur_secs;
            let (unit_lbl, out_val) = if let Some(tu) = target_unit.filter(|u| u.group == UnitGroup::Data) {
                (tu.canonical, bytes / tu.factor)
            } else {
                pick_best_data_size(bytes)
            };
            let out_fmt = format_number_clean(out_val);
            return Some(EvalMatch {
                kind: EvalKind::Conversion,
                title: format!("= {out_fmt} {unit_lbl}"),
                subtitle: format!("{} {} for {dur_label} = {out_fmt} {unit_lbl}", format_number_clean(rate_val), rate_u.canonical),
                category: "Throughput",
                copy_value: out_fmt,
                color: None,
            });
        }
        return None;
    }

    let (rate_val, rate_u) = parse_quantity_with_unit(rhs.trim())?;
    if rate_val <= 0.0 || !matches!(rate_u.group, UnitGroup::Speed | UnitGroup::DataRate) {
        return None;
    }
    if let Some((qty_val, qty_u)) = parse_quantity_with_unit(lhs.trim()) {
        if qty_val <= 0.0 {
            return None;
        }
        if qty_u.group == UnitGroup::Length && rate_u.group == UnitGroup::Speed {
            let secs = (qty_val * qty_u.factor) / (rate_val * rate_u.factor);
            if let Some(tu) = target_unit.filter(|u| u.group == UnitGroup::Time) {
                let out_fmt = format_number_clean(secs / tu.factor);
                return Some(EvalMatch {
                    kind: EvalKind::Conversion,
                    title: format!("= {out_fmt} {}", tu.canonical),
                    subtitle: format!("{} {} at {} {}", format_number_clean(qty_val), qty_u.canonical, format_number_clean(rate_val), rate_u.canonical),
                    category: "Speed & Pace",
                    copy_value: out_fmt,
                    color: None,
                });
            }
            let dur = format_duration_human(secs);
            return Some(EvalMatch {
                kind: EvalKind::Conversion,
                title: format!("= {dur}"),
                subtitle: format!("{} {} at {} {} ({} hrs)", format_number_clean(qty_val), qty_u.canonical, format_number_clean(rate_val), rate_u.canonical, format_number_clean(secs / 3600.0)),
                category: "Speed & Pace",
                copy_value: dur,
                color: None,
            });
        }
        if qty_u.group == UnitGroup::Data && rate_u.group == UnitGroup::DataRate {
            let secs = (qty_val * qty_u.factor) / (rate_val * rate_u.factor);
            if let Some(tu) = target_unit.filter(|u| u.group == UnitGroup::Time) {
                let out_fmt = format_number_clean(secs / tu.factor);
                return Some(EvalMatch {
                    kind: EvalKind::Conversion,
                    title: format!("= {out_fmt} {}", tu.canonical),
                    subtitle: format!("{} {} at {} {}", format_number_clean(qty_val), qty_u.canonical, format_number_clean(rate_val), rate_u.canonical),
                    category: "Throughput",
                    copy_value: out_fmt,
                    color: None,
                });
            }
            let dur = format_duration_human(secs);
            return Some(EvalMatch {
                kind: EvalKind::Conversion,
                title: format!("= {dur}"),
                subtitle: format!("{} {} at {} {}", format_number_clean(qty_val), qty_u.canonical, format_number_clean(rate_val), rate_u.canonical),
                category: "Throughput",
                copy_value: dur,
                color: None,
            });
        }
    }
    if let Some(dur_secs) = parse_duration_seconds(lhs.trim()) {
        let dur_label = format_duration_human(dur_secs);
        if rate_u.group == UnitGroup::Speed {
            let meters = (rate_val * rate_u.factor) * dur_secs;
            let (unit_lbl, out_val) = if let Some(tu) = target_unit.filter(|u| u.group == UnitGroup::Length) {
                (tu.canonical, meters / tu.factor)
            } else {
                pick_best_distance(meters, matches!(rate_u.canonical, "mph" | "ft/s"))
            };
            let out_fmt = format_number_clean(out_val);
            return Some(EvalMatch {
                kind: EvalKind::Conversion,
                title: format!("= {out_fmt} {unit_lbl}"),
                subtitle: format!("{dur_label} at {} {} = {out_fmt} {unit_lbl}", format_number_clean(rate_val), rate_u.canonical),
                category: "Speed & Pace",
                copy_value: out_fmt,
                color: None,
            });
        }
        if rate_u.group == UnitGroup::DataRate {
            let bytes = (rate_val * rate_u.factor) * dur_secs;
            let (unit_lbl, out_val) = if let Some(tu) = target_unit.filter(|u| u.group == UnitGroup::Data) {
                (tu.canonical, bytes / tu.factor)
            } else {
                pick_best_data_size(bytes)
            };
            let out_fmt = format_number_clean(out_val);
            return Some(EvalMatch {
                kind: EvalKind::Conversion,
                title: format!("= {out_fmt} {unit_lbl}"),
                subtitle: format!("{dur_label} at {} {} = {out_fmt} {unit_lbl}", format_number_clean(rate_val), rate_u.canonical),
                category: "Throughput",
                copy_value: out_fmt,
                color: None,
            });
        }
    }
    None
}

fn try_unit_conversion(raw: &str) -> Option<EvalMatch> {
    let (lhs, rhs) = split_conversion_sides(raw)?;
    let to_u = lookup_unit(rhs)?;
    let (input_val, from_u) = parse_quantity_with_unit(lhs)?;
    if from_u.group != to_u.group {
        return None;
    }
    let out_val = if from_u.group == UnitGroup::Temp {
        convert_temp(input_val, from_u.factor, to_u.factor)
    } else {
        input_val * from_u.factor / to_u.factor
    };
    let in_fmt = format_number_clean(input_val);
    let out_fmt = format_number_clean(out_val);
    Some(EvalMatch {
        kind: EvalKind::Conversion,
        title: format!("= {out_fmt} {}", to_u.canonical),
        subtitle: format!("{in_fmt} {} = {out_fmt} {}", from_u.canonical, to_u.canonical),
        category: "Conversion",
        copy_value: out_fmt,
        color: None,
    })
}

fn try_color(raw: &str) -> Option<EvalMatch> {
    let t = raw.trim();
    let (r, g, b) = if let Some(hex) = t.strip_prefix('#') {
        if hex.len() == 3 && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            let expand = |b: u8| -> Option<u8> {
                let n = u8::from_str_radix(std::str::from_utf8(&[b]).ok()?, 16).ok()?;
                Some(n * 17)
            };
            let bytes = hex.as_bytes();
            (expand(bytes[0])?, expand(bytes[1])?, expand(bytes[2])?)
        } else if (hex.len() == 6 || hex.len() == 8) && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            (
                u8::from_str_radix(&hex[0..2], 16).ok()?,
                u8::from_str_radix(&hex[2..4], 16).ok()?,
                u8::from_str_radix(&hex[4..6], 16).ok()?,
            )
        } else {
            return None;
        }
    } else if let Some(inner) = t
        .to_ascii_lowercase()
        .strip_prefix("rgb(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').map(|s| s.trim()).collect();
        if parts.len() != 3 {
            return None;
        }
        (
            parts[0].parse::<u8>().ok()?,
            parts[1].parse::<u8>().ok()?,
            parts[2].parse::<u8>().ok()?,
        )
    } else {
        return None;
    };

    let hex = format!("#{r:02X}{g:02X}{b:02X}");
    let rgb_str = format!("rgb({r}, {g}, {b})");
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) * 0.5;
    let (h, s) = if (max - min).abs() < 1e-9 {
        (0.0, 0.0)
    } else {
        let d = max - min;
        let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
        let h = if (max - rf).abs() < 1e-9 {
            ((gf - bf) / d + if gf < bf { 6.0 } else { 0.0 }) * 60.0
        } else if (max - gf).abs() < 1e-9 {
            ((bf - rf) / d + 2.0) * 60.0
        } else {
            ((rf - gf) / d + 4.0) * 60.0
        };
        (h, s)
    };
    let hsl_str = format!("hsl({:.0}, {:.0}%, {:.0}%)", h.round(), (s * 100.0).round(), (l * 100.0).round());
    Some(EvalMatch {
        kind: EvalKind::Color,
        title: hex.clone(),
        subtitle: format!("{rgb_str} · {hsl_str}"),
        category: "Color",
        copy_value: hex.clone(),
        color: Some(ColorSwatch { r, g, b, hex, rgb_str, hsl_str }),
    })
}

fn format_unix_zero_local() -> (u16, u16, u16, u16, u16, u16) {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = 11_644_473_600_u64.saturating_mul(10_000_000);
    let ft = FILETIME {
        dwLowDateTime: (ticks & 0xFFFF_FFFF) as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    unsafe {
        let mut utc = SYSTEMTIME::default();
        let mut loc = SYSTEMTIME::default();
        if FileTimeToSystemTime(&ft, &mut utc).is_ok()
            && SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc).is_ok()
        {
            return (loc.wYear, loc.wMonth, loc.wDay, loc.wHour, loc.wMinute, loc.wSecond);
        }
    }
    (1970, 1, 1, 0, 0, 0)
}

fn try_datetime_or_util(raw: &str) -> Option<EvalMatch> {
    let low = raw.trim().to_ascii_lowercase();
    if matches!(low.as_str(), "now" | "time" | "date" | "timestamp" | "epoch") {
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let (yy, mm, dd, hh, min, sec) = crate::fs::format_local_date_parts(unix);
        let human = format!("{yy:04}-{mm:02}-{dd:02} {hh:02}:{min:02}:{sec:02}");
        return Some(EvalMatch {
            kind: EvalKind::DateTime,
            title: human.clone(),
            subtitle: format!("Unix timestamp: {unix}"),
            category: "Date & Time",
            copy_value: if low == "timestamp" || low == "epoch" { unix.to_string() } else { human },
            color: None,
        });
    }
    if let Some(rest) = low.strip_prefix("unix ").or_else(|| low.strip_prefix("epoch ")) {
        if let Ok(ts) = rest.trim().parse::<u64>() {
            let secs = if ts > 10_000_000_000 { ts / 1000 } else { ts };
            let (yy, mm, dd, hh, min, sec) = if secs == 0 {
                format_unix_zero_local()
            } else {
                crate::fs::format_local_date_parts(secs)
            };
            let human = format!("{yy:04}-{mm:02}-{dd:02} {hh:02}:{min:02}:{sec:02}");
            return Some(EvalMatch {
                kind: EvalKind::DateTime,
                title: human.clone(),
                subtitle: format!("Epoch {ts} (local time)"),
                category: "Date & Time",
                copy_value: human,
                color: None,
            });
        }
    }
    if matches!(low.as_str(), "uuid" | "guid") {
        let g = new_uuid_v4();
        return Some(EvalMatch {
            kind: EvalKind::Utility,
            title: g.clone(),
            subtitle: "Generated UUID v4 · Enter to copy".into(),
            category: "Utility",
            copy_value: g,
            color: None,
        });
    }
    if matches!(low.as_str(), "pw" | "pass" | "password") {
        let pw = generate_password(20);
        return Some(EvalMatch {
            kind: EvalKind::Password,
            title: pw.clone(),
            subtitle: "20-char random password · Enter to copy".into(),
            category: "Password",
            copy_value: pw,
            color: None,
        });
    }
    let utc_secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let (ly, lm, ld, _, _, _) = crate::fs::format_local_date_parts(utc_secs);
    if let Some(m) = try_natural_date_on_date(raw, (ly as i32, lm as u32, ld as u32)) {
        return Some(m);
    }
    try_world_time_at(raw, utc_secs)
}

fn try_natural_date_on_date(raw: &str, (ly, lm, ld): (i32, u32, u32)) -> Option<EvalMatch> {
    const MONTHS: &[&str] = &[
        "January", "February", "March", "April", "May", "June",
        "July", "August", "September", "October", "November", "December",
    ];
    const WDAYS: &[&str] = &[
        "Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday",
    ];

    let s = raw.trim().trim_end_matches('?').trim();
    let low = s.to_ascii_lowercase();
    let today_days = crate::fs::civil_days(ly, lm, ld);

    let format_day = |days: i64, sub: String| -> EvalMatch {
        let (y, m, d) = civil_from_days(days);
        let wd = weekday_from_days(days);
        let iso = format!("{y:04}-{m:02}-{d:02}");
        let m_name = MONTHS[(m as usize).saturating_sub(1).min(11)];
        let w_name = WDAYS[wd.min(6)];
        EvalMatch {
            kind: EvalKind::DateTime,
            title: format!("{w_name}, {m_name} {d}, {y}"),
            subtitle: sub,
            category: "Date & Time",
            copy_value: iso,
            color: None,
        }
    };

    if low == "today" {
        return Some(format_day(today_days, format!("Today · {ly:04}-{lm:02}-{ld:02}")));
    }
    if low == "tomorrow" {
        let d = today_days + 1;
        let (y, m, day) = civil_from_days(d);
        return Some(format_day(d, format!("Tomorrow · {y:04}-{m:02}-{day:02}")));
    }
    if low == "yesterday" {
        let d = today_days - 1;
        let (y, m, day) = civil_from_days(d);
        return Some(format_day(d, format!("Yesterday · {y:04}-{m:02}-{day:02}")));
    }

    let parse_offset_phrase = |expr: &str, sign: i64| -> Option<(i64, String)> {
        let mut parts = expr.split_whitespace();
        let n_str = parts.next()?;
        let unit = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        let n: i64 = n_str.parse().ok()?;
        if n <= 0 || n > 10_000 {
            return None;
        }
        let unit_trim = unit.trim_end_matches('s');
        let delta = match unit_trim {
            "day" => n * sign,
            "week" => n * 7 * sign,
            "month" => n * 30 * sign,
            "year" => n * 365 * sign,
            _ => return None,
        };
        let target = today_days + delta;
        let (y, m, d) = civil_from_days(target);
        let dir = if sign > 0 { "ahead" } else { "ago" };
        Some((target, format!("{n} {unit} {dir} · {y:04}-{m:02}-{d:02}")))
    };

    if let Some(rest) = low.strip_prefix("in ") {
        if let Some((target, sub)) = parse_offset_phrase(rest.trim(), 1) {
            return Some(format_day(target, sub));
        }
    }
    for suffix in [" from today", " from now"] {
        if let Some(rest) = low.strip_suffix(suffix) {
            if let Some((target, sub)) = parse_offset_phrase(rest.trim(), 1) {
                return Some(format_day(target, sub));
            }
        }
    }
    if let Some(rest) = low.strip_suffix(" ago") {
        if let Some((target, sub)) = parse_offset_phrase(rest.trim(), -1) {
            return Some(format_day(target, sub));
        }
    }

    for (prefix, allow_past) in [
        ("how many days left until ", false),
        ("how many days left till ", false),
        ("how many days until ", false),
        ("how many days till ", false),
        ("how many days to ", false),
        ("days left until ", false),
        ("days left till ", false),
        ("days until ", false),
        ("days till ", false),
        ("days to ", false),
        ("days since ", true),
    ] {
        if let Some(rest) = low.strip_prefix(prefix) {
            let target_days = parse_named_date(rest.trim(), ly, today_days, allow_past)?;
            let diff = target_days - today_days;
            let (ty, tm, td) = civil_from_days(target_days);
            let m_name = MONTHS[(tm as usize).saturating_sub(1).min(11)];
            let abs_d = diff.abs();
            let unit_w = |n: i64| if n == 1 { "day" } else { "days" };
            let title = if diff == 0 {
                "Today (0 days)".into()
            } else if allow_past {
                format!("{abs_d} {}", unit_w(abs_d))
            } else {
                format!("{diff} {}", unit_w(diff))
            };
            return Some(EvalMatch {
                kind: EvalKind::DateTime,
                title,
                subtitle: format!("{m_name} {td}, {ty} · {ty:04}-{tm:02}-{td:02}"),
                category: "Date & Time",
                copy_value: abs_d.to_string(),
                color: None,
            });
        }
    }

    None
}

pub(crate) fn parse_named_date(expr: &str, cur_year: i32, today_days: i64, allow_past: bool) -> Option<i64> {
    let low = expr.trim();
    if low.is_empty() {
        return None;
    }
    if low == "christmas" || low == "xmas" {
        let mut d = crate::fs::civil_days(cur_year, 12, 25);
        if !allow_past && d < today_days {
            d = crate::fs::civil_days(cur_year + 1, 12, 25);
        } else if allow_past && d > today_days {
            d = crate::fs::civil_days(cur_year - 1, 12, 25);
        }
        return Some(d);
    }
    if low == "new year" || low == "new years" || low == "new year's" {
        let mut d = crate::fs::civil_days(cur_year + 1, 1, 1);
        if allow_past {
            d = crate::fs::civil_days(cur_year, 1, 1);
        }
        return Some(d);
    }
    let iso_parts: Vec<&str> = low.split('-').collect();
    if iso_parts.len() == 3 {
        if let (Ok(y), Ok(m), Ok(d)) = (
            iso_parts[0].parse::<i32>(),
            iso_parts[1].parse::<u32>(),
            iso_parts[2].parse::<u32>(),
        ) {
            if (1..=12).contains(&m) && (1..=31).contains(&d) {
                let cd = crate::fs::civil_days(y, m, d);
                let (_, vm, vd) = civil_from_days(cd);
                if vm == m && vd == d {
                    return Some(cd);
                }
            }
        }
    }
    let toks: Vec<&str> = low.split_whitespace().collect();
    let parse_month = |tok: &str| -> Option<u32> {
        match tok.trim_end_matches('.') {
            "jan" | "january" => Some(1),
            "feb" | "february" => Some(2),
            "mar" | "march" => Some(3),
            "apr" | "april" => Some(4),
            "may" => Some(5),
            "jun" | "june" => Some(6),
            "jul" | "july" => Some(7),
            "aug" | "august" => Some(8),
            "sep" | "sept" | "september" => Some(9),
            "oct" | "october" => Some(10),
            "nov" | "november" => Some(11),
            "dec" | "december" => Some(12),
            _ => None,
        }
    };
    let parse_day_tok = |tok: &str| -> Option<u32> {
        let day_clean = tok
            .trim_end_matches(',')
            .trim_end_matches("st")
            .trim_end_matches("nd")
            .trim_end_matches("rd")
            .trim_end_matches("th");
        let day: u32 = day_clean.parse().ok()?;
        (1..=31).contains(&day).then_some(day)
    };
    let resolve_md = |m: u32, d: u32, year_opt: Option<i32>| -> Option<i64> {
        if let Some(y) = year_opt {
            let cd = crate::fs::civil_days(y, m, d);
            let (_, vm, vd) = civil_from_days(cd);
            return (vm == m && vd == d).then_some(cd);
        }
        let try_y = |y: i32| -> Option<i64> {
            let cd = crate::fs::civil_days(y, m, d);
            let (_, vm, vd) = civil_from_days(cd);
            (vm == m && vd == d).then_some(cd)
        };
        let mut cd = try_y(cur_year).or_else(|| try_y(cur_year + 1))?;
        if !allow_past && cd < today_days {
            cd = try_y(cur_year + 1).or_else(|| try_y(cur_year + 4))?;
        } else if allow_past && cd > today_days {
            cd = try_y(cur_year - 1).or_else(|| try_y(cur_year - 4))?;
        }
        Some(cd)
    };

    if toks.len() == 1 {
        let m = parse_month(toks[0])?;
        return resolve_md(m, 1, None);
    }
    if toks.len() == 2 {
        if let Some(m) = parse_month(toks[0]) {
            if let Ok(y) = toks[1].parse::<i32>() {
                if y >= 1000 {
                    return resolve_md(m, 1, Some(y));
                }
            }
            let d = parse_day_tok(toks[1])?;
            return resolve_md(m, d, None);
        }
        if let Some(m) = parse_month(toks[1]) {
            let d = parse_day_tok(toks[0])?;
            return resolve_md(m, d, None);
        }
        return None;
    }
    if toks.len() == 3 {
        if let Some(m) = parse_month(toks[0]) {
            let d = parse_day_tok(toks[1])?;
            let y: i32 = toks[2].parse().ok()?;
            return resolve_md(m, d, Some(y));
        }
        if toks[1] == "of" {
            if let Some(m) = parse_month(toks[2]) {
                let d = parse_day_tok(toks[0])?;
                return resolve_md(m, d, None);
            }
        }
        if let Some(m) = parse_month(toks[1]) {
            let d = parse_day_tok(toks[0])?;
            let y: i32 = toks[2].parse().ok()?;
            return resolve_md(m, d, Some(y));
        }
    }
    None
}

pub fn detect_shell_command(raw: &str) -> Option<ShellCommandSpec> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(rest) = trimmed.strip_prefix('>').or_else(|| trimmed.strip_prefix('$')) {
        let cmd = rest.trim();
        if cmd.is_empty() {
            return None;
        }
        let ps = looks_like_powershell_expr(cmd);
        return Some(ShellCommandSpec {
            shell: if ps { ShellKind::PowerShell } else { ShellKind::Auto },
            command: cmd.to_string(),
            display: cmd.to_string(),
            shell_label: if ps { "PowerShell" } else { "Shell" },
        });
    }

    let low = trimmed.to_ascii_lowercase();
    for p in ["cmd ", "cmd: "] {
        if low.starts_with(p) {
            let cmd = trimmed[p.len()..].trim();
            if !cmd.is_empty() {
                return Some(ShellCommandSpec {
                    shell: ShellKind::Cmd,
                    command: cmd.to_string(),
                    display: cmd.to_string(),
                    shell_label: "CMD",
                });
            }
        }
    }
    for p in ["pwsh ", "pwsh: ", "powershell ", "powershell: ", "ps ", "ps: "] {
        if low.starts_with(p) {
            let cmd = trimmed[p.len()..].trim();
            if !cmd.is_empty() {
                return Some(ShellCommandSpec {
                    shell: ShellKind::PowerShell,
                    command: cmd.to_string(),
                    display: cmd.to_string(),
                    shell_label: "PowerShell",
                });
            }
        }
    }

    let mut parts = trimmed.split_whitespace();
    let first = parts.next()?;
    let second = parts.next();
    let first_low = first.to_ascii_lowercase();
    let tool = first_low.strip_suffix(".exe").unwrap_or(&first_low);

    if first_low.contains('.') && !first_low.ends_with(".exe") {
        return None;
    }

    if is_powershell_verb_noun(tool) {
        return Some(ShellCommandSpec {
            shell: ShellKind::PowerShell,
            command: trimmed.to_string(),
            display: trimmed.to_string(),
            shell_label: "PowerShell",
        });
    }

    const STANDALONE_CLI: &[&str] = &[
        "ipconfig", "whoami", "hostname", "systeminfo", "tasklist", "getmac", "netstat",
        "nslookup", "tracert", "pathping", "arp", "route", "netsh", "winget", "choco", "scoop",
        "wsl", "git", "cargo", "rustc", "rustup", "npm", "npx", "pnpm", "yarn", "bun", "pip",
        "pip3", "uv", "pytest", "pytest3", "node", "deno", "python", "python3", "docker",
        "kubectl", "helm", "terraform", "ffmpeg", "ffprobe", "yt-dlp", "adb", "fastboot", "gh",
        "curl", "ssh", "scp", "ping", "dotnet", "cmake", "ninja", "msbuild", "taskkill",
        "sc", "reg", "wmic", "pnputil", "bcdedit", "sfc", "dism", "chkdsk", "diskpart",
        "gpupdate", "gpresult", "quser", "qwinsta",
    ];
    if STANDALONE_CLI.contains(&tool) {
        let shell = if looks_like_powershell_expr(trimmed) {
            ShellKind::PowerShell
        } else {
            ShellKind::Cmd
        };
        return Some(ShellCommandSpec {
            shell,
            command: trimmed.to_string(),
            display: trimmed.to_string(),
            shell_label: if shell == ShellKind::PowerShell {
                "PowerShell"
            } else {
                "CMD"
            },
        });
    }

    if let Some(arg1) = second {
        let arg1_low = arg1.to_ascii_lowercase();
        let multi_word_ok = match tool {
            "dir" | "tree" | "where" | "echo" | "ver" => true,
            "go" => matches!(
                arg1_low.as_str(),
                "version" | "test" | "build" | "run" | "mod" | "env" | "get" | "list" | "doc"
                    | "fmt" | "vet"
            ),
            "py" => arg1.starts_with('-') || arg1.ends_with(".py"),
            "az" | "aws" | "gcloud" => !arg1_low.contains("in "),
            _ => false,
        };
        if multi_word_ok {
            return Some(ShellCommandSpec {
                shell: ShellKind::Cmd,
                command: trimmed.to_string(),
                display: trimmed.to_string(),
                shell_label: "CMD",
            });
        }
    }

    None
}

fn looks_like_powershell_expr(cmd: &str) -> bool {
    let low = cmd.to_ascii_lowercase();
    let first = low.split_whitespace().next().unwrap_or("");
    is_powershell_verb_noun(first)
        || low.contains("$env:")
        || low.contains("| select-")
        || low.contains("| where-")
        || low.contains("| format-")
        || low.contains("| sort-")
}

fn is_powershell_verb_noun(tok: &str) -> bool {
    for prefix in [
        "get-", "set-", "new-", "remove-", "test-", "resolve-", "invoke-", "start-", "stop-",
        "restart-", "measure-", "select-", "where-", "format-", "export-", "import-",
    ] {
        if let Some(rest) = tok.strip_prefix(prefix) {
            return rest.len() >= 2 && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        }
    }
    false
}

pub(crate) fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = y + if m <= 2 { 1 } else { 0 };
    (yr as i32, m as u32, d as u32)
}

pub(crate) fn weekday_from_days(days: i64) -> usize {
    (days + 4).rem_euclid(7) as usize
}

fn nth_sunday_day(year: i32, month: u32, nth: i64) -> u32 {
    let first_dow = weekday_from_days(crate::fs::civil_days(year, month, 1));
    let first_sun = 1 + ((7 - first_dow) % 7) as i64;
    (first_sun + (nth - 1) * 7) as u32
}

fn last_sunday_day(year: i32, month: u32) -> u32 {
    let next_m = if month == 12 { 1 } else { month + 1 };
    let next_y = if month == 12 { year + 1 } else { year };
    let last_day = crate::fs::civil_days(next_y, next_m, 1) - 1;
    let dow = weekday_from_days(last_day) as i64;
    let (_, _, d) = civil_from_days(last_day - dow);
    d
}

fn is_us_dst(utc_secs: u64) -> bool {
    let days = (utc_secs / 86_400) as i64;
    let (y, m, d) = civil_from_days(days);
    if m < 3 || m > 11 {
        return false;
    }
    if m > 3 && m < 11 {
        return true;
    }
    if m == 3 {
        d >= nth_sunday_day(y, 3, 2)
    } else {
        d < nth_sunday_day(y, 11, 1)
    }
}

fn is_eu_dst(utc_secs: u64) -> bool {
    let days = (utc_secs / 86_400) as i64;
    let (y, m, d) = civil_from_days(days);
    if m < 3 || m > 10 {
        return false;
    }
    if m > 3 && m < 10 {
        return true;
    }
    if m == 3 {
        d >= last_sunday_day(y, 3)
    } else {
        d < last_sunday_day(y, 10)
    }
}

fn is_au_dst(utc_secs: u64) -> bool {
    let days = (utc_secs / 86_400) as i64;
    let (y, m, d) = civil_from_days(days);
    if m > 10 || m < 4 {
        return true;
    }
    if m > 4 && m < 10 {
        return false;
    }
    if m == 10 {
        d >= nth_sunday_day(y, 10, 1)
    } else {
        d < nth_sunday_day(y, 4, 1)
    }
}

pub(crate) fn local_tz_offset_mins(utc_secs: u64) -> i32 {
    let (ly, lm, ld, lh, lmin, _) = crate::fs::format_local_date_parts(utc_secs);
    let local_total = crate::fs::civil_days(ly as i32, lm as u32, ld as u32) * 1440
        + lh as i64 * 60
        + lmin as i64;
    let utc_total = (utc_secs / 60) as i64;
    (local_total - utc_total).clamp(-720, 840) as i32
}

fn format_utc_offset(mins: i32) -> String {
    let sign = if mins >= 0 { '+' } else { '-' };
    let abs = mins.abs();
    let h = abs / 60;
    let m = abs % 60;
    if m == 0 {
        format!("UTC{sign}{h}")
    } else {
        format!("UTC{sign}{h}:{m:02}")
    }
}

fn resolve_timezone(token: &str, utc_secs: u64) -> Option<(String, &'static str, i32)> {
    let low = token.trim().to_ascii_lowercase();
    if low.is_empty() {
        return None;
    }
    if let Some(rest) = low.strip_prefix("utc").or_else(|| low.strip_prefix("gmt")) {
        if rest.is_empty() {
            return Some(("UTC".into(), "UTC", 0));
        }
        let sign = if rest.starts_with('+') {
            1
        } else if rest.starts_with('-') {
            -1
        } else {
            return None;
        };
        let off = &rest[1..];
        let (h, m) = if let Some((hs, ms)) = off.split_once(':') {
            (hs.parse::<i32>().ok()?, ms.parse::<i32>().ok()?)
        } else {
            (off.parse::<i32>().ok()?, 0)
        };
        if h > 14 || m >= 60 {
            return None;
        }
        let mins = sign * (h * 60 + m);
        let lbl = format_utc_offset(mins);
        return Some((lbl, "UTC", mins));
    }

    let us_dst = is_us_dst(utc_secs);
    let eu_dst = is_eu_dst(utc_secs);
    let au_dst = is_au_dst(utc_secs);

    let hit: (&str, &str, i32) = match low.as_str() {
        "dubai" | "uae" | "abu dhabi" | "abudhabi" | "sharjah" => ("Dubai", "GST", 4 * 60),
        "gst" => ("Dubai (GST)", "GST", 4 * 60),
        "muscat" | "oman" => ("Muscat", "GST", 4 * 60),
        "riyadh" | "saudi" | "saudi arabia" | "jeddah" | "ksa" => ("Riyadh", "AST", 3 * 60),
        "doha" | "qatar" => ("Doha", "AST", 3 * 60),
        "kuwait" => ("Kuwait", "AST", 3 * 60),
        "bahrain" | "manama" => ("Bahrain", "AST", 3 * 60),
        "ist" => ("India (IST)", "IST", 5 * 60 + 30),
        "india" | "mumbai" | "delhi" | "new delhi" | "bangalore" | "bengaluru" | "chennai"
        | "hyderabad" | "kolkata" | "pune" | "ahmedabad" => ("India", "IST", 5 * 60 + 30),
        "colombo" | "sri lanka" => ("Colombo", "IST", 5 * 60 + 30),
        "kathmandu" | "nepal" | "npt" => ("Kathmandu", "NPT", 5 * 60 + 45),
        "karachi" | "lahore" | "islamabad" | "pakistan" | "pkt" => ("Karachi", "PKT", 5 * 60),
        "dhaka" | "bangladesh" | "bdt" => ("Dhaka", "BDT", 6 * 60),
        "bangkok" | "thailand" | "vietnam" | "hanoi" | "jakarta" | "indonesia" | "ict" => ("Bangkok", "ICT", 7 * 60),
        "singapore" | "sgt" => ("Singapore", "SGT", 8 * 60),
        "kuala lumpur" | "malaysia" | "myt" => ("Kuala Lumpur", "MYT", 8 * 60),
        "hong kong" | "hongkong" | "hkt" => ("Hong Kong", "HKT", 8 * 60),
        "beijing" | "shanghai" | "china" => ("China", "CST", 8 * 60),
        "taipei" | "taiwan" => ("Taipei", "CST", 8 * 60),
        "manila" | "philippines" | "pht" => ("Manila", "PHT", 8 * 60),
        "tokyo" | "japan" | "osaka" | "jst" => ("Tokyo", "JST", 9 * 60),
        "seoul" | "korea" | "south korea" | "kst" => ("Seoul", "KST", 9 * 60),
        "sydney" | "melbourne" | "australia" | "brisbane" => {
            if au_dst && low != "brisbane" {
                ("Sydney", "AEDT", 11 * 60)
            } else {
                ("Sydney", "AEST", 10 * 60)
            }
        }
        "aest" => ("Sydney (AEST)", "AEST", 10 * 60),
        "aedt" => ("Sydney (AEDT)", "AEDT", 11 * 60),
        "auckland" | "nz" | "new zealand" => {
            if au_dst { ("Auckland", "NZDT", 13 * 60) } else { ("Auckland", "NZST", 12 * 60) }
        }
        "nzst" => ("Auckland (NZST)", "NZST", 12 * 60),
        "nzdt" => ("Auckland (NZDT)", "NZDT", 13 * 60),
        "london" | "uk" | "england" | "britain" | "great britain" | "dublin" | "ireland" | "lisbon" => {
            if eu_dst { ("London", "BST", 60) } else { ("London", "GMT", 0) }
        }
        "bst" => ("London (BST)", "BST", 60),
        "paris" | "france" | "berlin" | "germany" | "frankfurt" | "munich" | "amsterdam"
        | "netherlands" | "rome" | "italy" | "madrid" | "spain" | "barcelona" | "zurich"
        | "switzerland" | "vienna" | "austria" | "brussels" | "belgium" | "prague" | "warsaw"
        | "poland" | "stockholm" | "sweden" | "norway" | "denmark" => {
            if eu_dst { ("Central Europe", "CEST", 2 * 60) } else { ("Central Europe", "CET", 60) }
        }
        "cet" => ("Central Europe (CET)", "CET", 60),
        "cest" => ("Central Europe (CEST)", "CEST", 2 * 60),
        "athens" | "greece" | "bucharest" | "helsinki" | "finland" | "kyiv" | "ukraine" => {
            if eu_dst { ("Eastern Europe", "EEST", 3 * 60) } else { ("Eastern Europe", "EET", 2 * 60) }
        }
        "eet" => ("Eastern Europe (EET)", "EET", 2 * 60),
        "eest" => ("Eastern Europe (EEST)", "EEST", 3 * 60),
        "istanbul" | "turkey" | "trt" => ("Istanbul", "TRT", 3 * 60),
        "moscow" | "russia" | "msk" => ("Moscow", "MSK", 3 * 60),
        "cairo" | "egypt" => ("Cairo", "EET", 2 * 60),
        "johannesburg" | "south africa" | "sast" => ("Johannesburg", "SAST", 2 * 60),
        "usa" | "us" | "america" | "united states" => {
            if us_dst { ("USA (ET)", "EDT", -4 * 60) } else { ("USA (ET)", "EST", -5 * 60) }
        }
        "canada" => {
            if us_dst { ("Canada (ET)", "EDT", -4 * 60) } else { ("Canada (ET)", "EST", -5 * 60) }
        }
        "new york" | "nyc" | "boston" | "miami" | "atlanta" | "washington" | "dc" | "toronto" | "et" => {
            if us_dst { ("New York", "EDT", -4 * 60) } else { ("New York", "EST", -5 * 60) }
        }
        "est" => ("US Eastern (EST)", "EST", -5 * 60),
        "edt" => ("US Eastern (EDT)", "EDT", -4 * 60),
        "chicago" | "dallas" | "houston" | "austin" | "mexico city" | "ct" => {
            if us_dst { ("Chicago", "CDT", -5 * 60) } else { ("Chicago", "CST", -6 * 60) }
        }
        "cst" => ("US Central (CST)", "CST", -6 * 60),
        "cdt" => ("US Central (CDT)", "CDT", -5 * 60),
        "denver" | "salt lake" | "mt" => {
            if us_dst { ("Denver", "MDT", -6 * 60) } else { ("Denver", "MST", -7 * 60) }
        }
        "phoenix" | "arizona" => ("Phoenix", "MST", -7 * 60),
        "mst" => ("US Mountain (MST)", "MST", -7 * 60),
        "mdt" => ("US Mountain (MDT)", "MDT", -6 * 60),
        "los angeles" | "la" | "san francisco" | "sf" | "seattle" | "vancouver" | "california" | "pt" => {
            if us_dst { ("Los Angeles", "PDT", -7 * 60) } else { ("Los Angeles", "PST", -8 * 60) }
        }
        "pst" => ("US Pacific (PST)", "PST", -8 * 60),
        "pdt" => ("US Pacific (PDT)", "PDT", -7 * 60),
        "anchorage" | "alaska" | "akst" => ("Anchorage", "AKST", -9 * 60),
        "honolulu" | "hawaii" | "hst" => ("Honolulu", "HST", -10 * 60),
        "sao paulo" | "brazil" | "rio" | "brt" => ("Sao Paulo", "BRT", -3 * 60),
        "buenos aires" | "argentina" | "art" => ("Buenos Aires", "ART", -3 * 60),
        "z" | "zulu" => ("UTC", "UTC", 0),
        _ => return None,
    };
    Some((hit.0.to_string(), hit.1, hit.2))
}

fn parse_clock_time(s: &str) -> Option<(u32, u32)> {
    let low = s.trim().to_ascii_lowercase();
    let (body, ampm) = if let Some(b) = low.strip_suffix("am") {
        (b.trim(), Some(false))
    } else if let Some(b) = low.strip_suffix("pm") {
        (b.trim(), Some(true))
    } else {
        (low.as_str(), None)
    };
    let (h, m) = if let Some((hs, ms)) = body.split_once(':') {
        if hs.is_empty() || ms.len() != 2 || !ms.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        (hs.parse::<u32>().ok()?, ms.parse::<u32>().ok()?)
    } else if ampm.is_some() && !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit()) {
        (body.parse::<u32>().ok()?, 0)
    } else {
        return None;
    };
    if m >= 60 {
        return None;
    }
    match ampm {
        Some(is_pm) => {
            if h < 1 || h > 12 {
                return None;
            }
            let h24 = match (h, is_pm) {
                (12, false) => 0,
                (12, true) => 12,
                (_, true) => h + 12,
                (_, false) => h,
            };
            Some((h24, m))
        }
        None => {
            if h > 23 {
                return None;
            }
            Some((h, m))
        }
    }
}

pub(crate) fn format_clock_12_and_24(total_mins_in_day: i32) -> (String, String) {
    let m = total_mins_in_day.rem_euclid(1440);
    let h24 = m / 60;
    let min = m % 60;
    let ampm = if h24 >= 12 { "PM" } else { "AM" };
    let h12 = match h24 % 12 {
        0 => 12,
        x => x,
    };
    (format!("{h12}:{min:02} {ampm}"), format!("{h24:02}:{min:02}"))
}

fn format_offset_delta(delta_mins: i32, ref_label: &str) -> String {
    if delta_mins == 0 {
        return format!("Same time as {ref_label}");
    }
    let sign = if delta_mins > 0 { '+' } else { '-' };
    let abs = delta_mins.abs();
    let h = abs / 60;
    let m = abs % 60;
    if m == 0 {
        format!("{sign}{h}h vs {ref_label}")
    } else {
        format!("{sign}{h}h {m:02}m vs {ref_label}")
    }
}

pub(crate) fn parse_clock_or_named(s: &str) -> Option<(u32, u32)> {
    let low = s.trim().to_ascii_lowercase();
    match low.as_str() {
        "midnight" => Some((0, 0)),
        "noon" | "midday" => Some((12, 0)),
        _ => parse_clock_time(s),
    }
}

fn try_time_until_at(raw: &str, utc_secs: u64) -> Option<EvalMatch> {
    let trimmed = strip_convert_prefix(raw).trim_end_matches('?').trim();
    let low = trimmed.to_ascii_lowercase();
    let rest = [
        "how much time until ",
        "how much time till ",
        "how long until ",
        "how long till ",
        "time left until ",
        "time left till ",
        "time until ",
        "time till ",
        "time to ",
        "countdown to ",
    ]
    .iter()
    .find_map(|p| low.strip_prefix(p).map(|_| trimmed[p.len()..].trim()))?;

    if rest.is_empty() {
        return None;
    }

    let (hh, mm, tz_tail) = if let Some(hm) = parse_clock_or_named(rest) {
        (hm.0, hm.1, "")
    } else if let Some((tok1, after1)) = rest.split_once(|c: char| c.is_whitespace()) {
        let after1 = after1.trim_start();
        if let Some((tok2, after2)) = after1.split_once(|c: char| c.is_whitespace()) {
            let combined = format!("{tok1} {tok2}");
            if let Some(hm) = parse_clock_or_named(&combined) {
                (hm.0, hm.1, after2.trim_start())
            } else if let Some(hm) = parse_clock_or_named(tok1) {
                (hm.0, hm.1, after1)
            } else {
                return None;
            }
        } else if let Some(hm) = parse_clock_or_named(tok1) {
            (hm.0, hm.1, after1)
        } else {
            return None;
        }
    } else {
        return None;
    };

    let tz_clean = {
        let tl = tz_tail.to_ascii_lowercase();
        if tl.starts_with("in ") || tl.starts_with("at ") {
            tz_tail[3..].trim()
        } else if tl.starts_with("@ ") {
            tz_tail[2..].trim()
        } else {
            tz_tail.trim()
        }
    };

    let local_off = local_tz_offset_mins(utc_secs);
    let (zone_name, zone_abbr, off_mins, is_local) = if tz_clean.is_empty() {
        ("Local".to_string(), "Local", local_off, true)
    } else {
        let (n, a, o) = resolve_timezone(tz_clean, utc_secs)?;
        (n, a, o, false)
    };

    let zone_now_secs = (utc_secs as i64 + (off_mins as i64) * 60).max(0);
    let cur_sec_day = zone_now_secs.rem_euclid(86_400);
    let wanted_sec_day = (hh as i64) * 3600 + (mm as i64) * 60;
    let mut diff_secs = wanted_sec_day - cur_sec_day;
    let tomorrow = diff_secs < 0;
    if diff_secs < 0 {
        diff_secs += 86_400;
    }

    let (target_12, target_24) = format_clock_12_and_24((hh * 60 + mm) as i32);
    let (cur_12, _) = format_clock_12_and_24((cur_sec_day / 60) as i32);
    let dur = if diff_secs == 0 {
        "Now (0 min)".to_string()
    } else {
        let total_mins = (diff_secs + 59) / 60;
        let hrs = total_mins / 60;
        let mins = total_mins % 60;
        if diff_secs < 60 {
            format!("{diff_secs} sec")
        } else if hrs > 0 && mins > 0 {
            format!("{hrs} hr {mins} min")
        } else if hrs > 0 {
            format!("{hrs} hr")
        } else {
            format!("{mins} min")
        }
    };

    let day_note = if tomorrow { ", tomorrow" } else { "" };
    let subtitle = if is_local {
        format!("Until {target_12} Local ({target_24}{day_note}) · Currently {cur_12}")
    } else {
        let local_target_mins = ((hh as i32 * 60 + mm as i32) + (local_off - off_mins)).rem_euclid(1440);
        let (loc_12, _) = format_clock_12_and_24(local_target_mins);
        format!("Until {target_12} {zone_abbr} ({zone_name}{day_note}) · Currently {cur_12} {zone_abbr} · {loc_12} Local")
    };

    Some(EvalMatch {
        kind: EvalKind::DateTime,
        title: format!("= {dur}"),
        subtitle,
        category: "Time",
        copy_value: dur,
        color: None,
    })
}

fn try_world_time(raw: &str) -> Option<EvalMatch> {
    let utc_secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    try_world_time_at(raw, utc_secs)
}

fn try_world_time_at(raw: &str, utc_secs: u64) -> Option<EvalMatch> {
    const MONTHS: &[&str] = &["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    const WDAYS: &[&str] = &["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

    let trimmed = strip_convert_prefix(raw).trim_end_matches('?').trim();
    let low = trimmed.to_ascii_lowercase();

    if let Some(m) = try_time_until_at(trimmed, utc_secs) {
        return Some(m);
    }

    for prefix in [
        "what time is it in ",
        "what's the time in ",
        "whats the time in ",
        "current time in ",
        "what time in ",
        "time right now in ",
        "time now in ",
        "time in ",
        "time at ",
    ] {
        if low.starts_with(prefix) {
            let zone_str = trimmed[prefix.len()..].trim();
            let (name, abbr, off_mins) = resolve_timezone(zone_str, utc_secs)?;
            let target_secs = (utc_secs as i64 + (off_mins as i64) * 60).max(0);
            let days = target_secs / 86_400;
            let secs_day = (target_secs % 86_400) as i32;
            let (_, m, d) = civil_from_days(days);
            let wd = weekday_from_days(days);
            let (t12, t24) = format_clock_12_and_24(secs_day / 60);
            let local_off = local_tz_offset_mins(utc_secs);
            let diff_txt = format_offset_delta(off_mins - local_off, "local");
            let date_lbl = format!(
                "{}, {} {}",
                WDAYS[wd],
                MONTHS[(m.saturating_sub(1) as usize).min(11)],
                d
            );
            return Some(EvalMatch {
                kind: EvalKind::DateTime,
                title: format!("{t12} {abbr}"),
                subtitle: format!("{name} ({}) · {t24} · {date_lbl} · {diff_txt}", format_utc_offset(off_mins)),
                category: "Time",
                copy_value: format!("{t12} {abbr}"),
                color: None,
            });
        }
    }

    let (lhs, rhs) = split_conversion_sides(trimmed)?;
    let (to_name, to_abbr, to_off) = resolve_timezone(rhs, utc_secs)?;

    let (h, m, from_name, from_abbr, from_off) = if let Some((hh, mm)) = parse_clock_time(lhs) {
        let local_off = local_tz_offset_mins(utc_secs);
        (hh, mm, "Local".to_string(), "Local", local_off)
    } else if let Some((tok1, rest1)) = lhs.split_once(|c: char| c.is_whitespace()) {
        let rest1 = rest1.trim_start();
        let (hh, mm, zone_part) = if let Some((hh, mm)) = parse_clock_time(tok1) {
            (hh, mm, rest1)
        } else if let Some((tok2, rest2)) = rest1.split_once(|c: char| c.is_whitespace()) {
            let combined = format!("{tok1} {tok2}");
            let Some((hh, mm)) = parse_clock_time(&combined) else {
                return None;
            };
            (hh, mm, rest2.trim_start())
        } else {
            return None;
        };
        let (fnm, fab, foff) = resolve_timezone(zone_part, utc_secs)?;
        (hh, mm, fnm, fab, foff)
    } else {
        return None;
    };

    let src_mins = h as i32 * 60 + m as i32;
    let delta = to_off - from_off;
    let dst_raw = src_mins + delta;
    let day_shift = dst_raw.div_euclid(1440);
    let (dst_12, dst_24) = format_clock_12_and_24(dst_raw);
    let (src_12, _) = format_clock_12_and_24(src_mins);
    let day_tag = match day_shift {
        0 => "",
        1 => " (next day)",
        -1 => " (prev day)",
        n if n > 1 => " (+days)",
        _ => " (-days)",
    };
    let diff_lbl = format_offset_delta(delta, from_abbr);

    Some(EvalMatch {
        kind: EvalKind::DateTime,
        title: format!("{dst_12} {to_abbr}{day_tag}"),
        subtitle: format!("{src_12} {from_abbr} ({from_name}) = {dst_12} {to_abbr} ({to_name}) · {dst_24} · {diff_lbl}"),
        category: "Time",
        copy_value: format!("{dst_12} {to_abbr}"),
        color: None,
    })
}

pub fn new_uuid_v4() -> String {
    let mut b = [0u8; 16];
    let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let c = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let pid = std::process::id() as u128;
    let mut x = t ^ (c as u128).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (pid << 48);
    for chunk in b.chunks_mut(8) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let v = (x as u64).to_le_bytes();
        chunk.copy_from_slice(&v[..chunk.len()]);
    }
    b[6] = (b[6] & 0x0F) | 0x40;
    b[8] = (b[8] & 0x3F) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

fn generate_password(len: usize) -> String {
    const CHARS: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789!@#$%&*-_";
    let mut x = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0x5555_5555);
    static CTR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(7);
    x ^= CTR.fetch_add(1, std::sync::atomic::Ordering::Relaxed).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push(CHARS[(x as usize) % CHARS.len()] as char);
    }
    out
}

fn try_percentage_phrase(raw: &str) -> Option<EvalMatch> {
    let low = raw.trim().to_ascii_lowercase();
    if let Some(pos) = low.find("% of ") {
        let pct = eval_math_expr(low[..pos].trim())?;
        let base = eval_math_expr(low[pos + 5..].trim())?;
        let res = (pct * 0.01) * base;
        let out = format_number_clean(res);
        return Some(EvalMatch {
            kind: EvalKind::Calculation,
            title: format!("= {out}"),
            subtitle: format!("{}% of {} = {out}", format_number_clean(pct), format_number_clean(base)),
            category: "Calculator",
            copy_value: out,
            color: None,
        });
    }
    for (op, sign) in [('+', 1.0_f64), ('-', -1.0_f64)] {
        if let Some(pos) = low.rfind(op) {
            let lhs = low[..pos].trim();
            let rhs = low[pos + 1..].trim();
            if let Some(pct_str) = rhs.strip_suffix('%') {
                let base = eval_math_expr(lhs)?;
                let pct = eval_math_expr(pct_str)?;
                let res = base * (1.0 + sign * pct * 0.01);
                let out = format_number_clean(res);
                return Some(EvalMatch {
                    kind: EvalKind::Calculation,
                    title: format!("= {out}"),
                    subtitle: format!("{} {op} {}% = {out}", format_number_clean(base), format_number_clean(pct)),
                    category: "Calculator",
                    copy_value: out,
                    color: None,
                });
            }
        }
    }
    None
}

struct MathParser<'a> {
    src: &'a [u8],
    pos: usize,
    depth: u8,
}

impl<'a> MathParser<'a> {
    fn new(s: &'a str) -> Self {
        Self { src: s.as_bytes(), pos: 0, depth: 0 }
    }

    fn enter(&mut self) -> Option<()> {
        if self.depth >= 64 {
            return None;
        }
        self.depth += 1;
        Some(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn skip_ws(&mut self) {
        while self.pos < self.src.len() && self.src[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.src.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut lhs = self.parse_term()?;
        while let Some(op) = self.peek() {
            match op {
                b'+' => {
                    self.pos += 1;
                    lhs += self.parse_term()?;
                }
                b'-' => {
                    self.pos += 1;
                    lhs -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut lhs = self.parse_power()?;
        while let Some(op) = self.peek() {
            match op {
                b'*' => {
                    self.pos += 1;
                    lhs *= self.parse_power()?;
                }
                b'/' => {
                    self.pos += 1;
                    let r = self.parse_power()?;
                    if r == 0.0 {
                        return None;
                    }
                    lhs /= r;
                }
                b'%' => {
                    self.pos += 1;
                    let r = self.parse_power()?;
                    if r == 0.0 {
                        return None;
                    }
                    lhs %= r;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_unary()?;
        if self.peek() == Some(b'^') {
            self.enter()?;
            self.pos += 1;
            let exp = self.parse_power();
            self.leave();
            return Some(base.powf(exp?));
        }
        Some(base)
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek()? {
            b'-' => {
                self.enter()?;
                self.pos += 1;
                let v = self.parse_unary();
                self.leave();
                Some(-v?)
            }
            b'+' => {
                self.enter()?;
                self.pos += 1;
                let v = self.parse_unary();
                self.leave();
                v
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        match self.peek()? {
            b'(' => {
                self.enter()?;
                self.pos += 1;
                let v = self.parse_expr();
                self.leave();
                let v = v?;
                if self.peek() != Some(b')') {
                    return None;
                }
                self.pos += 1;
                Some(v)
            }
            c if c.is_ascii_digit() || c == b'.' => {
                let start = self.pos;
                if self.src.get(start..start + 2) == Some(b"0x") || self.src.get(start..start + 2) == Some(b"0X") {
                    self.pos += 2;
                    let hstart = self.pos;
                    while self.pos < self.src.len() && self.src[self.pos].is_ascii_hexdigit() {
                        self.pos += 1;
                    }
                    let hex_s = std::str::from_utf8(&self.src[hstart..self.pos]).ok()?;
                    return u64::from_str_radix(hex_s, 16).ok().map(|n| n as f64);
                }
                if self.src.get(start..start + 2) == Some(b"0b") || self.src.get(start..start + 2) == Some(b"0B") {
                    self.pos += 2;
                    let bstart = self.pos;
                    while self.pos < self.src.len() && matches!(self.src[self.pos], b'0' | b'1') {
                        self.pos += 1;
                    }
                    let bin_s = std::str::from_utf8(&self.src[bstart..self.pos]).ok()?;
                    return u64::from_str_radix(bin_s, 2).ok().map(|n| n as f64);
                }
                while self.pos < self.src.len()
                    && (self.src[self.pos].is_ascii_digit() || self.src[self.pos] == b'.' || self.src[self.pos] == b'_')
                {
                    self.pos += 1;
                }
                let raw = std::str::from_utf8(&self.src[start..self.pos]).ok()?.replace('_', "");
                raw.parse::<f64>().ok()
            }
            c if c.is_ascii_alphabetic() => {
                let start = self.pos;
                while self.pos < self.src.len() && self.src[self.pos].is_ascii_alphanumeric() {
                    self.pos += 1;
                }
                let ident = std::str::from_utf8(&self.src[start..self.pos]).ok()?.to_ascii_lowercase();
                if self.peek() == Some(b'(') {
                    self.enter()?;
                    self.pos += 1;
                    let arg = self.parse_expr();
                    self.leave();
                    let arg = arg?;
                    if self.peek() != Some(b')') {
                        return None;
                    }
                    self.pos += 1;
                    match ident.as_str() {
                        "sqrt" => (arg >= 0.0).then(|| arg.sqrt()),
                        "cbrt" => Some(arg.cbrt()),
                        "abs" => Some(arg.abs()),
                        "sin" => Some(arg.sin()),
                        "cos" => Some(arg.cos()),
                        "tan" => Some(arg.tan()),
                        "ln" => (arg > 0.0).then(|| arg.ln()),
                        "log" | "log10" => (arg > 0.0).then(|| arg.log10()),
                        "log2" => (arg > 0.0).then(|| arg.log2()),
                        "floor" => Some(arg.floor()),
                        "ceil" => Some(arg.ceil()),
                        "round" => Some(arg.round()),
                        _ => None,
                    }
                } else {
                    match ident.as_str() {
                        "pi" => Some(std::f64::consts::PI),
                        "e" => Some(std::f64::consts::E),
                        _ => None,
                    }
                }
            }
            _ => None,
        }
    }
}

pub fn eval_math_expr(input: &str) -> Option<f64> {
    let clean = input.trim().trim_end_matches('=').trim();
    if clean.is_empty() {
        return None;
    }
    let mut parser = MathParser::new(clean);
    let val = parser.parse_expr()?;
    if parser.peek().is_some() || !val.is_finite() {
        return None;
    }
    Some(val)
}

fn try_math_display(raw: &str) -> Option<EvalMatch> {
    let t = raw.trim();
    let has_op = t.contains('+')
        || t.contains('-')
        || t.contains('*')
        || t.contains('/')
        || t.contains('^')
        || t.contains('%')
        || t.contains('(')
        || t.starts_with("0x")
        || t.starts_with("0b");
    if !has_op {
        return None;
    }
    let val = eval_math_expr(t)?;
    let out = format_number_clean(val);
    Some(EvalMatch {
        kind: EvalKind::Calculation,
        title: format!("= {out}"),
        subtitle: format!("{t} = {out}"),
        category: "Calculator",
        copy_value: out,
        color: None,
    })
}

pub fn evaluate_instant_with_fx(query: &str, fx: &FxRates) -> Option<EvalMatch> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    if let Some(m) = try_unit_conversion(q) {
        return Some(m);
    }
    if let Some(m) = try_rate_calculation(q) {
        return Some(m);
    }
    if let Some(m) = try_currency_conversion(q, fx) {
        return Some(m);
    }
    if let Some(m) = try_color(q) {
        return Some(m);
    }
    if let Some(m) = try_datetime_or_util(q) {
        return Some(m);
    }
    if let Some(m) = try_percentage_phrase(q) {
        return Some(m);
    }
    try_math_display(q)
}

pub fn evaluate_instant(query: &str) -> Option<EvalMatch> {
    evaluate_instant_with_fx(query, &FxRates::baseline())
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        }
    }
    out
}

pub fn looks_like_url(q: &str) -> Option<String> {
    let t = q.trim();
    if t.contains(' ') || t.len() < 4 {
        return None;
    }
    let low = t.to_ascii_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") {
        return Some(t.to_string());
    }
    let host = t.split_once('/').map(|(h, _)| h).unwrap_or(t);
    if host.starts_with("localhost:") {
        return Some(format!("http://{t}"));
    }
    if let Some((_, tld)) = host.rsplit_once('.') {
        const TLDS: &[&str] = &[
            "com", "org", "net", "io", "dev", "app", "ai", "co", "me", "gg", "tv", "edu", "gov",
            "uk", "de", "fr", "jp", "in", "us", "ca", "au", "xyz", "info", "biz", "sh", "cloud",
        ];
        if TLDS.contains(&tld.to_ascii_lowercase().as_str()) {
            return Some(format!("https://{t}"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_units_accurately() {
        let m = evaluate_instant("88kg in lb").expect("conversion");
        assert_eq!(m.kind, EvalKind::Conversion);
        assert_eq!(m.title, "= 194.0068 lbs");
        assert_eq!(m.subtitle, "88 kg = 194.0068 lbs");

        let cu = evaluate_instant("convert 88kg in lb").expect("convert unit");
        assert_eq!(cu.title, "= 194.0068 lbs");

        let t = evaluate_instant("100 c to f").expect("temp conversion");
        assert_eq!(t.title, "= 212 °F");

        let tk = evaluate_instant("300k in c").expect("kelvin not false k");
        assert_eq!(tk.title, "= 26.85 °C");

        let d = evaluate_instant("2.5 gb in mb").expect("data conversion");
        assert_eq!(d.title, "= 2500 MB");

        let dr = evaluate_instant("100 Mbps in MB/s").expect("datarate conversion");
        assert_eq!(dr.title, "= 12.5 MB/s");
    }

    #[test]
    fn converts_rates_speeds_and_travel_time_without_false_positives() {
        let s1 = evaluate_instant("90km in 10 mins").expect("90km in 10 mins");
        assert_eq!(s1.kind, EvalKind::Conversion);
        assert_eq!(s1.category, "Speed & Pace");
        assert_eq!(s1.title, "= 540 km/h");
        assert!(s1.subtitle.contains("150 m/s"));
        assert!(s1.subtitle.contains("mph"));

        let s2 = evaluate_instant("90km in 10 mins in mph").expect("90km in 10 mins in mph");
        assert_eq!(s2.title, "= 335.5404 mph");

        let s3 = evaluate_instant("100m in 10s").expect("100m in 10s");
        assert_eq!(s3.title, "= 10 m/s");
        assert!(s3.subtitle.contains("36 km/h"));

        let s4 = evaluate_instant("42.195 km in 2h 10m").expect("compound duration speed");
        assert_eq!(s4.category, "Speed & Pace");
        assert!(s4.title.ends_with(" km/h"));

        let p1 = evaluate_instant("5km in 25 mins in min/km").expect("pace conversion");
        assert_eq!(p1.title, "= 5:00 min/km");

        let d1 = evaluate_instant("10 GB in 2 mins").expect("throughput");
        assert_eq!(d1.category, "Throughput");
        assert!(d1.title.contains("MB/s"));

        let d2 = evaluate_instant("10 GB in 2 mins in Mbps").expect("throughput mbps");
        assert_eq!(d2.title, "= 666.6667 Mbps");

        let t1 = evaluate_instant("90km at 60km/h").expect("travel time");
        assert_eq!(t1.title, "= 1 hr 30 min");

        let dist = evaluate_instant("10 mins at 90km/h").expect("distance at speed");
        assert_eq!(dist.title, "= 15 km");

        let dl = evaluate_instant("10 GB at 100 Mbps").expect("download time");
        assert_eq!(dl.title, "= 13 min 20 sec");

        assert!(evaluate_instant("report in 10 mins").is_none());
        assert!(evaluate_instant("90km in dubai").is_none());
        assert!(evaluate_instant("90km in 0 mins").is_none());
        assert!(evaluate_instant("meet at 10km").is_none());
    }

    #[test]
    fn converts_currency_and_avoids_false_positives() {
        let fx = FxRates::baseline();
        let c1 = evaluate_instant_with_fx("convert 30k usd in inr", &fx).expect("fx 30k usd");
        assert_eq!(c1.kind, EvalKind::Currency);
        assert_eq!(c1.category, "Currency");
        assert_eq!(c1.title, "= 2,788,500 INR");
        assert_eq!(c1.copy_value, "2788500");

        let c2 = evaluate_instant_with_fx("$500 to eur", &fx).expect("fx dollar symbol");
        assert_eq!(c2.kind, EvalKind::Currency);
        assert_eq!(c2.category, "Currency");
        assert_eq!(c2.title, "= 467.2 EUR");

        let c3 = evaluate_instant_with_fx("1.5m jpy into usd", &fx).expect("fx 1.5m jpy");
        assert_eq!(c3.kind, EvalKind::Currency);
        assert_eq!(c3.category, "Currency");
        assert!(c3.title.ends_with(" USD"));

        assert!(evaluate_instant_with_fx("report in pdf", &fx).is_none());
        assert!(evaluate_instant_with_fx("notes in inr", &fx).is_none());
        assert!(evaluate_instant_with_fx("100 in usd", &fx).is_none());
        assert!(evaluate_instant_with_fx("convert file in doc", &fx).is_none());
        assert!(evaluate_instant_with_fx("deadstream.exe", &fx).is_none());
        assert!(evaluate_instant_with_fx("30k", &fx).is_none());
        assert!(evaluate_instant_with_fx("30k usd in usd", &fx).is_none());
    }

    #[test]
    fn converts_world_time_without_false_positives() {
        let fixed_utc = 1_766_836_800u64;
        let t1 = try_world_time_at("time in dubai", fixed_utc).expect("time in dubai");
        assert_eq!(t1.kind, EvalKind::DateTime);
        assert_eq!(t1.category, "Time");
        assert_eq!(t1.title, "4:00 PM GST");

        let t2 = try_world_time_at("9pm ist in dubai", fixed_utc).expect("9pm ist in dubai");
        assert_eq!(t2.title, "7:30 PM GST");

        let t3 = try_world_time_at("convert 11:30pm ist to tokyo", fixed_utc).expect("next day");
        assert_eq!(t3.title, "3:00 AM JST (next day)");

        let t4 = try_world_time_at("14:00 utc in pst", fixed_utc).expect("24h utc to pst");
        assert_eq!(t4.title, "6:00 AM PST");

        let t5 = try_world_time_at("9pm usa in dubai", fixed_utc).expect("9pm usa in dubai");
        assert_eq!(t5.title, "6:00 AM GST (next day)");

        let t6 = try_world_time_at("9 pm new york in dubai", fixed_utc).expect("9 pm new york in dubai");
        assert_eq!(t6.title, "6:00 AM GST (next day)");

        let c1 = try_world_time_at("time till 21:40 dubai", fixed_utc).expect("time till 21:40 dubai");
        assert_eq!(c1.title, "= 5 hr 40 min");
        assert!(c1.subtitle.contains("Dubai"));

        let c2 = try_world_time_at("time till 9:40 dubai", fixed_utc).expect("time till 9:40 dubai");
        assert_eq!(c2.title, "= 17 hr 40 min");
        assert!(c2.subtitle.contains("tomorrow"));

        let c3 = try_time_until_at("time till 9:40", fixed_utc).expect("time till 9:40 local");
        assert!(c3.title.starts_with("= "));
        assert!(c3.subtitle.contains("Local"));

        let c4 = try_world_time_at("time till 9:40 pm in ist", fixed_utc).expect("time till 9:40 pm in ist");
        assert_eq!(c4.title, "= 4 hr 10 min");

        assert!(evaluate_instant("days until march").is_some());
        assert!(evaluate_instant("days until march 7").is_some());

        assert!(try_world_time_at("time till pizza", fixed_utc).is_none());
        assert!(try_world_time_at("time to sleep", fixed_utc).is_none());
        assert!(try_world_time_at("time till 9:40 nowhere", fixed_utc).is_none());
        assert!(try_world_time_at("time in my folder", fixed_utc).is_none());
        assert!(try_world_time_at("report in dubai", fixed_utc).is_none());
        assert!(try_world_time_at("9pm holiday in dubai", fixed_utc).is_none());
        assert!(try_world_time_at("9 ist in dubai", fixed_utc).is_none());
    }

    #[test]
    fn evaluates_math_and_percentages() {
        let m = evaluate_instant("(12 + 8) * 3 - 5").expect("math");
        assert_eq!(m.copy_value, "55");

        let p = evaluate_instant("15% of 240").expect("pct");
        assert_eq!(p.copy_value, "36");

        let hex = evaluate_instant("0xff + 1").expect("hex");
        assert_eq!(hex.copy_value, "256");
    }

    #[test]
    fn parses_colors_and_urls() {
        let c = evaluate_instant("#38bdf8").expect("hex color");
        assert_eq!(c.kind, EvalKind::Color);
        assert_eq!(c.title, "#38BDF8");
        assert!(c.color.is_some());

        assert_eq!(looks_like_url("github.com/rust-lang"), Some("https://github.com/rust-lang".into()));
        assert_eq!(looks_like_url("deadstream.exe"), None);
        assert_eq!(looks_like_url("hello world"), None);
    }

    #[test]
    fn detects_cli_commands_without_false_positives() {
        let c1 = detect_shell_command("ipconfig").expect("ipconfig");
        assert_eq!(c1.command, "ipconfig");
        assert_eq!(c1.shell_label, "CMD");

        let c2 = detect_shell_command("> git status").expect("prefixed >");
        assert_eq!(c2.command, "git status");

        let c3 = detect_shell_command("ps Get-Process").expect("powershell prefix");
        assert_eq!(c3.shell, ShellKind::PowerShell);
        assert_eq!(c3.command, "Get-Process");

        let c4 = detect_shell_command("Get-NetIPAddress").expect("cmdlet");
        assert_eq!(c4.shell, ShellKind::PowerShell);

        assert!(detect_shell_command("deadstream.exe").is_none());
        assert!(detect_shell_command("time in dubai").is_none());
        assert!(detect_shell_command("9pm usa in dubai").is_none());
        assert!(detect_shell_command("convert 30k inr into usd").is_none());
        assert!(detect_shell_command("go to downloads").is_none());
    }

    #[test]
    fn calculates_natural_dates_without_false_positives() {
        let t = try_natural_date_on_date("3 weeks from today", (2025, 12, 27)).expect("3 weeks");
        assert_eq!(t.category, "Date & Time");
        assert_eq!(t.title, "Saturday, January 17, 2026");

        let d = try_natural_date_on_date("days until dec 31", (2025, 12, 27)).expect("days until");
        assert_eq!(d.title, "4 days");
        assert_eq!(d.copy_value, "4");

        let dm1 = try_natural_date_on_date("days until march", (2026, 12, 29)).expect("days until march");
        assert_eq!(dm1.title, "62 days");
        assert_eq!(dm1.subtitle, "March 1, 2027 · 2027-03-01");

        let dm2 = try_natural_date_on_date("days until march 7", (2026, 12, 29)).expect("days until march 7");
        assert_eq!(dm2.title, "68 days");
        assert_eq!(dm2.subtitle, "March 7, 2027 · 2027-03-07");

        let dm3 = try_natural_date_on_date("days till 7th march", (2026, 12, 29)).expect("days till 7th march");
        assert_eq!(dm3.title, "68 days");

        let dm4 = try_natural_date_on_date("days until dec 30", (2026, 12, 29)).expect("1 day");
        assert_eq!(dm4.title, "1 day");

        assert!(try_natural_date_on_date("days until invalidmonth", (2026, 12, 29)).is_none());
        assert!(try_natural_date_on_date("report in dubai", (2025, 12, 27)).is_none());
    }

    #[test]
    fn math_parser_rejects_excessive_recursion() {
        let open: String = std::iter::repeat('(').take(200).collect();
        let close: String = std::iter::repeat(')').take(200).collect();
        let deep = format!("{open}1+2{close}");
        assert!(MathParser::new(&deep).parse_expr().is_none());
        let shallow = "((1 + 2) * (3 + 4))";
        assert_eq!(MathParser::new(shallow).parse_expr(), Some(21.0));
    }
}
