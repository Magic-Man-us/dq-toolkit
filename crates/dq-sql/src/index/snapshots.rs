use super::{delete_code, failure, lower_hex, snapshot_name, state};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use std::path::Path;

/// The stage holds a catalog and only the freshly scanned rows. Keep document
/// vectors, surviving symbol IDs, and the last good rows of failed scans in place.
pub fn publish_snapshots(
    conn: &mut Connection,
    trees: &Path,
    stage: &Path,
) -> rusqlite::Result<()> {
    if conn.path().is_some_and(|p| Path::new(p) == stage)
        || !stage.is_file()
        || !stage.is_absolute()
        || stage.canonicalize().map_err(failure)? != stage
    {
        return Err(failure("invalid snapshot stage"));
    }
    conn.execute("ATTACH DATABASE ? AS batch", [stage.to_str()])?;
    let result = merge(conn, trees);
    let detached = conn.execute_batch("DETACH DATABASE batch");
    result.and(detached)
}

fn merge(conn: &mut Connection, trees: &Path) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (left, right) in [
        ("main.sources", "batch.baseline"),
        ("batch.baseline", "main.sources"),
    ] {
        if tx
            .prepare(&format!(
                "SELECT * FROM {left} EXCEPT SELECT * FROM {right}"
            ))?
            .exists([])?
        {
            return Err(failure("source catalog changed during staging"));
        }
    }
    let changes = {
        let mut stmt = tx.prepare(
            "SELECT name,root,revision,record_count,origin_type,location,
                    name IN (SELECT name FROM batch.replacements)
             FROM batch.sources WHERE kind='code'
             UNION ALL
             SELECT name,NULL,NULL,0,NULL,NULL,0 FROM main.sources
             WHERE kind='code' AND name NOT IN (SELECT name FROM batch.sources WHERE kind='code')",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, bool>(6)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let offset: i64 = tx.query_row("SELECT coalesce(max(id),0) FROM main.symbols", [], |r| {
        r.get(0)
    })?;
    for (name, root, revision, count, origin, location, replace) in changes {
        let before = state(&tx, &name)?;
        // A mixed catalog may contain independent working trees. Never alter them.
        if before.as_ref().is_some_and(|old| !old.managed()) {
            if replace || tx.prepare(
                "SELECT * FROM main.sources WHERE name=?1 EXCEPT SELECT * FROM batch.sources WHERE name=?1"
            )?.exists([&name])? {
                return Err(failure("cannot change an unmanaged source during publication"));
            }
            continue;
        }
        if !replace
            && before.as_ref().is_some_and(|old| {
                old.managed()
                    && old.root == root
                    && root.is_some()
                    && old.revision == revision
                    && old.count as i64 == count
                    && old.origin == origin
                    && old.local
                    && location.is_none()
            })
        {
            tx.execute("UPDATE main.sources SET meta=(SELECT meta FROM batch.sources WHERE name=?1) WHERE name=?1 AND kind='code'", [&name])?;
            continue;
        }
        if let Some(old) = &before {
            old.check_snapshot(trees, &name)?;
        }
        let Some(root) = root else {
            if before.is_none() || !tx.prepare("SELECT 1 FROM batch.retirements WHERE name=?1 AND name NOT IN (SELECT name FROM batch.sources)")?.exists([&name])? {
                return Err(failure("invalid retirement"));
            }
            delete_code(&tx, &name, None)?;
            tx.execute(
                "DELETE FROM main.sources WHERE name=? AND kind='code'",
                [&name],
            )?;
            continue;
        };
        let path = Path::new(&root);
        if snapshot_name(trees, path)? != name || location.is_some() {
            return Err(failure("unexpected snapshot owner"));
        }
        let same = before.as_ref().is_some_and(|old| {
            old.root.as_ref() == Some(&root) && old.count as i64 == count && old.origin == origin
        });
        let revised = before.as_ref().is_none_or(|old| old.revision != revision);
        if (replace || revised)
            && (!path.is_dir()
                || origin.as_deref() != Some("snapshot")
                || !revision.as_ref().is_some_and(|sha| lower_hex(sha, 40)))
        {
            return Err(failure("invalid snapshot revision"));
        }
        if replace {
            replace_rows(&tx, &name, count, offset)?;
        } else if !same || !tx.prepare(
            "SELECT 1 FROM main.sources s JOIN batch.sources b USING(name)
             WHERE s.name=? AND json_extract(s.meta,'$.gateway_scanner') =
                                json_extract(b.meta,'$.gateway_scanner')
               AND s.record_count=(SELECT count(*) FROM main.symbols WHERE kind='code' AND repo=s.name)"
        )?.exists([&name])? {
            return Err(failure("unverified snapshot reuse"));
        }
        tx.execute("INSERT OR REPLACE INTO main.sources SELECT * FROM batch.sources WHERE name=? AND kind='code'", [&name])?;
    }
    tx.commit()
}

fn replace_rows(tx: &Transaction<'_>, name: &str, count: i64, offset: i64) -> rusqlite::Result<()> {
    delete_code(tx, name, None)?;
    // One translation preserves the scanner's edge endpoints across all new rows.
    let inserted = tx.execute(
        "INSERT INTO main.symbols
         SELECT id+?1,repo,path,lang,signature,body,anchor,heading_level,url,kind,category,
                origin,symbol_kind,container,line,end_line,meta
         FROM batch.symbols WHERE repo=?2 AND kind='code' AND id>0 ORDER BY id",
        params![offset, name],
    )?;
    if inserted as i64 != count
        || tx
            .prepare(
                "SELECT 1 FROM batch.edges e
         LEFT JOIN batch.symbols s ON s.id=e.src AND s.repo=e.repo AND s.kind='code'
         LEFT JOIN batch.symbols d ON d.id=e.dst_id AND d.repo=e.repo AND d.kind='code'
         WHERE e.repo=? AND (s.id IS NULL OR (e.dst_id IS NOT NULL AND d.id IS NULL))",
            )?
            .exists([name])?
    {
        return Err(failure("incomplete snapshot rows"));
    }
    for table in ["defs", "refs"] {
        tx.execute(
            &format!("INSERT INTO main.{table} SELECT * FROM batch.{table} WHERE repo=?"),
            [name],
        )?;
    }
    tx.execute(
        "INSERT INTO main.edges SELECT repo,src+?1,dst_name,dst_id+?1,kind FROM batch.edges WHERE repo=?2",
        params![offset, name],
    )?;
    Ok(())
}
