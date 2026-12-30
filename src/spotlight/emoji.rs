#[derive(Clone, Copy)]
pub struct EmojiEntry {
    pub glyph: &'static str,
    pub name: &'static str,
    pub keywords: &'static [&'static str],
}

#[derive(Clone, Copy)]
pub struct EmojiHit {
    pub entry: &'static EmojiEntry,
    pub score: u32,
}

macro_rules! e {
    ($g:expr, $n:expr $(, $k:expr)*) => {
        EmojiEntry {
            glyph: $g,
            name: $n,
            keywords: &[$($k),*],
        }
    };
}

pub const EMOJIS: &[EmojiEntry] = &[
    e!("🎉", "Party Popper", "party", "celebrate", "celebration", "confetti", "tada", "congrats", "congratulations", "birthday", "hooray", "yay", "event", "festive"),
    e!("🥳", "Partying Face", "party", "celebrate", "celebration", "birthday", "bday", "woohoo", "happy", "festive", "horn"),
    e!("🎊", "Confetti Ball", "party", "confetti", "celebrate", "celebration", "birthday"),
    e!("🎈", "Balloon", "party", "birthday", "celebrate", "float"),
    e!("🪩", "Mirror Ball", "party", "disco", "dance", "club", "music"),
    e!("🍾", "Bottle with Popping Cork", "party", "champagne", "celebrate", "cheers", "toast", "new year"),
    e!("🥂", "Clinking Glasses", "cheers", "toast", "party", "drinks", "champagne", "celebrate"),
    e!("🍻", "Clinking Beer Mugs", "beer", "cheers", "party", "drinks", "bar", "friday"),
    e!("🎁", "Wrapped Gift", "gift", "present", "birthday", "party", "surprise", "christmas"),
    e!("🎂", "Birthday Cake", "cake", "birthday", "party", "dessert", "sweet"),
    e!("🪅", "Pinata", "party", "fiesta", "celebrate", "candy"),
    e!("🎆", "Fireworks", "fireworks", "celebrate", "party", "new year", "spark"),
    e!("🎇", "Sparkler", "sparkler", "celebrate", "party", "fireworks"),
    e!("🙌", "Raising Hands", "hooray", "celebrate", "party", "yay", "praise", "hands", "win"),
    e!("👏", "Clapping Hands", "clap", "applause", "congrats", "bravo", "well done"),

    e!("😀", "Grinning Face", "happy", "smile", "grin", "cheerful", "joy"),
    e!("😃", "Grinning Face with Big Eyes", "happy", "smile", "excited", "yay"),
    e!("😄", "Grinning Face with Smiling Eyes", "happy", "smile", "laugh", "joy"),
    e!("😁", "Beaming Face", "smile", "happy", "grin", "cheese"),
    e!("😆", "Grinning Squinting Face", "laugh", "haha", "lol", "happy"),
    e!("😂", "Face with Tears of Joy", "laugh", "lol", "haha", "funny", "lmao", "crying", "happy"),
    e!("🤣", "Rolling on the Floor Laughing", "rofl", "lmao", "lol", "laugh", "funny", "hilarious"),
    e!("😊", "Smiling Face with Smiling Eyes", "blush", "happy", "smile", "warm", "cute", "shy"),
    e!("😇", "Smiling Face with Halo", "angel", "innocent", "blessed", "good", "halo"),
    e!("🙂", "Slightly Smiling Face", "smile", "fine", "okay", "ok", "chill"),
    e!("🙃", "Upside-Down Face", "sarcasm", "silly", "irony", "upside"),
    e!("😉", "Winking Face", "wink", "flirt", "joke", "hint"),
    e!("😍", "Smiling Face with Heart-Eyes", "love", "crush", "adore", "heart", "amazing"),
    e!("🥰", "Smiling Face with Hearts", "love", "affection", "cute", "wholesome", "heart"),
    e!("😘", "Face Blowing a Kiss", "kiss", "love", "heart", "mwah"),
    e!("😋", "Face Savoring Food", "yum", "yummy", "delicious", "tasty", "food"),
    e!("😎", "Smiling Face with Sunglasses", "cool", "chill", "swag", "sunglasses", "awesome"),
    e!("🤩", "Star-Struck", "wow", "amazed", "excited", "star", "incredible"),
    e!("😏", "Smirking Face", "smirk", "sly", "smug"),
    e!("😒", "Unamused Face", "meh", "annoyed", "unimpressed", "bored"),
    e!("🙄", "Face with Rolling Eyes", "eyeroll", "whatever", "annoyed", "sarcasm"),
    e!("😔", "Pensive Face", "sad", "down", "disappointed", "sorry"),
    e!("😞", "Disappointed Face", "sad", "sorry", "upset"),
    e!("😢", "Crying Face", "sad", "cry", "tear", "crying", "upset"),
    e!("😭", "Loudly Crying Face", "cry", "sob", "sad", "crying", "tears"),
    e!("😤", "Face with Steam From Nose", "mad", "frustrated", "angry", "triumph"),
    e!("😠", "Angry Face", "angry", "mad", "annoyed", "grumpy"),
    e!("😡", "Enraged Face", "angry", "furious", "mad", "rage"),
    e!("🤬", "Face with Symbols on Mouth", "curse", "swear", "rage", "furious", "mad"),
    e!("🤯", "Exploding Head", "mindblown", "shocked", "wow", "amazed", "boom"),
    e!("😳", "Flushed Face", "embarrassed", "blush", "awkward", "shocked"),
    e!("🥺", "Pleading Face", "please", "puppy", "cute", "sad", "beg"),
    e!("🥹", "Face Holding Back Tears", "touched", "proud", "emotional", "cute", "tears"),
    e!("😱", "Face Screaming in Fear", "scream", "shock", "scared", "omg", "fear"),
    e!("😨", "Fearful Face", "scared", "afraid", "fear", "nervous"),
    e!("😰", "Anxious Face with Sweat", "nervous", "anxious", "sweat", "worried"),
    e!("🤔", "Thinking Face", "think", "thinking", "hmm", "wonder", "question"),
    e!("🤫", "Shushing Face", "quiet", "shh", "secret", "silence"),
    e!("🤐", "Zipper-Mouth Face", "secret", "mute", "silent", "quiet"),
    e!("🫡", "Saluting Face", "salute", "respect", "sir", "yes"),
    e!("🫠", "Melting Face", "melt", "hot", "awkward", "embarrassed"),
    e!("😴", "Sleeping Face", "sleep", "tired", "zzz", "nap", "bed", "night"),
    e!("🥱", "Yawning Face", "tired", "bored", "sleepy", "yawn"),
    e!("🤢", "Nauseated Face", "sick", "gross", "yuck"),
    e!("🤮", "Face Vomiting", "sick", "puke", "gross"),
    e!("🤧", "Sneezing Face", "sick", "cold", "sneeze"),
    e!("🤓", "Nerd Face", "nerd", "geek", "smart", "glasses", "study"),
    e!("🧐", "Face with Monocle", "inspect", "curious", "classy", "investigate"),
    e!("💀", "Skull", "dead", "skull", "rip", "dying", "lmao", "death"),
    e!("☠️", "Skull and Crossbones", "pirate", "danger", "poison", "death", "skull"),
    e!("🤡", "Clown Face", "clown", "fool", "silly", "joke"),
    e!("👻", "Ghost", "ghost", "spooky", "boo", "halloween"),
    e!("👽", "Alien", "alien", "ufo", "space", "et"),
    e!("🤖", "Robot", "robot", "bot", "ai", "tech", "machine"),
    e!("💩", "Pile of Poo", "poop", "crap", "turd"),
    e!("👀", "Eyes", "eyes", "look", "watch", "stare", "see"),
    e!("🧠", "Brain", "brain", "smart", "mind", "think", "idea"),

    e!("👍", "Thumbs Up", "thumbs", "up", "like", "approve", "yes", "ok", "okay", "good", "agree"),
    e!("👎", "Thumbs Down", "thumbs", "down", "dislike", "no", "bad", "disagree"),
    e!("👌", "OK Hand", "ok", "okay", "perfect", "nice", "good"),
    e!("✌️", "Victory Hand", "peace", "victory", "two", "vibe"),
    e!("🤞", "Crossed Fingers", "luck", "hope", "wish", "good luck"),
    e!("🤟", "Love-You Gesture", "love", "rock", "sign"),
    e!("🤙", "Call Me Hand", "call", "shaka", "chill", "hang loose"),
    e!("👋", "Waving Hand", "hi", "hello", "hey", "bye", "wave", "welcome"),
    e!("🙏", "Folded Hands", "please", "thank", "thanks", "pray", "hope", "namaste"),
    e!("🤝", "Handshake", "deal", "agree", "shake", "partner", "team"),
    e!("💪", "Flexed Biceps", "strong", "muscle", "gym", "workout", "power", "flex"),
    e!("🫶", "Heart Hands", "love", "heart", "care", "appreciate"),
    e!("☝️", "Index Pointing Up", "point", "up", "note", "first"),
    e!("👇", "Backhand Index Pointing Down", "point", "down", "below"),
    e!("👉", "Backhand Index Pointing Right", "point", "right", "next"),
    e!("👈", "Backhand Index Pointing Left", "point", "left", "back"),
    e!("✍️", "Writing Hand", "write", "sign", "note", "pen"),

    e!("❤️", "Red Heart", "heart", "love", "like", "romance", "valentine"),
    e!("🧡", "Orange Heart", "heart", "orange", "love"),
    e!("💛", "Yellow Heart", "heart", "yellow", "love", "gold"),
    e!("💚", "Green Heart", "heart", "green", "love"),
    e!("💙", "Blue Heart", "heart", "blue", "love"),
    e!("💜", "Purple Heart", "heart", "purple", "love"),
    e!("🖤", "Black Heart", "heart", "black", "dark"),
    e!("🤍", "White Heart", "heart", "white", "pure"),
    e!("🤎", "Brown Heart", "heart", "brown"),
    e!("💖", "Sparkling Heart", "love", "sparkle", "heart", "cute"),
    e!("💗", "Growing Heart", "love", "heart", "pink"),
    e!("💓", "Beating Heart", "love", "heart", "pulse"),
    e!("💔", "Broken Heart", "heartbreak", "broken", "sad", "heart"),
    e!("❤️‍🔥", "Heart on Fire", "love", "passion", "fire", "heart"),
    e!("💕", "Two Hearts", "love", "hearts", "romance"),

    e!("🔥", "Fire", "fire", "lit", "hot", "flame", "burn", "amazing", "awesome"),
    e!("✨", "Sparkles", "sparkle", "sparkles", "magic", "shine", "clean", "new", "ai", "fancy"),
    e!("⚡", "High Voltage", "fast", "lightning", "bolt", "zap", "energy", "power", "quick", "electric"),
    e!("💥", "Collision", "boom", "explosion", "bang", "crash", "pow"),
    e!("💫", "Dizzy", "star", "magic", "sparkle", "dizzy"),
    e!("⭐", "Star", "star", "favorite", "rating", "bookmark"),
    e!("🌟", "Glowing Star", "star", "shine", "glow", "special"),
    e!("💯", "Hundred Points", "100", "perfect", "score", "agree", "real"),
    e!("🏆", "Trophy", "win", "winner", "trophy", "award", "champion", "prize"),
    e!("🥇", "1st Place Medal", "first", "gold", "winner", "medal", "win"),
    e!("🎯", "Bullseye", "target", "goal", "aim", "dart", "focus"),
    e!("👑", "Crown", "king", "queen", "royal", "crown", "boss", "win"),
    e!("💎", "Gem Stone", "diamond", "gem", "jewel", "rich", "rare"),

    e!("✅", "Check Mark Button", "check", "done", "yes", "pass", "ok", "success", "verified", "complete"),
    e!("✔️", "Check Mark", "check", "tick", "done", "yes"),
    e!("❌", "Cross Mark", "cross", "no", "fail", "wrong", "cancel", "delete", "error", "close"),
    e!("⚠️", "Warning", "warn", "warning", "alert", "caution", "danger"),
    e!("🚨", "Police Car Light", "alert", "alarm", "emergency", "siren", "urgent"),
    e!("🚫", "Prohibited", "ban", "blocked", "stop", "forbidden", "no"),
    e!("ℹ️", "Information", "info", "information", "help", "about"),
    e!("❓", "Red Question Mark", "question", "help", "what", "why"),
    e!("❗", "Red Exclamation Mark", "exclamation", "important", "alert", "urgent"),
    e!("➕", "Plus", "plus", "add", "create", "new"),
    e!("➖", "Minus", "minus", "subtract", "remove"),
    e!("♾️", "Infinity", "infinity", "infinite", "forever", "loop"),
    e!("➡️", "Right Arrow", "arrow", "right", "next", "forward"),
    e!("⬅️", "Left Arrow", "arrow", "left", "back", "previous"),
    e!("⬆️", "Up Arrow", "arrow", "up", "top"),
    e!("⬇️", "Down Arrow", "arrow", "down", "bottom"),
    e!("🔄", "Counterclockwise Arrows Button", "refresh", "reload", "sync", "repeat", "retry", "cycle"),
    e!("🔒", "Locked", "lock", "locked", "private", "secure", "security", "password"),
    e!("🔓", "Unlocked", "unlock", "unlocked", "open"),
    e!("🔑", "Key", "key", "password", "auth", "token", "secret"),
    e!("🛡️", "Shield", "shield", "security", "protect", "safe", "guard"),
    e!("🏷️", "Label", "tag", "label", "price", "badge"),
    e!("🔖", "Bookmark", "bookmark", "save", "read"),

    e!("💻", "Laptop", "code", "dev", "computer", "laptop", "pc", "work", "programming"),
    e!("🖥️", "Desktop Computer", "desktop", "monitor", "computer", "pc", "screen"),
    e!("⌨️", "Keyboard", "keyboard", "type", "typing"),
    e!("🖱️", "Computer Mouse", "mouse", "click"),
    e!("📱", "Mobile Phone", "phone", "mobile", "iphone", "android", "cell"),
    e!("🐛", "Bug", "bug", "error", "debug", "issue", "insect"),
    e!("🚀", "Rocket", "rocket", "launch", "ship", "deploy", "fast", "space", "startup", "boost"),
    e!("⚙️", "Gear", "settings", "config", "gear", "cog", "options", "preferences"),
    e!("🛠️", "Hammer and Wrench", "tools", "fix", "build", "repair", "settings", "maintenance"),
    e!("🔧", "Wrench", "wrench", "fix", "tool", "repair"),
    e!("🔨", "Hammer", "hammer", "build", "tool"),
    e!("📦", "Package", "package", "box", "build", "ship", "delivery", "archive"),
    e!("📁", "File Folder", "folder", "directory", "dir", "files"),
    e!("📂", "Open File Folder", "folder", "open", "directory", "files"),
    e!("📄", "Page Facing Up", "file", "document", "doc", "page", "text"),
    e!("📝", "Memo", "note", "notes", "memo", "write", "edit", "todo"),
    e!("📌", "Pushpin", "pin", "pinned", "save", "mark"),
    e!("📎", "Paperclip", "attach", "attachment", "clip"),
    e!("🔍", "Magnifying Glass", "search", "find", "zoom", "lookup"),
    e!("📅", "Calendar", "calendar", "date", "event", "schedule", "day"),
    e!("⏰", "Alarm Clock", "alarm", "clock", "wake", "time", "timer", "morning"),
    e!("⏱️", "Stopwatch", "stopwatch", "timer", "time", "speed", "race"),
    e!("⏳", "Hourglass", "hourglass", "wait", "timer", "loading", "pending", "time"),
    e!("🕒", "Clock", "clock", "time", "hour", "watch"),
    e!("🔔", "Bell", "bell", "notify", "notification", "remind", "reminder", "alert"),
    e!("🔕", "Bell with Slash", "mute", "silent", "quiet", "dnd"),
    e!("💡", "Light Bulb", "idea", "tip", "light", "bright", "smart"),
    e!("📧", "E-Mail", "email", "mail", "message", "inbox"),
    e!("💬", "Speech Balloon", "chat", "comment", "message", "talk", "reply"),
    e!("📢", "Loudspeaker", "announce", "announcement", "news", "speaker"),
    e!("🗑️", "Wastebasket", "trash", "delete", "bin", "garbage", "remove"),
    e!("🔗", "Link", "link", "url", "chain", "hyperlink"),

    e!("💰", "Money Bag", "money", "cash", "rich", "dollar", "salary", "pay", "rent"),
    e!("💵", "Dollar Banknote", "dollar", "money", "cash", "pay", "bill", "usd"),
    e!("💸", "Money with Wings", "spend", "expensive", "money", "pay", "lost", "rent"),
    e!("💳", "Credit Card", "card", "credit", "pay", "payment", "buy", "shop"),
    e!("📈", "Chart Increasing", "growth", "profit", "stocks", "up", "analytics", "chart"),
    e!("📉", "Chart Decreasing", "loss", "down", "stocks", "chart"),
    e!("📊", "Bar Chart", "chart", "stats", "data", "analytics", "graph"),

    e!("🎵", "Musical Note", "music", "song", "audio", "note", "tune"),
    e!("🎶", "Musical Notes", "music", "song", "melody", "party", "sing"),
    e!("🎧", "Headphone", "music", "headphones", "audio", "listen", "podcast"),
    e!("🎤", "Microphone", "mic", "microphone", "sing", "karaoke", "podcast", "voice"),
    e!("🎮", "Video Game", "game", "gaming", "controller", "play", "gamer"),
    e!("🎲", "Game Die", "dice", "random", "game", "luck"),
    e!("🎬", "Clapper Board", "movie", "film", "video", "cinema", "action"),
    e!("📷", "Camera", "camera", "photo", "picture", "snap"),

    e!("☀️", "Sun", "sun", "sunny", "day", "bright", "weather", "summer", "hot"),
    e!("🌙", "Crescent Moon", "moon", "night", "sleep", "dark", "evening"),
    e!("☁️", "Cloud", "cloud", "cloudy", "weather", "sky"),
    e!("🌧️", "Cloud with Rain", "rain", "rainy", "weather", "wet"),
    e!("⛈️", "Cloud with Lightning and Rain", "storm", "thunder", "thunderstorm", "lightning"),
    e!("❄️", "Snowflake", "snow", "cold", "winter", "ice", "freeze"),
    e!("🌈", "Rainbow", "rainbow", "pride", "color", "colors"),
    e!("🌍", "Globe Showing Europe-Africa", "earth", "world", "globe", "web", "global"),
    e!("🌎", "Globe Showing Americas", "earth", "world", "globe", "global"),
    e!("🌏", "Globe Showing Asia-Australia", "earth", "world", "globe", "global"),
    e!("🌊", "Water Wave", "wave", "ocean", "sea", "water", "beach", "surf"),
    e!("🌸", "Cherry Blossom", "flower", "spring", "sakura", "pink"),
    e!("🌹", "Rose", "rose", "flower", "love", "romance"),
    e!("🌿", "Herb", "leaf", "plant", "nature", "green"),
    e!("🌲", "Evergreen Tree", "tree", "forest", "nature", "pine"),
    e!("🌵", "Cactus", "cactus", "desert", "plant"),

    e!("☕", "Hot Beverage", "coffee", "tea", "cafe", "morning", "drink", "espresso"),
    e!("🍵", "Teacup Without Handle", "tea", "green tea", "matcha", "hot", "drink", "relax"),
    e!("🧋", "Bubble Tea", "boba", "tea", "milk tea", "drink"),
    e!("🍺", "Beer Mug", "beer", "drink", "pub", "alcohol"),
    e!("🍷", "Wine Glass", "wine", "drink", "party", "dinner"),
    e!("🍕", "Pizza", "pizza", "food", "dinner", "cheese", "slice"),
    e!("🍔", "Hamburger", "burger", "food", "lunch", "fast food"),
    e!("🍟", "French Fries", "fries", "food", "snack"),
    e!("🌮", "Taco", "taco", "food", "mexican", "tuesday"),
    e!("🍣", "Sushi", "sushi", "food", "japanese", "fish"),
    e!("🍜", "Steaming Bowl", "ramen", "noodles", "soup", "food", "hot"),
    e!("🍩", "Doughnut", "donut", "doughnut", "sweet", "dessert", "snack"),
    e!("🍪", "Cookie", "cookie", "sweet", "snack", "dessert", "biscuit"),
    e!("🍫", "Chocolate Bar", "chocolate", "candy", "sweet", "dessert"),
    e!("🍦", "Soft Ice Cream", "ice cream", "dessert", "sweet", "cold", "summer"),
    e!("🍎", "Red Apple", "apple", "fruit", "food", "healthy"),
    e!("🍌", "Banana", "banana", "fruit", "food"),
    e!("🍓", "Strawberry", "strawberry", "berry", "fruit", "sweet"),
    e!("🥑", "Avocado", "avocado", "fruit", "healthy", "guac"),
    e!("💧", "Droplet", "water", "drop", "hydrate", "sweat", "tear"),

    e!("🐶", "Dog Face", "dog", "puppy", "pet", "animal", "cute"),
    e!("🐱", "Cat Face", "cat", "kitty", "kitten", "pet", "animal", "meow"),
    e!("🦊", "Fox", "fox", "animal", "clever"),
    e!("🦁", "Lion", "lion", "king", "animal", "brave"),
    e!("🐼", "Panda", "panda", "bear", "cute", "animal"),
    e!("🐸", "Frog", "frog", "pepe", "toad", "animal"),
    e!("🐧", "Penguin", "penguin", "linux", "bird", "cold"),
    e!("🦋", "Butterfly", "butterfly", "nature", "insect", "pretty"),
    e!("🐝", "Honeybee", "bee", "honey", "buzz", "insect"),
    e!("🐍", "Snake", "snake", "python", "reptile"),
    e!("🦈", "Shark", "shark", "ocean", "fish"),
    e!("🐙", "Octopus", "octopus", "github", "sea", "tentacle"),
    e!("🦄", "Unicorn", "unicorn", "magic", "fantasy", "rainbow"),
    e!("🦅", "Eagle", "eagle", "bird", "freedom", "fly"),
    e!("🕊️", "Dove", "dove", "peace", "bird"),

    e!("🏠", "House", "home", "house", "rent", "apartment", "living"),
    e!("🏢", "Office Building", "office", "work", "building", "company"),
    e!("✈️", "Airplane", "airplane", "flight", "travel", "plane", "trip", "vacation"),
    e!("🚗", "Automobile", "car", "drive", "vehicle", "road", "travel"),
    e!("🚆", "Train", "train", "metro", "transit", "commute", "rail"),
    e!("🚲", "Bicycle", "bike", "bicycle", "cycle", "ride"),
    e!("⛵", "Sailboat", "boat", "sail", "sea", "ship"),
];

