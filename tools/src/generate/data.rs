//! Static vocabularies used by the generators. Order matters: Zipf rank 1 is index 0.

/// ISO-3166 alpha-2, ordered roughly by internet population so that zipf rank 1 = largest market.
pub const COUNTRIES: &[&str] = &[
    "US", "IN", "CN", "BR", "ID", "JP", "DE", "GB", "FR", "MX", "RU", "KR", "TR", "IT", "ES", "CA", "AU", "NL", "PL",
    "TH", "VN", "PH", "EG", "NG", "ZA", "AR", "CO", "SA", "AE", "SE", "CH", "BE", "AT", "PT", "GR", "CZ", "RO", "HU",
    "IL", "SG", "MY", "NZ", "IE", "DK", "FI", "NO", "CL", "PE", "UA", "PK", "BD", "KE",
];

pub const FIRST_NAMES: &[&str] = &[
    "ada", "alan", "grace", "linus", "dennis", "ken", "barbara", "edsger", "donald", "margaret", "tim", "radia",
    "leslie", "john", "frances", "claude", "katherine", "vint", "bjarne", "guido", "yukihiro", "anders", "brian",
    "niklaus", "shafi", "judea", "whitfield", "ivan", "marvin", "lynn", "sophie", "hedy", "carol", "mae", "jean",
    "annie", "evelyn", "karen", "joan", "dorothy", "maria", "wei", "priya", "omar", "lena", "mateo", "yuki", "amara",
    "noor", "ivy", "hugo", "nina", "felix", "rosa", "theo", "mira", "kofi", "ines", "arjun", "sana", "dmitri", "elif",
];

pub const LAST_NAMES: &[&str] = &[
    "lovelace", "turing", "hopper", "torvalds", "ritchie", "thompson", "liskov", "dijkstra", "knuth", "hamilton",
    "berners", "perlman", "lamport", "mccarthy", "allen", "shannon", "johnson", "cerf", "stroustrup", "rossum",
    "matsumoto", "hejlsberg", "kernighan", "wirth", "goldwasser", "pearl", "diffie", "sutherland", "minsky", "conway",
    "wilson", "lamarr", "shaw", "jemison", "sammet", "easley", "boyd", "jones", "clarke", "vaughan", "chen", "wang",
    "singh", "haddad", "novak", "garcia", "tanaka", "okafor", "ahmed", "rossi", "dubois", "silva", "kim", "park",
    "nguyen", "kowalski", "fischer", "andersson", "popov", "yilmaz",
];

pub const EMAIL_DOMAINS: &[&str] = &[
    "example.com", "example.org", "example.net", "mail.test", "corp.test", "school.test", "dev.test", "inbox.test",
];

pub const CATEGORIES: &[&str] = &[
    "electronics", "books", "home", "garden", "toys", "sports", "outdoors", "clothing", "shoes", "jewelry", "beauty",
    "health", "grocery", "pets", "automotive", "tools", "office", "music", "movies", "games", "baby", "kitchen",
    "furniture", "lighting", "bedding", "bath", "luggage", "crafts", "art", "stationery", "software", "cameras",
    "audio", "wearables", "phones", "computers", "networking", "appliances", "cleaning", "party", "seasonal",
    "fitness", "cycling", "camping", "fishing", "hobby", "collectibles", "industrial", "safety", "medical",
];

pub const ADJECTIVES: &[&str] = &[
    "compact", "durable", "premium", "classic", "ergonomic", "portable", "wireless", "organic", "vintage", "modular",
    "foldable", "waterproof", "lightweight", "heavy-duty", "smart", "eco", "deluxe", "essential", "pro", "ultra",
    "mini", "grand", "rapid", "silent", "bright", "rustic", "sleek", "rugged", "cozy", "swift",
];

pub const MATERIALS: &[&str] = &[
    "steel", "oak", "cotton", "bamboo", "leather", "ceramic", "carbon", "glass", "silicone", "wool", "aluminum",
    "linen", "copper", "canvas", "nylon", "walnut", "titanium", "rubber", "marble", "cork",
];

pub const NOUNS: &[&str] = &[
    "lamp", "bottle", "backpack", "keyboard", "chair", "desk", "kettle", "speaker", "notebook", "jacket", "mug",
    "headphones", "blender", "tent", "wallet", "watch", "mat", "toolkit", "shelf", "pan", "router", "monitor", "mouse",
    "cable", "charger", "stand", "tripod", "cooler", "helmet", "gloves",
];

pub const DOMAINS: &[&str] = &[
    "news.example.com", "blog.example.org", "shop.example.net", "docs.example.com", "video.example.org",
    "maps.example.net", "wiki.example.com", "forum.example.org", "code.example.net", "photos.example.com",
    "recipes.example.org", "travel.example.net", "music.example.com", "jobs.example.org", "mail.example.net",
    "store.example.com",
];

pub const PATH_WORDS: &[&str] = &[
    "articles", "posts", "items", "products", "users", "videos", "albums", "threads", "reports", "guides", "events",
    "topics", "releases", "reviews", "pages", "docs", "archive", "tags", "series", "projects",
];

pub const SLUG_WORDS: &[&str] = &[
    "how", "to", "scale", "your", "database", "the", "ultimate", "guide", "best", "practices", "for", "building",
    "fast", "reliable", "systems", "why", "caching", "matters", "lessons", "from", "production", "incident", "review",
    "design", "of", "queues", "and", "streams", "notes", "on", "latency", "throughput", "sharding", "replication",
];

pub const WORDS: &[&str] = &[
    "the", "service", "is", "down", "again", "did", "anyone", "check", "dashboard", "deploy", "rollback", "now",
    "latency", "spike", "on", "primary", "replica", "lag", "queue", "depth", "growing", "cache", "miss", "ratio",
    "dropped", "looks", "fine", "to", "me", "ship", "it", "after", "lunch", "can", "you", "review", "my", "pr",
    "thanks", "great", "work", "team", "retry", "storm", "backoff", "please", "alert", "fired", "page", "oncall",
    "root", "cause", "found", "config", "typo", "fixed", "merged", "released", "monitoring", "green", "again",
];

pub const SEARCH_TERMS: &[&str] = &[
    "lamp", "backpack", "keyboard", "kettle", "tent", "headphones", "desk", "blender", "watch", "jacket", "router",
    "monitor", "charger", "tripod", "helmet", "mug", "notebook", "speaker", "shoes", "gloves",
];

pub const UTM_SOURCES: &[&str] = &["newsletter", "twitter", "search", "partner", "direct"];
