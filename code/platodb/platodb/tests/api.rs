//! The library API and the key-value front end (chapter 12), on a
//! database in memory with a fixed host.
use platodb::{
    Database, Fixed, Kv, KvOp, Options, Source, Type, Value, kv, script,
};
use platodb_store::MemVfs;
use std::path::Path;

const HOST: Fixed = Fixed {
    now: 1_796_169_600_000_000,
    seed: 10,
    fuel: 100_000,
};

fn db(vfs: &MemVfs) -> Database {
    let p = Path::new("t.db");
    Database::open_with(vfs, p, Options::default(), Box::new(HOST)).unwrap()
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn social(d: &Database) {
    use Type::*;
    d.create_keyspace("sessions", &[Text], &[Int, Timestamp])
        .unwrap();
    d.create_keyspace("user_sessions", &[Int, Text], &[])
        .unwrap();
}

#[test]
fn put_get_delete_through_the_api() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    social(&d);
    let row = [Value::Int(42), Value::Timestamp(7)];
    d.put("sessions", &[text("Qa")], &row).unwrap();
    assert_eq!(
        d.get("sessions", &[text("Qa")]).unwrap(),
        Some(row.to_vec())
    );
    assert_eq!(d.get("sessions", &[text("Qb")]).unwrap(), None);
    assert!(d.delete("sessions", &[text("Qa")]).unwrap());
    assert!(!d.delete("sessions", &[text("Qa")]).unwrap());
    assert_eq!(d.get("sessions", &[text("Qa")]).unwrap(), None);
}

#[test]
fn prepare_bind_step_column() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    social(&d);
    let mut put = d.prepare(Kv::batch().put("user_sessions")).unwrap();
    for (u, t) in [(1, "a"), (2, "b"), (2, "c"), (3, "d")] {
        put.bind_all(&[Value::Int(u), text(t)]).unwrap();
        assert!(!put.step().unwrap());
    }
    put.finalize();
    let mut st = d.prepare(Kv::scan("user_sessions").prefix(1)).unwrap();
    st.bind(0, Value::Int(2)).unwrap();
    let mut got = Vec::new();
    while st.step().unwrap() {
        got.push(st.column(1).to_string());
    }
    assert_eq!(got, ["'b'", "'c'"]);
    assert_eq!(st.stats().unwrap().rows, 2);
}

#[test]
fn the_builder_and_the_text_make_the_same_program() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    social(&d);
    let pairs: [(KvOp, &str); 5] = [
        (Kv::get("sessions"), "get sessions 'Qa'"),
        (Kv::put("sessions"), "put sessions 'Qa' 1 ts:5"),
        (
            Kv::scan("sessions").from(1).limit(3).into(),
            "scan sessions from 'Q' limit 3",
        ),
        (
            Kv::scan("user_sessions").prefix(1).into(),
            "scan user_sessions prefix 42",
        ),
        (
            Kv::batch().put("sessions").put("user_sessions").into(),
            "batch put sessions 'Qa' 1 ts:5 ; put user_sessions 1 'Qa'",
        ),
    ];
    for (op, line) in pairs {
        let (parsed, _) = kv::parse(&kv::words(line)).unwrap();
        assert_eq!(parsed, op, "{line}");
        let a = d.compile(&Source::Kv(op)).unwrap().encode();
        let b = d.compile(&Source::Kv(parsed)).unwrap().encode();
        assert_eq!(a, b, "{line}");
    }
}

#[test]
fn every_program_the_front_end_makes_is_verified() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    social(&d);
    for line in [
        "get sessions 'a'",
        "get user_sessions 1 'a'",
        "put sessions 'a' 1 ts:1",
        "put user_sessions 1 'a'",
        "del sessions 'a'",
        "scan sessions",
        "scan sessions limit 2",
        "scan sessions from 'a'",
        "scan user_sessions prefix 1 limit 5",
        "scan user_sessions prefix 1 'a'",
        "batch put sessions 'a' 1 ts:1 ; del user_sessions 1 'a'",
    ] {
        let (op, _) = kv::parse(&kv::words(line)).unwrap();
        d.prepare(op).unwrap_or_else(|e| panic!("{line}: {e}"));
    }
}

#[test]
fn a_limited_scan_has_a_static_bound() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    social(&d);
    let p = d.compile(&Kv::scan("sessions").limit(3).into()).unwrap();
    let v = platodb_vm::verify(&p).unwrap();
    assert!(v.bound().is_some());
    let p = d.compile(&Kv::scan("sessions").into()).unwrap();
    assert!(platodb_vm::verify(&p).unwrap().bound().is_none());
}

#[test]
fn errors_name_the_keyspace() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    social(&d);
    let e = d.get("nosuch", &[text("a")]).unwrap_err();
    assert_eq!(e.code(), Some("42P01"));
    let e = d
        .create_keyspace("sessions", &[Type::Text], &[])
        .unwrap_err();
    assert_eq!(e.code(), Some("42P07"));
    let e = d.create_keyspace("Bad", &[Type::Text], &[]).unwrap_err();
    assert_eq!(e.code(), Some("42602"));
    let e = d.drop_keyspace("catalog").unwrap_err();
    assert_eq!(e.code(), Some("42939"));
    let e = d.put("sessions", &[Value::Int(1)], &[Value::Int(1), Value::Null]);
    assert_eq!(e.unwrap_err().code(), Some("42804"));
}

#[test]
fn dropping_a_keyspace_frees_its_pages() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    social(&d);
    let mut put = d.prepare(Kv::put("sessions")).unwrap();
    for i in 0..500 {
        let t = text(&format!("token-{i:05}"));
        put.bind_all(&[t, Value::Int(i), Value::Timestamp(i)])
            .unwrap();
        put.step().unwrap();
    }
    drop(put);
    let freed = d.drop_keyspace("sessions").unwrap();
    assert!(freed > 1, "{freed}");
    assert_eq!(
        d.get("sessions", &[text("x")]).unwrap_err().code(),
        Some("42P01")
    );
    let names: Vec<String> =
        d.keyspaces().unwrap().into_iter().map(|k| k.name).collect();
    assert_eq!(names, ["user_sessions"]);
}

#[test]
fn the_text_form_runs_commands() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    let none = |_: &str| None;
    let run = |line: &str| {
        script::command(&d, &kv::words(line), &none).map(|o| o.lines)
    };
    run("create sessions key=text value=int,timestamp").unwrap();
    run("put sessions 'a b' 1 ts:5").unwrap();
    assert_eq!(run("get sessions 'a b'").unwrap(), ["(1, ts:5)"]);
    assert_eq!(
        run("keyspaces").unwrap(),
        ["sessions (text) -> (int, timestamp)"]
    );
}