pub fn search_emojis(raw: &str, max_results: usize) -> Vec<EmojiHit> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || max_results == 0 {
        return Vec::new();
    }

    let low = trimmed.to_ascii_lowercase();
    let (explicit, query_body) = if low == "emoji" || low == "emojis" || low == ":" {
        let mut out = Vec::new();
        for &idx in &[0usize, 17, 74, 94, 95, 62, 148, 1, 61, 99] {
            if let Some(entry) = EMOJIS.get(idx) {
                out.push(EmojiHit { entry, score: 100 });
            }
        }
        out.truncate(max_results);
        return out;
    } else if let Some(rest) = low.strip_prefix("emojis ").or_else(|| low.strip_prefix("emoji ")) {
        (true, rest.trim())
    } else if let Some(rest) = low.strip_prefix(':') {
        (true, rest.trim())
    } else {
        (false, low.as_str())
    };

    if query_body.is_empty() {
        return Vec::new();
    }

    if !explicit {
        if query_body.len() < 2
            || query_body.contains('\\')
            || query_body.contains('/')
            || query_body.contains(':')
            || query_body.starts_with('$')
            || query_body.starts_with('>')
            || query_body.starts_with('#')
            || query_body.contains('.')
            || query_body.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_whitespace())
        {
            return Vec::new();
        }
    }

    let tokens: Vec<&str> = query_body
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() || (tokens.len() == 1 && tokens[0].len() < 2 && !explicit) {
        return Vec::new();
    }
    if !explicit
        && tokens.len() == 1
        && matches!(
            tokens[0],
            "in" | "on" | "at" | "to" | "of" | "with" | "without" | "from" | "by" | "for" | "the" | "and" | "or" | "is" | "as"
        )
    {
        return Vec::new();
    }

    let mut seen_glyphs: Vec<&'static str> = Vec::with_capacity(max_results);
    let mut hits: Vec<(usize, EmojiHit)> = Vec::new();

    for (idx, entry) in EMOJIS.iter().enumerate() {
        let mut total_score: u32 = 0;
        let mut matched_all = true;

        for &tok in &tokens {
            let mut best_tok = 0u32;

            for nw in entry.name.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()) {
                if nw.eq_ignore_ascii_case(tok) {
                    best_tok = best_tok.max(100);
                } else if tok.len() >= 3
                    && nw.len() >= tok.len()
                    && nw.as_bytes()[..tok.len()].eq_ignore_ascii_case(tok.as_bytes())
                {
                    best_tok = best_tok.max(70);
                }
            }

            for &kw in entry.keywords {
                for kw_part in kw.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()) {
                    if kw_part == tok {
                        best_tok = best_tok.max(92);
                    } else if tok.len() >= 3 && kw_part.starts_with(tok) {
                        best_tok = best_tok.max(62);
                    }
                }
            }

            if best_tok == 0 {
                matched_all = false;
                break;
            }
            total_score += best_tok;
        }

        if matched_all {
            if entry.keywords.iter().any(|&kw| kw == query_body) {
                total_score += 25;
            }
            if entry.name.eq_ignore_ascii_case(query_body) {
                total_score += 50;
            }
            hits.push((idx, EmojiHit { entry, score: total_score }));
        }
    }

    hits.sort_by(|a, b| b.1.score.cmp(&a.1.score).then_with(|| a.0.cmp(&b.0)));

    let mut out = Vec::with_capacity(max_results.min(hits.len()));
    for (_, hit) in hits {
        if !seen_glyphs.contains(&hit.entry.glyph) {
            seen_glyphs.push(hit.entry.glyph);
            out.push(hit);
            if out.len() >= max_results {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_emojis_and_avoids_false_positives() {
        let party = search_emojis("party", 8);
        assert!(!party.is_empty());
        assert_eq!(party[0].entry.glyph, "🎉");
        assert!(party.iter().any(|h| h.entry.glyph == "🥳"));

        let thumbs = search_emojis("thumbs up", 6);
        assert!(!thumbs.is_empty());
        assert_eq!(thumbs[0].entry.glyph, "👍");

        let explicit = search_emojis(":fire", 8);
        assert!(!explicit.is_empty());
        assert_eq!(explicit[0].entry.glyph, "🔥");

        assert!(search_emojis("deadstream.exe", 8).is_empty());
        assert!(search_emojis("in", 8).is_empty());
        assert!(search_emojis("90", 8).is_empty());
        assert!(search_emojis("a", 8).is_empty());
        assert!(search_emojis("C:\\Windows\\notepad.exe", 8).is_empty());
    }
}
