use dq_engine::paths::db_path;
use dq_sql::{
    records::{self, Result},
    vectors,
};
use rusqlite::{Connection, OpenFlags};

use std::io::Read;

pub fn checked<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| {
        eprintln!("dq-sql: {e}");
        std::process::exit(1)
    })
}

/// A locator write failure must leave the retrieved document usable.
pub fn remember<'a>(rows: impl Iterator<Item = (&'a records::Handle, &'a str, &'a str)>) {
    let result = records::open().and_then(|db| records::register(&db, rows));
    if result.is_err() {
        eprintln!("note: local feedback storage unavailable, use URLs for retrieval");
    }
}

pub fn run(op: &str, args: &[String]) -> Result<()> {
    if args
        .iter()
        .any(|a| a != "--json" && !(op == "annotate-records" && a == "--human"))
    {
        return Err("unexpected option".into());
    }
    let mut buf = Vec::new();
    std::io::stdin().take(131073).read_to_end(&mut buf)?;
    if buf.len() > 131072 {
        return Err("request exceeds 128 KiB".into());
    }
    if op == "scan-index" {
        let mut session = dq_sql::session::Session::default();
        println!("{}", session.scan(serde_json::from_slice(&buf)?)?);
        return Ok(());
    }
    let conn = Connection::open_with_flags(db_path(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    vectors::register(&conn)?;
    let index = conn.unchecked_transaction()?;
    let mut db = records::open()?;
    let value = match op {
        "resolve-records" | "get-citations" => records::read(
            &index,
            &db,
            serde_json::from_slice(&buf)?,
            op == "get-citations",
        )?,
        "annotate-records" => records::annotate(
            &index,
            &mut db,
            serde_json::from_slice(&buf)?,
            args.iter().any(|a| a == "--human"),
        )?,
        "recall-records" => records::recall(&index, &db, serde_json::from_slice(&buf)?)?,
        _ => unreachable!(),
    };
    println!("{value}");
    Ok(())
}
