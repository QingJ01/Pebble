//! V31: `attachment_checks`, the messages whose attachment rows are known to
//! be all the server has. An image the body refers to may still be missing
//! (a reply often quotes images that were not sent along); without this record
//! such a message would be downloaded again on every sync. Messages stored
//! before are not listed, so each of them is checked once.

use super::{set_schema_version, table_exists};
use pebble_core::Result;
use rusqlite::Connection;

pub(super) fn apply_v31(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    // Partial test schemas may lack the table.
    if table_exists(&tx, "messages")? {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS attachment_checks (
                 message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE
             ) WITHOUT ROWID;",
        )?;
    }
    set_schema_version(&tx, 31)?;
    tx.commit()?;
    Ok(())
}
