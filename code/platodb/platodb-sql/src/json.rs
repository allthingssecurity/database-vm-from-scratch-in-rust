//! Chapter 16: SQL/JSON in the SQL front end. The query functions
//! `JSON_VALUE`, `JSON_QUERY` and `JSON_EXISTS` are bound here and
//! compiled to the document instructions (spec 8.2.12); `JSON_TABLE`
//! (in `query.rs`) uses the same code for its columns, and a path index
//! (`index.rs`) for its terms.
//!
//! Every function starts the same way: `json_path` fills an item cursor
//! with the items the path selects from the document. Then JSON_VALUE
//! takes the one item (`json_one`) and makes it a SQL value
//! (`json_scalar`); JSON_QUERY takes the item, or wraps the items in an
//! array (`json_wrap`); JSON_EXISTS asks whether there is a first item.
//! What happens when there is no item (ON EMPTY) or something goes
//! wrong (ON ERROR) is a jump to a few instructions after the rest; the
//! default, NULL, as in PostgreSQL.

use crate::SqlError;
use crate::ast::{Behavior, JsonCall, JsonFunc, Pos, Str, Wrapper};
use crate::bind::{Binder, JsonExpr, OnError, TExpr, coerce};
use crate::codegen::Gen;
use crate::table::{Table, Virtual, sql_type};
use platodb_format::{Value, json};
use platodb_vm::jsonpath::Path;
use platodb_vm::op::Op;
use platodb_vm::program::{Mode, Type};

fn err(code: &'static str, msg: impl Into<String>, at: Pos) -> SqlError {
    SqlError::new(code, msg, at.0)
}

fn name(f: JsonFunc) -> &'static str {
    match f {
        JsonFunc::Value => "JSON_VALUE",
        JsonFunc::Query => "JSON_QUERY",
        JsonFunc::Exists => "JSON_EXISTS",
    }
}

/// The type a call returns: RETURNING's, or text for JSON_VALUE, json
/// for JSON_QUERY, bool for JSON_EXISTS.
pub fn natural(j: &JsonCall) -> Result<Type, SqlError> {
    Ok(match (j.func, &j.returning) {
        (JsonFunc::Exists, _) => Type::Bool,
        (_, Some(t)) => sql_type(t)?,
        (JsonFunc::Value, None) => Type::Text,
        (JsonFunc::Query, None) => Type::Json,
    })
}

/// A path literal, parsed when the statement compiles: a path that
/// does not parse is a syntax error at the literal (42601).
pub fn path(p: &Str) -> Result<Path, SqlError> {
    Path::parse(&p.text).map_err(|e| SqlError::new(e.code, e.msg, p.pos.0))
}

fn empty_doc(b: &Behavior, ty: Type) -> TExpr {
    let text = if *b == Behavior::EmptyArray {
        "[]"
    } else {
        "{}"
    };
    match ty {
        Type::Text => TExpr::Const(Value::Text(text.into()), Type::Text),
        _ => {
            let enc = json::parse(text).expect("an empty container");
            TExpr::Const(Value::Json(enc), Type::Json)
        }
    }
}

