//! The social app's profiles as documents (chapter 16): a collection
//! made with CREATE COLLECTION and N profiles (100,000 by default)
//! written as JSON text, a thousand to an INSERT statement. Each profile
//! has a unique handle, a name, usually a city and an age, and some tags,
//! links and settings, and no two need the same fields: one in sixteen
//! has no city, one in a hundred has its age as a string. The data comes
//! from SplitMix64 with seed 16, so every run, native or WebAssembly,
//! writes the same documents and prints the same lines. With more
//! arguments it also writes the same documents for SQLite (SQL text,
//! stored as SQLite's JSONB) and for PostgreSQL (one `id<TAB>json` line
//! each, for COPY) (code/ch16-documents/README.md).
//!
//! cargo run --example profiles [FILE [N [SQLITE_SQL [PG_TSV]]]]
use platodb::{Database, Fixed, Options, Result, Source};
use platodb_format::json;
use platodb_store::OsVfs;
use std::fmt::Write;
use std::path::Path;

/// The cities and how many profiles in a hundred live in each.
const CITIES: [(&str, u64); 8] = [
    ("Pune", 30),
    ("Lisbon", 20),
    ("Austin", 15),
    ("Nairobi", 12),
    ("Osaka", 10),
    ("Recife", 8),
    ("Cork", 4),
    ("Tartu", 1),
];
const TAGS: [&str; 8] = [
    "rust", "go", "sql", "chess", "jazz", "hiking", "ml", "bikes",
];
const KINDS: [&str; 4] = ["github", "blog", "mastodon", "site"];

fn splitmix(s: &mut u64) -> u64 {
    platodb_vm::host::splitmix64(s)
}

/// One profile as the app writes it: JSON text, its fields in the
/// app's order.
fn profile(r: &mut u64, id: u64) -> String {
    const SYL: [&str; 16] = [
        "ka", "lo", "mi", "ra", "su", "te", "no", "va", "di", "pe", "zu", "an",
        "el", "or", "is", "ub",
    ];
    let b = splitmix(r);
    let lower: String = (0..2)
        .map(|i| SYL[((b >> (4 * i)) & 15) as usize])
        .collect();
    let mut c = lower.chars();
    let name: String = c.next().unwrap().to_uppercase().chain(c).collect();
    let handle = format!("{lower}{id}");
    let mut s = format!("{{\"handle\": \"{handle}\", \"name\": \"{name}\"");
    if !splitmix(r).is_multiple_of(16) {
        let mut w = splitmix(r) % 100;
        let mut city = CITIES[0].0;
        for (c, n) in CITIES {
            if w < n {
                city = c;
                break;
            }
            w -= n;
        }
        let _ = write!(s, ", \"city\": \"{city}\"");
    }
    let age = 18 + splitmix(r) % 53;
    if splitmix(r).is_multiple_of(100) {
        let _ = write!(s, ", \"age\": \"{age}\"");
    } else {
        let _ = write!(s, ", \"age\": {age}");
    }
    let t = splitmix(r);
    let tags: Vec<String> = (0..t % 4)
        .map(|i| format!("\"{}\"", TAGS[((t >> (8 + 3 * i)) & 7) as usize]))
        .collect();
    let _ = write!(s, ", \"tags\": [{}]", tags.join(", "));
    let l = splitmix(r);
    let links: Vec<String> = (0..l % 4)
        .map(|i| {
            let kind = KINDS[((l >> (8 + 2 * i)) & 3) as usize];
            format!(
                "{{\"kind\": \"{kind}\", \"url\": \
                 \"https://{kind}.example/{handle}\"}}"
            )
        })
        .collect();
    let _ = write!(s, ", \"links\": [{}]", links.join(", "));
    if splitmix(r).is_multiple_of(2) {
        let theme = if splitmix(r).is_multiple_of(3) {
            "light"
        } else {
            "dark"
        };
        let _ = write!(
            s,
            ", \"settings\": {{\"theme\": \"{theme}\", \"lang\": \"en\"}}"
        );
    }
    s.push('}');
    s
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let file = args.next().unwrap_or("profiles.db".into());
    let n: u64 = match args.next() {
        Some(a) => a
            .parse()
            .map_err(|_| platodb::Error::Usage(format!("not a count: {a}")))?,
        None => 100_000,
    };
    let host = Fixed {
        now: 0,
        seed: 16,
        fuel: 100_000_000,
    };
    let db = Database::open_with(
        &OsVfs,
        Path::new(&file),
        Options::default(),
        Box::new(host),
    )?;
    db.prepare(Source::sql("CREATE COLLECTION profiles"))?
        .step()?;
    let mut sqlite = String::from(
        "CREATE TABLE profiles (id INTEGER PRIMARY KEY, doc BLOB NOT NULL);\n\
         BEGIN;\n",
    );
    let mut pg = String::new();
    let (mut text, mut encoded, mut steps) = (0, 0, 0);
    let mut r = 16u64;
    let mut id = 1;
    while id <= n {
        let mut insert = String::from("INSERT INTO profiles VALUES ");
        let last = (id + 999).min(n);
        for i in id..=last {
            let doc = profile(&mut r, i);
            text += doc.len();
            encoded += json::parse(&doc).expect("the app's JSON").len();
            if i > id {
                insert.push_str(", ");
            }
            let _ = write!(insert, "({i}, '{doc}')");
            let _ = writeln!(
                sqlite,
                "INSERT INTO profiles VALUES ({i}, jsonb('{doc}'));"
            );
            let _ = writeln!(pg, "{i}\t{doc}");
        }
        let mut st = db.prepare(Source::sql(&insert))?;
        while st.step()? {}
        steps += st.stats().expect("the run has ended").steps;
        st.finalize();
        id = last + 1;
    }
    sqlite.push_str("COMMIT;\n");
    println!(
        "{n} profiles in {} INSERT statements, {steps} instructions",
        n.div_ceil(1000)
    );
    println!("JSON text {text} bytes, platodb's encoding {encoded} bytes");
    let mut first =
        db.prepare(Source::sql("SELECT doc FROM profiles WHERE id = 1"))?;
    if first.step()? {
        println!("profile 1: {}", first.row()[0]);
    }
    first.reset();
    first.finalize();
    for (out, body) in [(args.next(), sqlite), (args.next(), pg)] {
        if let Some(out) = out {
            std::fs::write(&out, body)
                .map_err(|e| platodb::Error::Usage(format!("{out}: {e}")))?;
        }
    }
    db.close()
}
