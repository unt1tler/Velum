use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvalKind {
    Conversion,
    Calculation,
    Color,
    DateTime,
    Utility,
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
    SystemCommandSpec { name: "Windows Terminal", subtitle: "Launch wt.exe or PowerShell", keywords: "terminal wt powershell cmd shell console", kind: SystemCmdKind::OpenTerminal },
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
    SystemCommandSpec { name: "Clear Clipboard", subtitle: "Empty current system clipboard", keywords: "clear clipboard copy wipe", kind: SystemCmdKind::ClearClipboard },
    SystemCommandSpec { name: "Copy Local IP Address", subtitle: "Copy primary IPv4 address", keywords: "ip network address ipv4 copy", kind: SystemCmdKind::CopyLocalIp },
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
    UnitDef { group: UnitGroup::Speed, canonical: "km/h", factor: 1.0 / 3.6, aliases: &["km/h", "kmh", "kph"] },
    UnitDef { group: UnitGroup::Speed, canonical: "mph", factor: 0.44704, aliases: &["mph", "mi/h"] },
    UnitDef { group: UnitGroup::Speed, canonical: "kn", factor: 0.514_444, aliases: &["kn", "kt", "kts", "knot", "knots"] },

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
        kind: EvalKind::Conversion,
        title: format!("= {out_disp} {to_code}"),
        subtitle: format!("{in_disp} {from_code} = {out_disp} {to_code} · {}", fx.source_label),
        category: "Currency",
        copy_value: out_plain,
        color: None,
    })
}

fn try_unit_conversion(raw: &str) -> Option<EvalMatch> {
    let (lhs, rhs) = split_conversion_sides(raw)?;
    let to_u = lookup_unit(rhs)?;

    let (val_expr, from_unit_str) = if let Some((num_p, unit_p)) = lhs.rsplit_once(|c: char| c.is_whitespace()) {
        (num_p.trim(), unit_p.trim())
    } else {
        let split_at = lhs.char_indices().find(|&(_, ch)| ch.is_ascii_alphabetic() || ch == '°')?.0;
        let num_p = lhs[..split_at].trim();
        let unit_p = lhs[split_at..].trim();
        if let Some(u) = lookup_unit(unit_p) {
            if u.group == to_u.group {
                (num_p, unit_p)
            } else {
                return None;
            }
        } else {
            let tail_ch = unit_p.chars().next()?;
            if matches!(tail_ch, 'k' | 'K' | 'm' | 'M' | 'b' | 'B') && unit_p.len() > 1 {
                let after = unit_p[tail_ch.len_utf8()..].trim();
                (&lhs[..split_at + tail_ch.len_utf8()], after)
            } else {
                return None;
            }
        }
    };
    if val_expr.is_empty() || from_unit_str.is_empty() {
        return None;
    }
    let from_u = lookup_unit(from_unit_str)?;
    if from_u.group != to_u.group {
        return None;
    }
    let input_val = eval_scaled_number(val_expr)?;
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
            let (yy, mm, dd, hh, min, sec) = crate::fs::format_local_date_parts(secs);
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
            kind: EvalKind::Utility,
            title: pw.clone(),
            subtitle: "20-char random password · Enter to copy".into(),
            category: "Password",
            copy_value: pw,
            color: None,
        });
    }
    None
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
}

impl<'a> MathParser<'a> {
    fn new(s: &'a str) -> Self {
        Self { src: s.as_bytes(), pos: 0 }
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
            self.pos += 1;
            let exp = self.parse_power()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek()? {
            b'-' => {
                self.pos += 1;
                Some(-self.parse_unary()?)
            }
            b'+' => {
                self.pos += 1;
                self.parse_unary()
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        match self.peek()? {
            b'(' => {
                self.pos += 1;
                let v = self.parse_expr()?;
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
                    self.pos += 1;
                    let arg = self.parse_expr()?;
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
    }

    #[test]
    fn converts_currency_and_avoids_false_positives() {
        let fx = FxRates::baseline();
        let c1 = evaluate_instant_with_fx("convert 30k usd in inr", &fx).expect("fx 30k usd");
        assert_eq!(c1.category, "Currency");
        assert_eq!(c1.title, "= 2,788,500 INR");
        assert_eq!(c1.copy_value, "2788500");

        let c2 = evaluate_instant_with_fx("$500 to eur", &fx).expect("fx dollar symbol");
        assert_eq!(c2.category, "Currency");
        assert_eq!(c2.title, "= 467.2 EUR");

        let c3 = evaluate_instant_with_fx("1.5m jpy into usd", &fx).expect("fx 1.5m jpy");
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
}