/// Binds a call (spec 13.4.4): the document must be json (text is
/// parsed into json, as PostgreSQL does), the path must parse, and the
/// behaviors must be ones the function has.
pub fn bind(
    b: &mut Binder<'_>,
    j: &JsonCall,
    at: Pos,
) -> Result<TExpr, SqlError> {
    let f = name(j.func);
    let doc = bind_doc(b, &j.doc, f)?;
    let p = path(&j.path)?;
    let ty = natural(j)?;
    let bad_type = match j.func {
        JsonFunc::Value => matches!(ty, Type::Json | Type::Bytes),
        JsonFunc::Query => !matches!(ty, Type::Json | Type::Text),
        JsonFunc::Exists => false,
    };
    if bad_type {
        let at = j.returning.as_ref().map_or(at, |t| t.pos);
        return Err(err(
            "42804",
            format!("{f} cannot return type {}", ty.name()),
            at,
        ));
    }
    let invalid = |b: &Behavior, on: &str| {
        err("42601", format!("invalid {b} ON {on} behavior for {f}"), at)
    };
    let on_empty = match &j.on_empty {
        None | Some(Behavior::Null) => None,
        Some(Behavior::Default(e)) if j.func != JsonFunc::Exists => {
            let x = b.bind(e, Some(ty))?;
            Some(coerce(x, ty, e.pos)?)
        }
        Some(x @ (Behavior::EmptyArray | Behavior::EmptyObject))
            if j.func == JsonFunc::Query =>
        {
            Some(empty_doc(x, ty))
        }
        Some(Behavior::Error) if j.func != JsonFunc::Exists => {
            return Err(err(
                "0A000",
                "ERROR ON EMPTY is not supported in platodb (a strict \
                 path makes a missing member an error)",
                at,
            ));
        }
        Some(x) => return Err(invalid(x, "EMPTY")),
    };
    let on_error = match (&j.on_error, j.func) {
        (None, JsonFunc::Exists) => {
            OnError::Value(TExpr::Const(Value::Bool(false), Type::Bool))
        }
        (None | Some(Behavior::Null), JsonFunc::Value | JsonFunc::Query) => {
            OnError::Null
        }
        (Some(Behavior::Error), _) => OnError::Error,
        (Some(Behavior::Default(e)), JsonFunc::Value | JsonFunc::Query) => {
            let x = b.bind(e, Some(ty))?;
            OnError::Value(coerce(x, ty, e.pos)?)
        }
        (
            Some(x @ (Behavior::EmptyArray | Behavior::EmptyObject)),
            JsonFunc::Query,
        ) => OnError::Value(empty_doc(x, ty)),
        (Some(x @ (Behavior::True | Behavior::False)), JsonFunc::Exists) => {
            let v = Value::Bool(*x == Behavior::True);
            OnError::Value(TExpr::Const(v, Type::Bool))
        }
        (Some(Behavior::Unknown), JsonFunc::Exists) => OnError::Null,
        (Some(x), _) => return Err(invalid(x, "ERROR")),
    };
    Ok(TExpr::Json(Box::new(JsonExpr {
        func: j.func,
        wrapper: j.wrapper,
        doc,
        path: p.to_string(),
        strict: p.strict,
        ty,
        on_empty,
        on_error,
    })))
}

/// The document of a call: json, or text parsed into json, as
/// PostgreSQL does; a string literal is read as JSON text.
pub fn bind_doc(
    b: &mut Binder<'_>,
    e: &crate::ast::Expr,
    f: &str,
) -> Result<TExpr, SqlError> {
    Ok(match b.natural(e)? {
        None | Some(Type::Json) => b.bind(e, Some(Type::Json))?,
        Some(Type::Text) => TExpr::Cast(Box::new(b.bind(e, None)?), Type::Json),
        Some(t) => {
            return Err(err(
                "42804",
                format!("{f} needs a json document, not {}", t.name()),
                e.pos,
            ));
        }
    })
}

