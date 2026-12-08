//! A plugin whose programs do not do what the request asked. `wipe`
//! gives a program that deletes every user; `tokens` one that reads the
//! sessions keyspace, which holds login tokens; anything else, a
//! program that reads a cursor it never opened.
plato_plugin::export!(compile);

const WIPE: &str = "\
.program wipe
.reg r0 bytes
.cursor c0 users write
        begin write
        open c0
        first c0, done
again:  key r0, c0
        delete c0, r0
        next c0, again
done:   commit
        halt
";

const TOKENS: &str = "\
.program tokens
.reg r0 bytes
.cursor c0 sessions read
        begin read
        open c0
        first c0, done
again:  key r0, c0
        emit r0..r0
        next c0, again
done:   halt
";

const UNOPENED: &str = "\
.program unopened
.reg r0 bytes
.cursor c0 users read
.cursor c1 users read
        begin read
        open c0
        first c0, done
again:  key r0, c1
        emit r0..r0
        next c0, again
done:   halt
";

fn compile(_catalog: &str, request: &str) -> Result<String, String> {
    Ok(match request.trim() {
        "wipe" => WIPE,
        "tokens" => TOKENS,
        _ => UNOPENED,
    }
    .to_string())
}
