//! Chapter 22: the server through a socket, with a client of a few
//! dozen lines that writes and reads the protocol's messages itself:
//! startup, the simple and extended protocols, a transaction block that
//! meets a write conflict, and eight sessions committing at once under
//! group commit.
use platodb::Database;
use platodb_server::{Server, serve};
use platodb_vm::Fixed;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

fn start(name: &str) -> (String, PathBuf) {
    let dir = std::env::temp_dir()
        .join(format!("platodb-{}-wire-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("served.db");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let file = path.clone();
    let server = Server {
        open: Box::new(move || {
            let opts = platodb_store::Options {
                busy_timeout: Duration::from_secs(10),
                group_commit: true,
                ..Default::default()
            };
            let host = Fixed {
                now: 0,
                seed: 1,
                fuel: u64::MAX,
            };
            Database::open_os(&file, opts, Box::new(host))
                .map_err(|e| e.to_string())
        }),
        max_connections: 100,
    };
    std::thread::spawn(move || serve(listener, server));
    (addr, path)
}

struct Client(TcpStream);

/// One message from the server: its type byte and its body.
type Msg = (u8, Vec<u8>);

impl Client {
    fn connect(addr: &str, minor: u32) -> (Client, Vec<Msg>) {
        let mut c = Client(TcpStream::connect(addr).unwrap());
        let mut body = (3u32 << 16 | minor).to_be_bytes().to_vec();
        body.extend(b"user\0test\0database\0served\0\0");
        let mut m = (body.len() as u32 + 4).to_be_bytes().to_vec();
        m.extend(body);
        c.0.write_all(&m).unwrap();
        let got = c.until_ready();
        (c, got)
    }

    fn send(&mut self, tag: u8, body: &[u8]) {
        let mut m = vec![tag];
        m.extend((body.len() as u32 + 4).to_be_bytes());
        m.extend(body);
        self.0.write_all(&m).unwrap();
    }

    fn until_ready(&mut self) -> Vec<Msg> {
        let mut got = Vec::new();
        loop {
            let mut head = [0u8; 5];
            self.0.read_exact(&mut head).unwrap();
            let n = u32::from_be_bytes(head[1..].try_into().unwrap()) as usize;
            let mut body = vec![0u8; n - 4];
            self.0.read_exact(&mut body).unwrap();
            let done = head[0] == b'Z';
            got.push((head[0], body));
            if done {
                return got;
            }
        }
    }

    fn query(&mut self, sql: &str) -> Vec<Msg> {
        self.send(b'Q', &cstr(sql));
        self.until_ready()
    }
}

fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

/// The messages in a short form: `C SELECT 2`, `D a|b`, `E 40001`,
/// `Z T`, `T`, `1`, ...
fn short(msgs: &[Msg]) -> Vec<String> {
    msgs.iter()
        .filter(|(t, _)| !matches!(t, b'S' | b'K' | b'R'))
        .map(|(t, b)| match t {
            b'C' => format!("C {}", String::from_utf8_lossy(&b[..b.len() - 1])),
            b'Z' => format!("Z {}", b[0] as char),
            b'E' | b'N' => {
                let code = b
                    .split(|&x| x == 0)
                    .find(|f| f.first() == Some(&b'C'))
                    .map(|f| String::from_utf8_lossy(&f[1..]).into_owned());
                format!("{} {}", *t as char, code.unwrap_or_default())
            }
            b'D' => {
                let mut i = 2;
                let mut cols = Vec::new();
                for _ in 0..u16::from_be_bytes([b[0], b[1]]) {
                    let n = i32::from_be_bytes(b[i..i + 4].try_into().unwrap());
                    i += 4;
                    if n < 0 {
                        cols.push("NULL".to_string());
                    } else {
                        let n = n as usize;
                        cols.push(String::from_utf8_lossy(&b[i..i + n]).into());
                        i += n;
                    }
                }
                format!("D {}", cols.join("|"))
            }
            b't' => {
                let oids: Vec<String> = b[2..]
                    .chunks(4)
                    .map(|c| {
                        u32::from_be_bytes(c.try_into().unwrap()).to_string()
                    })
                    .collect();
                format!("t {}", oids.join(" "))
            }
            _ => (*t as char).to_string(),
        })
        .collect()
}

#[test]
fn startup_simple_and_extended() {
    let (addr, _) = start("simple");
    let (mut c, hello) = Client::connect(&addr, 0);
    assert_eq!(hello[0], (b'R', 0u32.to_be_bytes().to_vec()), "trust");
    assert!(
        hello
            .iter()
            .any(|(t, b)| *t == b'S' && b.starts_with(b"server_version\0"))
    );
    let key = hello.iter().find(|(t, _)| *t == b'K').unwrap();
    assert_eq!(key.1.len(), 8, "a 4-byte key under 3.0");
    assert_eq!(hello.last().unwrap(), &(b'Z', b"I".to_vec()));
    let (_, hello) = Client::connect(&addr, 2);
    let key = hello.iter().find(|(t, _)| *t == b'K').unwrap();
    assert_eq!(key.1.len(), 36, "a 32-byte key under 3.2");

    let got = c.query(
        "CREATE TABLE t (id int PRIMARY KEY, v text); \
         INSERT INTO t VALUES (1, 'a'), (2, 'b'); \
         SELECT v FROM t ORDER BY id",
    );
    assert_eq!(
        short(&got),
        [
            "C CREATE TABLE",
            "C INSERT 0 2",
            "T",
            "D a",
            "D b",
            "C SELECT 2",
            "Z I"
        ]
    );
    let got = c.query("SELECT nothing FROM t; SELECT 1");
    assert_eq!(short(&got), ["E 42703", "Z I"]);

    // Parse with no declared types: the compiler infers int8 (20).
    let mut parse = cstr("s1");
    parse.extend(cstr("SELECT v FROM t WHERE id = $1"));
    parse.extend(0u16.to_be_bytes());
    c.send(b'P', &parse);
    let mut d = vec![b'S'];
    d.extend(cstr("s1"));
    c.send(b'D', &d);
    let mut bind = cstr("");
    bind.extend(cstr("s1"));
    bind.extend(0u16.to_be_bytes()); // arguments in text
    bind.extend(1u16.to_be_bytes());
    bind.extend(1u32.to_be_bytes());
    bind.extend(b"2");
    bind.extend(0u16.to_be_bytes()); // results in text
    c.send(b'B', &bind);
    let mut exec = cstr("");
    exec.extend(0u32.to_be_bytes());
    c.send(b'E', &exec);
    c.send(b'S', &[]);
    assert_eq!(
        short(&c.until_ready()),
        ["1", "t 20", "T", "2", "D b", "C SELECT 1", "Z I"]
    );
}

#[test]
fn a_block_meets_a_write_conflict() {
    let (addr, _) = start("block");
    let (mut a, _) = Client::connect(&addr, 0);
    let (mut b, _) = Client::connect(&addr, 0);
    a.query("CREATE TABLE t (id int PRIMARY KEY, v int); INSERT INTO t VALUES (1, 10), (2, 20)");
    assert_eq!(short(&a.query("BEGIN")), ["C BEGIN", "Z T"]);
    assert_eq!(
        short(&a.query("SELECT v FROM t WHERE id = 1")),
        ["T", "D 10", "C SELECT 1", "Z T"]
    );
    // Another session commits while A's snapshot is open.
    assert_eq!(
        short(&b.query("UPDATE t SET v = 11 WHERE id = 1")),
        ["C UPDATE 1", "Z I"]
    );
    assert_eq!(
        short(&a.query("SELECT v FROM t WHERE id = 1")),
        ["T", "D 10", "C SELECT 1", "Z T"]
    );
    assert_eq!(
        short(&a.query("UPDATE t SET v = 21 WHERE id = 2")),
        ["E 40001", "Z E"]
    );
    assert_eq!(short(&a.query("SELECT 1")), ["E 25P02", "Z E"]);
    assert_eq!(short(&a.query("COMMIT")), ["C ROLLBACK", "Z I"]);
    assert_eq!(short(&a.query("COMMIT")), ["N 25P01", "C COMMIT", "Z I"]);
    assert_eq!(
        short(&a.query("SELECT v FROM t ORDER BY id")),
        ["T", "D 11", "D 20", "C SELECT 2", "Z I"]
    );
    // A block that writes first takes the writer lock: B waits for it.
    assert_eq!(
        short(&a.query("BEGIN; UPDATE t SET v = v + 1 WHERE id = 2")),
        ["C BEGIN", "C UPDATE 1", "Z T"]
    );
    let waiter = std::thread::spawn(move || {
        short(&b.query("UPDATE t SET v = v * 2 WHERE id = 2"))
    });
    std::thread::sleep(Duration::from_millis(200));
    assert!(!waiter.is_finished(), "B waits for A's writer lock");
    assert_eq!(short(&a.query("COMMIT")), ["C COMMIT", "Z I"]);
    assert_eq!(waiter.join().unwrap(), ["C UPDATE 1", "Z I"]);
    assert_eq!(
        short(&a.query("SELECT v FROM t WHERE id = 2")),
        ["T", "D 42", "C SELECT 1", "Z I"]
    );
}

#[test]
fn eight_sessions_commit_at_once() {
    let (addr, path) = start("group");
    let (mut c, _) = Client::connect(&addr, 0);
    c.query("CREATE TABLE g (k int PRIMARY KEY, who int)");
    let threads: Vec<_> = (0..8)
        .map(|who| {
            let addr = addr.clone();
            std::thread::spawn(move || {
                let (mut c, _) = Client::connect(&addr, 0);
                for i in 0..25 {
                    let got = c.query(&format!(
                        "INSERT INTO g VALUES ({}, {who})",
                        who * 100 + i
                    ));
                    assert_eq!(short(&got), ["C INSERT 0 1", "Z I"]);
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(
        short(&c.query("SELECT count(*), sum(who) FROM g")),
        ["T", "D 200|700", "C SELECT 1", "Z I"]
    );
    c.send(b'X', &[]); // Terminate
    // Every acknowledged commit is in the file for a new connection.
    let db = Database::open(&path).unwrap();
    let mut s = db
        .prepare(platodb::Source::sql("SELECT count(*) FROM g"))
        .unwrap();
    assert!(s.step().unwrap());
    assert_eq!(s.column(0), &platodb_format::Value::Int(200));
}
