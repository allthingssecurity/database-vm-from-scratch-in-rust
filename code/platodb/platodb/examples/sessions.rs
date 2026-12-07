//! The social app's login sessions through platodb's library (chapter
//! 12): two keyspaces, a thousand sessions written in batches, a lookup,
//! a user's sessions by prefix, and expiry by a stored program. The host
//! is fixed (the clock reads 2026-12-17T00:00:00Z), so every run of this
//! program, native or WebAssembly, prints the same lines.
//!
//! cargo run --example sessions [FILE]
use platodb::{Database, Fixed, Kv, Options, Result, Source, Type, Value};
use platodb_store::OsVfs;
use std::path::Path;

/// 2026-12-02T00:00:00Z, the day the sessions start, in microseconds.
const DEC_02: i64 = 1_796_169_600_000_000;
const DAY: i64 = 86_400_000_000;

/// Deletes every session that expired before the run's `now`, from both
/// keyspaces, in one transaction: an app's stored program.
const EXPIRE: &str = "
.program expire
.reg r0 bytes           ; key
.reg r1 bytes           ; row
.reg r2 timestamp       ; expires
.reg r3 timestamp       ; now
.reg r4 bool
.reg r5 int             ; user
.reg r6 text            ; token
.reg r7 bytes           ; key in user_sessions
.cursor c0 sessions write
.cursor c1 user_sessions write
        begin write
        open c0
        open c1
        now r3
        first c0, done
again:  key r0, c0
        value r1, c0
        column r2, r1, 1
        lt r4, r2, r3
        jump_if_not r4, keep
        column r5, r1, 0
        key_column r6, r0, 0
        make_key r7, r5..r6
        delete c1, r7
        delete c0, r0
keep:   next c0, again
done:   halt
";

/// SplitMix64, the generator of the book's data (chapter 3).
fn splitmix(s: &mut u64) -> u64 {
    platodb_vm::host::splitmix64(s)
}

/// A session: a 22-character token, a user from 1 to 100, and an
/// expiry within 30 days of December 2.
fn session(r: &mut u64) -> (String, i64, i64) {
    const B64: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let bits = [splitmix(r), splitmix(r), splitmix(r)];
    let token = (0..22)
        .map(|i| B64[((bits[i / 10] >> (6 * (i % 10))) & 63) as usize] as char)
        .collect();
    let user = 1 + (splitmix(r) % 100) as i64;
    let expires = DEC_02 + (splitmix(r) % (30 * DAY as u64)) as i64;
    (token, user, expires)
}

fn main() -> Result<()> {
    let file = std::env::args().nth(1).unwrap_or("sessions.db".into());
    let host = Fixed {
        now: DEC_02 + 15 * DAY,
        seed: 12,
        fuel: 100_000_000,
    };
    let db = Database::open_with(
        &OsVfs,
        Path::new(&file),
        Options::default(),
        Box::new(host),
    )?;
    use Type::{Int, Text, Timestamp};
    db.create_keyspace("sessions", &[Text], &[Int, Timestamp])?;
    db.create_keyspace("user_sessions", &[Int, Text], &[])?;

    // One statement, prepared once: 100 sessions, each put in both
    // keyspaces, one program and one transaction per run.
    let mut batch = Kv::batch();
    for _ in 0..100 {
        batch = batch.put("sessions").put("user_sessions");
    }
    let mut st = db.prepare(batch)?;
    println!(
        "batch: {} instructions, {} parameters",
        st.program().code.len(),
        st.params()
    );
    let mut r = 12u64;
    let mut first = None;
    for _ in 0..10 {
        let mut args = Vec::new();
        for _ in 0..100 {
            let (token, user, expires) = session(&mut r);
            first.get_or_insert((token.clone(), user));
            args.extend([Value::Text(token.clone()), Value::Int(user)]);
            args.extend([Value::Timestamp(expires), Value::Int(user)]);
            args.push(Value::Text(token));
        }
        st.bind_all(&args)?;
        while st.step()? {}
    }
    let s = st.stats().unwrap_or_default();
    println!(
        "last batch: {} changes, {} instructions",
        s.changes, s.steps
    );
    st.finalize();

    // One session by its token: open, prepare, bind, step, column.
    let (token, user) = first.expect("1,000 sessions were made");
    let mut get = db.prepare(Kv::get("sessions"))?;
    get.bind(0, Value::Text(token.clone()))?;
    if get.step()? {
        println!("{token}: user {}, expires {}", get.column(0), get.column(1));
    }

    // That user's sessions: a prefix scan of the hand-made index.
    let mut mine = db.prepare(Kv::scan("user_sessions").prefix(1))?;
    mine.bind(0, Value::Int(user))?;
    let mut n = 0;
    while mine.step()? {
        n += 1;
    }
    let s = mine.stats().unwrap_or_default();
    println!("user {user}: {n} sessions, {} instructions", s.steps);

    // Expiry: a verified program kept in the file, called by name.
    db.store_program(EXPIRE)?;
    let s = db.exec(Source::stored("expire"), &[], |_| {})?;
    println!(
        "expire at 2026-12-17: {} changes, {} instructions",
        s.changes, s.steps
    );
    for ks in ["sessions", "user_sessions"] {
        let s = db.exec(Kv::scan(ks), &[], |_| {})?;
        println!("{ks}: {} keys left", s.rows);
    }
    db.close()
}