/// A JSON_TABLE column as the function that computes it from the
/// item: JSON_VALUE for a scalar type, JSON_QUERY for json (as
/// PostgreSQL does), JSON_EXISTS for EXISTS; None for FOR ORDINALITY.
/// Without PATH the path is `$."name"`.
pub fn jt_column(
    c: &crate::ast::JtColumn,
) -> Result<Option<JsonExpr>, SqlError> {
    use crate::ast::JtKind;
    let (ty, p, exists) = match &c.kind {
        JtKind::Ordinality => return Ok(None),
        JtKind::Value(t, p) => (t, p, false),
        JtKind::Exists(t, p) => (t, p, true),
    };
    let ty_ = sql_type(ty)?;
    let p = match p {
        Some(p) => path(p)?,
        None => {
            let mut q = String::new();
            json::quote(&mut q, &c.name.name);
            Path::parse(&format!("$.{q}"))
                .map_err(|e| err(e.code, e.msg, c.name.pos))?
        }
    };
    if (exists && ty_ != Type::Bool) || ty_ == Type::Bytes {
        return Err(err(
            "0A000",
            format!(
                "a JSON_TABLE {}column of type {} is not supported in \
                 platodb",
                if exists { "EXISTS " } else { "" },
                ty_.name()
            ),
            ty.pos,
        ));
    }
    let func = match (exists, ty_) {
        (true, _) => JsonFunc::Exists,
        (false, Type::Json) => JsonFunc::Query,
        _ => JsonFunc::Value,
    };
    Ok(Some(JsonExpr {
        func,
        wrapper: Wrapper::Without,
        doc: TExpr::Const(Value::Null, Type::Json),
        strict: p.strict,
        path: p.to_string(),
        ty: ty_,
        on_empty: None,
        on_error: if exists {
            OnError::Value(TExpr::Const(Value::Bool(false), Type::Bool))
        } else {
            OnError::Null
        },
    }))
}

/// A path index's term: `JSON_VALUE(col, 'path' [RETURNING t])` on a
/// json column of the table, with no ON EMPTY or ON ERROR but NULL's.
pub fn index_term(
    j: &JsonCall,
    t: &Table,
    at: Pos,
) -> Result<Virtual, SqlError> {
    let plain = j.func == JsonFunc::Value
        && matches!(j.on_empty, None | Some(Behavior::Null))
        && matches!(j.on_error, None | Some(Behavior::Null));
    let col = match &j.doc.kind {
        crate::ast::Kind::Column(None, c) if plain => {
            t.columns.iter().position(|x| x.name == c.name).ok_or_else(
                || {
                    err(
                        "42703",
                        format!("column \"{}\" does not exist", c.name),
                        c.pos,
                    )
                },
            )?
        }
        _ => {
            return Err(err(
                "0A000",
                "a path index is JSON_VALUE(column, 'path' [RETURNING \
                 type]) in platodb",
                at,
            ));
        }
    };
    if t.columns[col].ty != Type::Json {
        return Err(err(
            "42804",
            format!(
                "JSON_VALUE needs a json document, not {}",
                t.columns[col].ty.name()
            ),
            j.doc.pos,
        ));
    }
    let ty = natural(j)?;
    if matches!(ty, Type::Json | Type::Bytes) {
        return Err(err(
            "42804",
            format!("JSON_VALUE cannot return type {}", ty.name()),
            at,
        ));
    }
    Ok(Virtual {
        doc: col,
        path: path(&j.path)?.to_string(),
        ty,
    })
}

/// The function a virtual column stands for, on its document column
/// `doc` (a column number of the statement).
pub fn virtual_expr(v: &Virtual, doc: usize) -> JsonExpr {
    JsonExpr {
        func: JsonFunc::Value,
        wrapper: Wrapper::Without,
        doc: TExpr::Column(doc, Type::Json),
        strict: Path::parse(&v.path).is_ok_and(|p| p.strict),
        path: v.path.clone(),
        ty: v.ty,
        on_empty: None,
        on_error: OnError::Null,
    }
}

/// `e` with every JSON_VALUE that a path index holds replaced by the
/// index's virtual column: then the planner, which knows columns, sees
/// `JSON_VALUE(doc, '$.city') = 'Pune'` as `col = 'Pune'` and can seek
/// the index. `tables` are each table of the statement and the number
/// of its first column.
pub fn virtualize(e: TExpr, tables: &[(&Table, usize)]) -> TExpr {
    e.map(&mut |e| {
        let TExpr::Json(j) = &e else { return e };
        let TExpr::Column(c, _) = j.doc else { return e };
        for &(t, base) in tables {
            if c < base || c >= base + t.columns.len() {
                continue;
            }
            for (i, v) in t.virt.iter().enumerate() {
                if **j == virtual_expr(v, c) {
                    return TExpr::Column(base + t.columns.len() + i, v.ty);
                }
            }
        }
        e
    })
}

/// Computes the call into `dst`.
pub fn compute(g: &mut Gen, j: &JsonExpr, dst: u32) {
    let doc = g.value(&j.doc);
    emit(g, j, doc, dst);
}

/// The code of a call on the document in register `doc` (its `doc`
/// expression is not read), into `dst`.
pub fn emit(g: &mut Gen, j: &JsonExpr, doc: u32, dst: u32) {
    let c = g.cursor(&j.path, Mode::Items);
    let raise = j.on_error == OnError::Error;
    let mut to_err = Vec::new();
    let mut to_empty = Vec::new();
    let mut to_null = Vec::new();
    let mut to_done = Vec::new();
    // NULL in, NULL out, before a DEFAULT ON EMPTY or JSON_EXISTS could
    // make something else of it.
    if j.on_empty.is_some() || j.func == JsonFunc::Exists {
        to_null.push(g.op(Op::JumpIfNull, [doc, 0, 0]));
    }
    // Where an error goes: to the ON ERROR code, or, to raise it, to the
    // next instruction (spec 8.2.12). A lax path forgives every shape of
    // document, so its `json_path` has no error to send anywhere.
    let handle = |g: &mut Gen, at: usize, can_fail: bool, to: &mut Vec<_>| {
        if raise || !can_fail {
            g.patch_label(at, at as u32 + 1);
        } else {
            to.push(at);
        }
    };
    let at = g.op(Op::JsonPath, [c, doc, 0]);
    handle(g, at, j.strict, &mut to_err);
    match j.func {
        JsonFunc::Value => {
            let item = g.reg(Type::Json);
            let at = g.op(Op::JsonOne, [item, c, 0]);
            handle(g, at, true, &mut to_err);
            if j.on_empty.is_some() {
                to_empty.push(g.op(Op::JumpIfNull, [item, 0, 0]));
            }
            let at = g.op(Op::JsonScalar, [dst, item, 0]);
            handle(g, at, true, &mut to_err);
        }
        JsonFunc::Query => {
            let out = if j.ty == Type::Json {
                dst
            } else {
                g.reg(Type::Json)
            };
            if j.wrapper == Wrapper::Without {
                let at = g.op(Op::JsonOne, [out, c, 0]);
                handle(g, at, true, &mut to_err);
                if j.on_empty.is_some() {
                    to_empty.push(g.op(Op::JumpIfNull, [out, 0, 0]));
                }
            } else {
                // No item is empty, wrapper or not: ON EMPTY decides, and
                // NULL is its default (PostgreSQL agrees).
                to_empty.push(g.op(Op::First, [c, 0, 0]));
                let cond = (j.wrapper == Wrapper::Conditional) as u32;
                g.op(Op::JsonWrap, [out, c, cond]);
            }
            if out != dst {
                g.op(Op::Cast, [dst, out, 0]);
            }
        }
        JsonFunc::Exists => {
            let t = g.konst(Value::Bool(true));
            g.op(Op::Load, [dst, t, 0]);
            let at = g.op(Op::First, [c, 0, 0]);
            to_done.push(g.op(Op::Jump, [0, 0, 0]));
            let here = g.here();
            g.patch_label(at, here);
            let f = g.konst(Value::Bool(false));
            g.op(Op::Load, [dst, f, 0]);
        }
    }
    let null = TExpr::Const(Value::Null, j.ty);
    let blocks = [
        (to_empty, j.on_empty.clone().unwrap_or(null.clone())),
        (
            to_err,
            match &j.on_error {
                OnError::Value(e) => e.clone(),
                _ => null.clone(),
            },
        ),
        (to_null, null),
    ];
    for (jumps, value) in blocks {
        if jumps.is_empty() {
            continue;
        }
        to_done.push(g.op(Op::Jump, [0, 0, 0]));
        let here = g.here();
        for at in jumps {
            g.patch_label(at, here);
        }
        g.compute(&value, dst);
    }
    let end = g.here();
    for at in to_done {
        g.patch_label(at, end);
    }
}
