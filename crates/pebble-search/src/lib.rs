pub mod schema;

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use pebble_core::traits::SearchHit;
use pebble_core::{Message, PebbleError, Result};
use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, Occur, Query, QueryParser, RangeQuery, TermQuery};
use tantivy::schema::Schema;
use tantivy::schema::Value;
use tantivy::{DateTime, Index, IndexWriter, ReloadPolicy, TantivyDocument, Term};

use schema::{build_schema, SearchSchema};

const SNIPPET_MAX_LEN: usize = 150;

fn schema_text_field_matches(
    existing_schema: &Schema,
    field_name: &str,
    tokenizer: &str,
    must_be_stored: bool,
) -> bool {
    let Ok(field) = existing_schema.get_field(field_name) else {
        return false;
    };

    let entry = existing_schema.get_field_entry(field);
    if must_be_stored && !entry.is_stored() {
        return false;
    }

    match entry.field_type() {
        tantivy::schema::FieldType::Str(text_opts) => text_opts
            .get_indexing_options()
            .is_some_and(|idx_opts| idx_opts.tokenizer() == tokenizer),
        _ => false,
    }
}

fn schema_needs_rebuild(existing_schema: &Schema) -> bool {
    !schema_text_field_matches(existing_schema, "body_text", schema::BODY_TOKENIZER, true)
        || !schema_text_field_matches(existing_schema, "subject", schema::NGRAM_TOKENIZER, true)
        || !schema_text_field_matches(
            existing_schema,
            "from_address",
            schema::NGRAM_TOKENIZER,
            true,
        )
        || !schema_text_field_matches(existing_schema, "from_name", schema::NGRAM_TOKENIZER, true)
        || !schema_text_field_matches(
            existing_schema,
            "to_addresses",
            schema::NGRAM_TOKENIZER,
            false,
        )
}

fn make_snippet(doc: &TantivyDocument, field: tantivy::schema::Field) -> String {
    let body = doc.get_first(field).and_then(|v| v.as_str()).unwrap_or("");
    if body.len() > SNIPPET_MAX_LEN {
        format!("{}…", &body[..body.floor_char_boundary(SNIPPET_MAX_LEN)])
    } else {
        body.to_string()
    }
}

/// Waits before each new try of a commit that hit a locked file.
const COMMIT_RETRY_DELAYS: [Duration; 4] = [
    Duration::from_millis(20),
    Duration::from_millis(60),
    Duration::from_millis(150),
    Duration::from_millis(400),
];

/// Every commit replaces `meta.json`. Windows refuses that while another
/// program has the file open (antivirus, Windows Search, backup and sync
/// tools all open the files a commit writes), and the commit fails with
/// "Access is denied" (os error 5) or a sharing violation (32, 33). Such a
/// lock lasts milliseconds, so the commit is worth trying again.
fn is_transient_file_lock(error: &tantivy::TantivyError) -> bool {
    let tantivy::TantivyError::IoError(io) = error else {
        return false;
    };
    io.kind() == std::io::ErrorKind::PermissionDenied
        || (cfg!(windows) && matches!(io.raw_os_error(), Some(32 | 33)))
}

/// Run `op`, trying again after each of `delays` while it fails on a
/// transient file lock.
///
/// Retrying a commit is safe: a failed meta write leaves the writer usable,
/// and the next commit writes a meta that covers everything committed so far.
fn retry_on_file_lock<T>(
    mut op: impl FnMut() -> tantivy::Result<T>,
    delays: &[Duration],
    mut wait: impl FnMut(Duration),
) -> tantivy::Result<T> {
    let mut delays = delays.iter();
    loop {
        match op() {
            Err(error) if is_transient_file_lock(&error) => {
                let Some(&delay) = delays.next() else {
                    return Err(error);
                };
                tracing::warn!(
                    "Search index commit hit a locked file, retrying in {delay:?}: {error}"
                );
                wait(delay);
            }
            result => return result,
        }
    }
}

fn commit_writer(writer: &mut IndexWriter) -> tantivy::Result<tantivy::Opstamp> {
    retry_on_file_lock(|| writer.commit(), &COMMIT_RETRY_DELAYS, std::thread::sleep)
}

/// The latest date a search bound may use: tantivy keeps dates as
/// nanoseconds in an i64, so a larger value in seconds would overflow.
pub const FAR_FUTURE_SECS: i64 = i64::MAX / 1_000_000_000;

pub struct AdvancedSearchParams<'a> {
    pub text: Option<&'a str>,
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
    pub subject: Option<&'a str>,
    pub date_from: Option<i64>,
    pub date_to: Option<i64>,
    pub has_attachment: Option<bool>,
    pub folder_id: Option<&'a str>,
    /// Only these accounts (all when empty).
    pub account_ids: &'a [String],
    pub limit: usize,
}

pub struct TantivySearch {
    index: Index,
    writer: Mutex<IndexWriter>,
    schema: SearchSchema,
    reader: tantivy::IndexReader,
    needs_reindex: bool,
}

impl TantivySearch {
    pub fn open(index_path: &Path) -> Result<Self> {
        let ss = build_schema();

        let create_fresh = |path: &Path, schema: &Schema| -> Result<Index> {
            let _ = std::fs::remove_dir_all(path);
            std::fs::create_dir_all(path)
                .map_err(|e| PebbleError::Storage(format!("Failed to create index dir: {e}")))?;
            let idx = Index::create_in_dir(path, schema.clone())
                .map_err(|e| PebbleError::Storage(format!("Failed to create index: {e}")))?;
            schema::register_tokenizers(&idx);
            Ok(idx)
        };

        let mut needs_reindex = false;
        let index = if index_path.exists() {
            match Index::open_in_dir(index_path) {
                Ok(idx) => {
                    schema::register_tokenizers(&idx);

                    // Rebuild when tokenizer schema changed. Existing tokens were
                    // produced by the old analyzer, so swapping the runtime
                    // analyzer alone is not enough for already indexed mail.
                    let needs_rebuild = schema_needs_rebuild(&idx.schema());

                    if needs_rebuild {
                        tracing::info!("Search index schema outdated, rebuilding...");
                        needs_reindex = true;
                        create_fresh(index_path, &ss.schema)?
                    } else {
                        idx
                    }
                }
                Err(_) => create_fresh(index_path, &ss.schema)?,
            }
        } else {
            create_fresh(index_path, &ss.schema)?
        };

        let writer = index
            .writer(50_000_000)
            .map_err(|e| PebbleError::Internal(format!("Failed to create writer: {e}")))?;

        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::OnCommitWithDelay)
            .try_into()
            .map_err(|e| PebbleError::Internal(format!("Failed to create reader: {e}")))?;

        Ok(Self {
            index,
            writer: Mutex::new(writer),
            schema: ss,
            reader,
            needs_reindex,
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let ss = build_schema();
        let index = Index::create_in_ram(ss.schema.clone());
        schema::register_tokenizers(&index);

        let writer = index
            .writer(15_000_000)
            .map_err(|e| PebbleError::Internal(format!("Failed to create writer: {e}")))?;

        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::OnCommitWithDelay)
            .try_into()
            .map_err(|e| PebbleError::Internal(format!("Failed to create reader: {e}")))?;

        Ok(Self {
            index,
            writer: Mutex::new(writer),
            schema: ss,
            reader,
            needs_reindex: false,
        })
    }

    /// Returns true if the index was rebuilt due to schema changes and needs re-population.
    pub fn needs_reindex(&self) -> bool {
        self.needs_reindex
    }

    /// Returns the number of documents in the index.
    pub fn doc_count(&self) -> u64 {
        let searcher = self.reader.searcher();
        searcher.num_docs()
    }

    pub fn index_message(&self, msg: &Message, folder_ids: &[String]) -> Result<()> {
        let ss = &self.schema;
        let mut doc = TantivyDocument::default();

        doc.add_text(ss.message_id, &msg.id);
        doc.add_text(ss.subject, &msg.subject);
        doc.add_text(ss.body_text, &msg.body_text);
        doc.add_text(ss.from_address, &msg.from_address);
        doc.add_text(ss.from_name, &msg.from_name);

        let to_text: Vec<String> = msg
            .to_list
            .iter()
            .chain(msg.cc_list.iter())
            .chain(msg.bcc_list.iter())
            .map(|ea| {
                if let Some(name) = &ea.name {
                    format!("{} {}", name, ea.address)
                } else {
                    ea.address.clone()
                }
            })
            .collect();
        doc.add_text(ss.to_addresses, to_text.join(" "));

        doc.add_date(ss.date, DateTime::from_timestamp_secs(msg.date));

        for fid in folder_ids {
            doc.add_text(ss.folder_id, fid);
        }
        doc.add_text(ss.account_id, &msg.account_id);
        doc.add_text(
            ss.has_attachment,
            if msg.has_attachments { "true" } else { "false" },
        );

        let writer = self
            .writer
            .lock()
            .map_err(|e| PebbleError::Internal(format!("Lock poisoned: {e}")))?;

        writer.delete_term(Term::from_field_text(ss.message_id, &msg.id));
        writer
            .add_document(doc)
            .map_err(|e| PebbleError::Internal(format!("Failed to add document: {e}")))?;

        Ok(())
    }

    pub fn index_messages_batch(&self, messages: &[(Message, Vec<String>)]) -> Result<()> {
        let ss = &self.schema;
        let writer = self
            .writer
            .lock()
            .map_err(|e| PebbleError::Internal(format!("Lock poisoned: {e}")))?;

        for (msg, folder_ids) in messages {
            let mut doc = TantivyDocument::default();
            doc.add_text(ss.message_id, &msg.id);
            doc.add_text(ss.subject, &msg.subject);
            doc.add_text(ss.body_text, &msg.body_text);
            doc.add_text(ss.from_address, &msg.from_address);
            doc.add_text(ss.from_name, &msg.from_name);

            let to_text: Vec<String> = msg
                .to_list
                .iter()
                .chain(msg.cc_list.iter())
                .chain(msg.bcc_list.iter())
                .map(|ea| match &ea.name {
                    Some(name) => format!("{} {}", name, ea.address),
                    None => ea.address.clone(),
                })
                .collect();
            doc.add_text(ss.to_addresses, to_text.join(" "));
            doc.add_date(ss.date, DateTime::from_timestamp_secs(msg.date));
            for fid in folder_ids {
                doc.add_text(ss.folder_id, fid);
            }
            doc.add_text(ss.account_id, &msg.account_id);
            doc.add_text(
                ss.has_attachment,
                if msg.has_attachments { "true" } else { "false" },
            );

            writer.delete_term(Term::from_field_text(ss.message_id, &msg.id));
            writer
                .add_document(doc)
                .map_err(|e| PebbleError::Internal(format!("Failed to add document: {e}")))?;
        }
        Ok(())
    }

    pub fn commit(&self) -> Result<()> {
        let mut writer = self
            .writer
            .lock()
            .map_err(|e| PebbleError::Internal(format!("Lock poisoned: {e}")))?;

        commit_writer(&mut writer)
            .map_err(|e| PebbleError::Internal(format!("Failed to commit: {e}")))?;

        // Force the cached reader to pick up the newly committed segments immediately
        self.reader
            .reload()
            .map_err(|e| PebbleError::Internal(format!("Failed to reload reader: {e}")))?;

        Ok(())
    }

    pub fn remove_message(&self, message_id: &str) -> Result<()> {
        let writer = self
            .writer
            .lock()
            .map_err(|e| PebbleError::Internal(format!("Lock poisoned: {e}")))?;
        writer.delete_term(Term::from_field_text(self.schema.message_id, message_id));
        Ok(())
    }

    /// Remove all documents for an account from the search index.
    pub fn delete_by_account(&self, account_id: &str) -> Result<()> {
        let mut writer = self
            .writer
            .lock()
            .map_err(|e| PebbleError::Internal(format!("Lock poisoned: {e}")))?;
        writer.delete_term(Term::from_field_text(self.schema.account_id, account_id));
        commit_writer(&mut writer)
            .map_err(|e| PebbleError::Internal(format!("Failed to commit: {e}")))?;
        drop(writer);
        self.reader
            .reload()
            .map_err(|e| PebbleError::Internal(format!("Failed to reload reader: {e}")))?;
        Ok(())
    }

    pub fn search(&self, query_text: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let ss = &self.schema;

        let searcher = self.reader.searcher();

        let query_parser = QueryParser::for_index(
            &self.index,
            vec![ss.subject, ss.body_text, ss.from_address, ss.from_name],
        );

        let query = query_parser
            .parse_query(query_text)
            .map_err(|e| PebbleError::Internal(format!("Failed to parse query: {e}")))?;

        let top_docs = searcher
            .search(&query, &TopDocs::with_limit(limit))
            .map_err(|e| PebbleError::Internal(format!("Search failed: {e}")))?;

        let mut hits = Vec::with_capacity(top_docs.len());
        for (score, doc_addr) in top_docs {
            let doc: TantivyDocument = searcher
                .doc(doc_addr)
                .map_err(|e| PebbleError::Internal(format!("Failed to retrieve doc: {e}")))?;

            let message_id = doc
                .get_first(ss.message_id)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let snippet = make_snippet(&doc, ss.body_text);

            let subject = doc
                .get_first(ss.subject)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let from_address = doc
                .get_first(ss.from_address)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let from_name = doc
                .get_first(ss.from_name)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let date = doc
                .get_first(ss.date)
                .and_then(|v| v.as_datetime())
                .map(|dt| dt.into_timestamp_secs());

            hits.push(SearchHit {
                message_id,
                score,
                snippet,
                subject,
                from_address,
                from_name,
                date,
                account_id: None,
            });
        }

        Ok(hits)
    }

    /// How many indexed messages match `params` (its `limit` is ignored).
    /// Cheap: nothing is loaded.
    pub fn advanced_count(&self, params: &AdvancedSearchParams<'_>) -> Result<usize> {
        self.snapshot().count(params)
    }

    pub fn advanced_search(&self, params: AdvancedSearchParams<'_>) -> Result<Vec<SearchHit>> {
        self.snapshot().search(&params)
    }

    /// One consistent view of the index: counts and searches through it all
    /// see the same documents, even if a commit lands in between.
    pub fn snapshot(&self) -> Snapshot<'_> {
        Snapshot {
            engine: self,
            searcher: self.reader.searcher(),
        }
    }

    /// The query for `params`; `None` when nothing was asked for.
    fn advanced_query(&self, params: &AdvancedSearchParams<'_>) -> Result<Option<BooleanQuery>> {
        let AdvancedSearchParams {
            text,
            from,
            to,
            subject,
            date_from,
            date_to,
            has_attachment,
            folder_id,
            account_ids,
            limit: _,
        } = *params;
        let ss = &self.schema;

        let mut sub_queries: Vec<(Occur, Box<dyn Query>)> = Vec::new();

        // Helper: parse a text query against specific fields
        let parse_text_query =
            |fields: Vec<tantivy::schema::Field>, q: &str| -> Result<Box<dyn Query>> {
                let parser = QueryParser::for_index(&self.index, fields);
                parser
                    .parse_query(q)
                    .map_err(|e| PebbleError::Internal(format!("Failed to parse query: {e}")))
            };

        if let Some(q) = text {
            if !q.is_empty() {
                let query = parse_text_query(
                    vec![ss.subject, ss.body_text, ss.from_address, ss.from_name],
                    q,
                )?;
                sub_queries.push((Occur::Must, query));
            }
        }

        if let Some(q) = from {
            if !q.is_empty() {
                let query = parse_text_query(vec![ss.from_address, ss.from_name], q)?;
                sub_queries.push((Occur::Must, query));
            }
        }

        if let Some(q) = to {
            if !q.is_empty() {
                let query = parse_text_query(vec![ss.to_addresses], q)?;
                sub_queries.push((Occur::Must, query));
            }
        }

        if let Some(q) = subject {
            if !q.is_empty() {
                let query = parse_text_query(vec![ss.subject], q)?;
                sub_queries.push((Occur::Must, query));
            }
        }

        // Date range filter
        if date_from.is_some() || date_to.is_some() {
            let lower = date_from
                .map(DateTime::from_timestamp_secs)
                .unwrap_or(DateTime::from_timestamp_secs(0));
            let upper = date_to
                .map(DateTime::from_timestamp_secs)
                .unwrap_or(DateTime::from_timestamp_secs(FAR_FUTURE_SECS));

            let range_query = RangeQuery::new_date_bounds(
                "date".to_string(),
                std::ops::Bound::Included(lower),
                std::ops::Bound::Included(upper),
            );
            sub_queries.push((Occur::Must, Box::new(range_query)));
        }

        // Has attachment filter
        if let Some(has_att) = has_attachment {
            let val = if has_att { "true" } else { "false" };
            let term = Term::from_field_text(ss.has_attachment, val);
            let term_query = TermQuery::new(term, tantivy::schema::IndexRecordOption::Basic);
            sub_queries.push((Occur::Must, Box::new(term_query)));
        }

        // Folder filter
        if let Some(fid) = folder_id {
            if !fid.is_empty() {
                let term = Term::from_field_text(ss.folder_id, fid);
                let term_query = TermQuery::new(term, tantivy::schema::IndexRecordOption::Basic);
                sub_queries.push((Occur::Must, Box::new(term_query)));
            }
        }

        // If no sub-queries, there is nothing to look for
        if sub_queries.is_empty() {
            return Ok(None);
        }

        // Account filter (narrows a query; never a query on its own).
        if !account_ids.is_empty() {
            let accounts: Vec<(Occur, Box<dyn Query>)> = account_ids
                .iter()
                .map(|id| {
                    let term = Term::from_field_text(ss.account_id, id);
                    (
                        Occur::Should,
                        Box::new(TermQuery::new(
                            term,
                            tantivy::schema::IndexRecordOption::Basic,
                        )) as Box<dyn Query>,
                    )
                })
                .collect();
            sub_queries.push((Occur::Must, Box::new(BooleanQuery::new(accounts))));
        }

        Ok(Some(BooleanQuery::new(sub_queries)))
    }

    pub fn clear_index(&self) -> Result<()> {
        let mut writer = self
            .writer
            .lock()
            .map_err(|e| PebbleError::Internal(format!("Lock poisoned: {e}")))?;

        writer
            .delete_all_documents()
            .map_err(|e| PebbleError::Internal(format!("Failed to delete documents: {e}")))?;

        commit_writer(&mut writer)
            .map_err(|e| PebbleError::Internal(format!("Failed to commit after clear: {e}")))?;

        drop(writer); // release lock before reloading reader
        self.reader
            .reload()
            .map_err(|e| PebbleError::Internal(format!("Failed to reload reader: {e}")))?;

        Ok(())
    }
}

/// A fixed view of the index (see [`TantivySearch::snapshot`]).
pub struct Snapshot<'a> {
    engine: &'a TantivySearch,
    searcher: tantivy::Searcher,
}

impl Snapshot<'_> {
    /// How many messages in this view match `params` (`limit` is ignored).
    pub fn count(&self, params: &AdvancedSearchParams<'_>) -> Result<usize> {
        let Some(query) = self.engine.advanced_query(params)? else {
            return Ok(0);
        };
        self.searcher
            .search(&query, &tantivy::collector::Count)
            .map_err(|e| PebbleError::Internal(format!("Search failed: {e}")))
    }

    /// The `params.limit` most relevant matches in this view.
    pub fn search(&self, params: &AdvancedSearchParams<'_>) -> Result<Vec<SearchHit>> {
        let ss = &self.engine.schema;
        let searcher = &self.searcher;
        let Some(bool_query) = self.engine.advanced_query(params)? else {
            return Ok(Vec::new());
        };
        let limit = params.limit;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let top_docs = searcher
            .search(&bool_query, &TopDocs::with_limit(limit))
            .map_err(|e| PebbleError::Internal(format!("Search failed: {e}")))?;
        let mut hits = Vec::with_capacity(top_docs.len());
        for (score, doc_addr) in top_docs {
            let doc: TantivyDocument = searcher
                .doc(doc_addr)
                .map_err(|e| PebbleError::Internal(format!("Failed to retrieve doc: {e}")))?;

            let message_id = doc
                .get_first(ss.message_id)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let snippet = make_snippet(&doc, ss.body_text);

            let subject = doc
                .get_first(ss.subject)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let from_address = doc
                .get_first(ss.from_address)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let from_name = doc
                .get_first(ss.from_name)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let date = doc
                .get_first(ss.date)
                .and_then(|v| v.as_datetime())
                .map(|dt| dt.into_timestamp_secs());

            hits.push(SearchHit {
                message_id,
                score,
                snippet,
                subject,
                from_address,
                from_name,
                date,
                account_id: None,
            });
        }

        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pebble_core::EmailAddress;
    use std::time::Duration;

    fn locked_file_error() -> tantivy::TantivyError {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Access is denied. (os error 5)",
        )
        .into()
    }

    #[test]
    fn commit_is_retried_while_a_file_is_locked() {
        let mut attempts = 0;
        let mut waits = Vec::new();
        let result = retry_on_file_lock(
            || {
                attempts += 1;
                if attempts < 3 {
                    Err(locked_file_error())
                } else {
                    Ok(7)
                }
            },
            &COMMIT_RETRY_DELAYS,
            |delay| waits.push(delay),
        );

        assert_eq!(result.unwrap(), 7);
        assert_eq!(attempts, 3);
        assert_eq!(waits, COMMIT_RETRY_DELAYS[..2]);
    }

    #[test]
    fn commit_gives_up_once_the_retries_run_out() {
        let mut attempts = 0;
        let result: tantivy::Result<()> = retry_on_file_lock(
            || {
                attempts += 1;
                Err(locked_file_error())
            },
            &COMMIT_RETRY_DELAYS,
            |_| {},
        );

        assert!(is_transient_file_lock(&result.unwrap_err()));
        assert_eq!(attempts, COMMIT_RETRY_DELAYS.len() + 1);
    }

    #[test]
    fn other_commit_errors_are_not_retried() {
        let mut attempts = 0;
        let result: tantivy::Result<()> = retry_on_file_lock(
            || {
                attempts += 1;
                Err(
                    std::io::Error::new(std::io::ErrorKind::NotFound, "index directory is gone")
                        .into(),
                )
            },
            &COMMIT_RETRY_DELAYS,
            |_| panic!("only a locked file is worth retrying"),
        );

        assert!(result.is_err());
        assert_eq!(attempts, 1);
    }

    fn remove_test_index_dir(path: &Path) {
        let mut last_error = None;
        for _ in 0..5 {
            match std::fs::remove_dir_all(path) {
                Ok(()) => return,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
                Err(err) => {
                    last_error = Some(err);
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }

        if let Some(err) = last_error {
            eprintln!(
                "failed to remove search test index dir {}: {err}",
                path.display()
            );
        }
    }

    fn make_test_message(id: &str, subject: &str, body: &str, from: &str) -> Message {
        Message {
            id: id.to_string(),
            account_id: "account-1".to_string(),
            remote_id: id.to_string(),
            message_id_header: None,
            in_reply_to: None,
            references_header: None,
            thread_id: None,
            subject: subject.to_string(),
            snippet: subject.to_string(),
            from_address: from.to_string(),
            from_name: "Test Sender".to_string(),
            to_list: vec![EmailAddress {
                name: Some("Recipient".to_string()),
                address: "recipient@example.com".to_string(),
            }],
            cc_list: vec![],
            bcc_list: vec![],
            body_text: body.to_string(),
            body_html_raw: String::new(),
            has_attachments: false,
            is_read: false,
            is_starred: false,
            is_draft: false,
            date: 1_700_000_000,
            remote_version: None,
            is_deleted: false,
            deleted_at: None,
            created_at: 1_700_000_000,
            updated_at: 1_700_000_000,
        }
    }

    #[test]
    fn test_index_and_search_by_subject() {
        let engine = TantivySearch::open_in_memory().unwrap();
        let msg = make_test_message(
            "msg-1",
            "Invoice from Acme Corp",
            "Please find attached invoice.",
            "billing@acme.com",
        );
        engine.index_message(&msg, &["inbox".to_string()]).unwrap();
        engine.commit().unwrap();

        let hits = engine.search("Invoice", 10).unwrap();
        assert!(!hits.is_empty(), "expected at least one hit");
        assert_eq!(hits[0].message_id, "msg-1");
    }

    #[test]
    fn search_hits_carry_the_sender_name() {
        let engine = TantivySearch::open_in_memory().unwrap();
        let msg = make_test_message("msg-name", "Quarterly plan", "body", "eve@example.test");
        engine.index_message(&msg, &["inbox".to_string()]).unwrap();
        engine.commit().unwrap();

        let hits = engine.search("Quarterly", 10).unwrap();
        assert_eq!(hits[0].from_name.as_deref(), Some("Test Sender"));
        assert_eq!(hits[0].from_address.as_deref(), Some("eve@example.test"));
    }

    #[test]
    fn test_subject_search_is_case_insensitive() {
        let engine = TantivySearch::open_in_memory().unwrap();
        let msg = make_test_message(
            "msg-case-subject",
            "Invoice from Acme Corp",
            "Please find attached invoice.",
            "billing@acme.com",
        );
        engine.index_message(&msg, &["inbox".to_string()]).unwrap();
        engine.commit().unwrap();

        let general_hits = engine.search("invoice", 10).unwrap();
        assert_eq!(general_hits.len(), 1);
        assert_eq!(general_hits[0].message_id, "msg-case-subject");

        let subject_hits = engine
            .advanced_search(AdvancedSearchParams {
                text: None,
                from: None,
                to: None,
                subject: Some("invoice"),
                date_from: None,
                date_to: None,
                has_attachment: None,
                folder_id: None,
                account_ids: &[],
                limit: 10,
            })
            .unwrap();
        assert_eq!(subject_hits.len(), 1);
        assert_eq!(subject_hits[0].message_id, "msg-case-subject");
    }

    #[test]
    fn test_old_short_field_tokenizer_schema_triggers_reindex() {
        let unique = format!(
            "pebble-search-old-tokenizer-{}-{}",
            std::process::id(),
            pebble_core::new_id()
        );
        let index_dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&index_dir).unwrap();

        let mut builder = Schema::builder();
        let old_ngram_stored = tantivy::schema::TextOptions::default()
            .set_indexing_options(
                tantivy::schema::TextFieldIndexing::default()
                    .set_tokenizer("ngram3")
                    .set_index_option(tantivy::schema::IndexRecordOption::WithFreqsAndPositions),
            )
            .set_stored();
        let old_ngram_only = tantivy::schema::TextOptions::default().set_indexing_options(
            tantivy::schema::TextFieldIndexing::default()
                .set_tokenizer("ngram3")
                .set_index_option(tantivy::schema::IndexRecordOption::WithFreqsAndPositions),
        );
        let body_stored = tantivy::schema::TextOptions::default()
            .set_indexing_options(
                tantivy::schema::TextFieldIndexing::default()
                    .set_tokenizer(schema::BODY_TOKENIZER)
                    .set_index_option(tantivy::schema::IndexRecordOption::WithFreqsAndPositions),
            )
            .set_stored();
        builder.add_text_field(
            "message_id",
            tantivy::schema::STRING | tantivy::schema::STORED,
        );
        builder.add_text_field("subject", old_ngram_stored.clone());
        builder.add_text_field("body_text", body_stored);
        builder.add_text_field("from_address", old_ngram_stored.clone());
        builder.add_text_field("from_name", old_ngram_stored);
        builder.add_text_field("to_addresses", old_ngram_only);
        builder.add_date_field(
            "date",
            tantivy::schema::DateOptions::from(tantivy::schema::INDEXED | tantivy::schema::STORED)
                .set_precision(tantivy::DateTimePrecision::Seconds),
        );
        builder.add_text_field("folder_id", tantivy::schema::STRING);
        builder.add_text_field("account_id", tantivy::schema::STRING);
        builder.add_text_field("has_attachment", tantivy::schema::STRING);

        Index::create_in_dir(&index_dir, builder.build()).unwrap();

        {
            let engine = TantivySearch::open(&index_dir).unwrap();
            assert!(
                engine.needs_reindex(),
                "old case-sensitive short-field tokenizer should force a rebuild"
            );
        }

        remove_test_index_dir(&index_dir);
    }

    #[test]
    fn test_search_by_body() {
        let engine = TantivySearch::open_in_memory().unwrap();
        let msg = make_test_message(
            "msg-2",
            "Meeting notes",
            "quarterly budget review discussion",
            "boss@company.com",
        );
        engine.index_message(&msg, &["inbox".to_string()]).unwrap();
        engine.commit().unwrap();

        let hits = engine.search("quarterly budget", 10).unwrap();
        assert!(!hits.is_empty(), "expected body search to find the message");
        assert_eq!(hits[0].message_id, "msg-2");
    }

    #[test]
    fn test_search_by_from() {
        let engine = TantivySearch::open_in_memory().unwrap();
        let msg = make_test_message(
            "msg-3",
            "Hello there",
            "Just checking in.",
            "alice@wonderland.org",
        );
        engine.index_message(&msg, &["inbox".to_string()]).unwrap();
        engine.commit().unwrap();

        let hits = engine.search("wonderland", 10).unwrap();
        assert!(
            !hits.is_empty(),
            "expected from_address search to find the message"
        );
        assert_eq!(hits[0].message_id, "msg-3");
    }

    #[test]
    fn test_search_no_results() {
        let engine = TantivySearch::open_in_memory().unwrap();
        let msg = make_test_message(
            "msg-4",
            "Ordinary message",
            "Nothing special here.",
            "user@example.com",
        );
        engine.index_message(&msg, &["inbox".to_string()]).unwrap();
        engine.commit().unwrap();

        let hits = engine.search("xyzzy_nonexistent_term_42", 10).unwrap();
        assert!(hits.is_empty(), "expected no results for nonexistent term");
    }

    #[test]
    fn test_clear_index() {
        let engine = TantivySearch::open_in_memory().unwrap();
        let msg = make_test_message(
            "msg-5",
            "Clearable message",
            "This will be deleted.",
            "temp@example.com",
        );
        engine.index_message(&msg, &["inbox".to_string()]).unwrap();
        engine.commit().unwrap();

        // Verify indexed
        let hits_before = engine.search("Clearable", 10).unwrap();
        assert!(!hits_before.is_empty(), "expected message before clear");

        engine.clear_index().unwrap();

        let hits_after = engine.search("Clearable", 10).unwrap();
        assert!(hits_after.is_empty(), "expected no results after clear");
    }

    #[test]
    fn test_reindex_same_message_replaces_old_document() {
        let engine = TantivySearch::open_in_memory().unwrap();
        let mut msg = make_test_message("msg-6", "Old subject", "old body", "sender@example.com");

        engine.index_message(&msg, &["inbox".to_string()]).unwrap();
        engine.commit().unwrap();

        msg.subject = "New subject".to_string();
        msg.body_text = "new body".to_string();
        engine
            .index_message(&msg, &["archive".to_string()])
            .unwrap();
        engine.commit().unwrap();

        let old_hits = engine.search("Old", 10).unwrap();
        assert!(old_hits.is_empty(), "expected old document to be replaced");

        let new_hits = engine.search("New", 10).unwrap();
        assert_eq!(new_hits.len(), 1, "expected one replacement document");

        let inbox_hits = engine
            .advanced_search(AdvancedSearchParams {
                text: Some("New"),
                from: None,
                to: None,
                subject: None,
                date_from: None,
                date_to: None,
                has_attachment: None,
                folder_id: Some("inbox"),
                account_ids: &[],
                limit: 10,
            })
            .unwrap();
        assert!(
            inbox_hits.is_empty(),
            "expected old folder mapping to be replaced"
        );
    }

    #[test]
    fn test_search_cjk_chinese() {
        let engine = TantivySearch::open_in_memory().unwrap();
        let msg = make_test_message(
            "msg-cjk-1",
            "项目进度汇报",
            "本周已完成前端界面开发和后端接口对接",
            "zhangsan@example.com",
        );
        engine.index_message(&msg, &["inbox".to_string()]).unwrap();
        engine.commit().unwrap();

        let hits = engine.search("前端界面", 10).unwrap();
        assert!(
            !hits.is_empty(),
            "expected CJK body search to find the message"
        );
        assert_eq!(hits[0].message_id, "msg-cjk-1");

        let hits2 = engine.search("项目进度", 10).unwrap();
        assert!(
            !hits2.is_empty(),
            "expected CJK subject search to find the message"
        );
    }

    #[test]
    fn test_snippet_shows_body_not_subject() {
        let engine = TantivySearch::open_in_memory().unwrap();
        let msg = make_test_message(
            "msg-snippet",
            "Invoice from Acme",
            "Please find the quarterly financial report attached to this email.",
            "billing@acme.com",
        );
        engine.index_message(&msg, &["inbox".to_string()]).unwrap();
        engine.commit().unwrap();

        let hits = engine.search("quarterly", 10).unwrap();
        assert!(!hits.is_empty());
        assert!(
            hits[0].snippet.contains("quarterly"),
            "snippet should contain body text, got: {}",
            hits[0].snippet
        );
        assert!(
            !hits[0].snippet.contains("Invoice"),
            "snippet should not be the subject"
        );
    }

    #[test]
    fn test_delete_by_account_removes_all_documents() {
        let engine = TantivySearch::open_in_memory().unwrap();

        // Index two messages for account-1 with unique subject/body terms
        let msg1 = make_test_message(
            "msg-del-1",
            "Zephyr quarterly report",
            "zephyr financials here",
            "a@example.com",
        );
        let msg2 = make_test_message(
            "msg-del-2",
            "Zephyr project update",
            "zephyr milestone reached",
            "b@example.com",
        );

        // Index one message for account-2 with different unique terms
        let mut msg3 = make_test_message(
            "msg-del-3",
            "Pinnacle strategy memo",
            "pinnacle roadmap details",
            "c@example.com",
        );
        msg3.account_id = "account-2".to_string();

        engine.index_message(&msg1, &["inbox".to_string()]).unwrap();
        engine.index_message(&msg2, &["inbox".to_string()]).unwrap();
        engine.index_message(&msg3, &["inbox".to_string()]).unwrap();
        engine.commit().unwrap();

        // Confirm all three are indexed
        assert_eq!(engine.doc_count(), 3);

        // Delete account-1's documents
        engine.delete_by_account("account-1").unwrap();

        // doc_count should drop to 1 (only account-2 message remains)
        assert_eq!(
            engine.doc_count(),
            1,
            "expected two documents removed, one remaining"
        );

        // account-1 messages should be gone — search for unique term "zephyr"
        let hits_a = engine.search("zephyr", 10).unwrap();
        assert!(
            hits_a.is_empty(),
            "expected account-1 messages to be removed from index"
        );

        // account-2 message should still be present — search for unique term "pinnacle"
        let hits_c = engine.search("pinnacle", 10).unwrap();
        assert_eq!(
            hits_c.len(),
            1,
            "expected account-2 message to remain in index"
        );
        assert_eq!(hits_c[0].message_id, "msg-del-3");
    }

    #[test]
    fn test_search_finds_cc_recipients() {
        let engine = TantivySearch::open_in_memory().unwrap();
        let mut msg = make_test_message(
            "msg-cc",
            "Team update",
            "Weekly sync notes",
            "lead@company.com",
        );
        msg.cc_list = vec![EmailAddress {
            name: Some("Alice".to_string()),
            address: "alice@company.com".to_string(),
        }];
        engine.index_message(&msg, &["inbox".to_string()]).unwrap();
        engine.commit().unwrap();

        let hits = engine
            .advanced_search(AdvancedSearchParams {
                text: None,
                from: None,
                to: Some("alice"),
                subject: None,
                date_from: None,
                date_to: None,
                has_attachment: None,
                folder_id: None,
                account_ids: &[],
                limit: 10,
            })
            .unwrap();
        assert!(
            !hits.is_empty(),
            "expected CC recipient to be searchable via to filter"
        );
        assert_eq!(hits[0].message_id, "msg-cc");
    }

    fn params<'a>(text: &'a str, accounts: &'a [String], limit: usize) -> AdvancedSearchParams<'a> {
        AdvancedSearchParams {
            text: Some(text),
            from: None,
            to: None,
            subject: None,
            date_from: None,
            date_to: None,
            has_attachment: None,
            folder_id: None,
            account_ids: accounts,
            limit,
        }
    }

    #[test]
    fn account_filter_is_applied_in_the_index_before_the_limit() {
        let engine = TantivySearch::open_in_memory().unwrap();
        // Many better-matching messages in another account must not take
        // the top slots: the filter runs in the index, before `limit`.
        let mut batch = Vec::new();
        for i in 0..30 {
            let mut m = make_test_message(
                &format!("noise-{i}"),
                "invoice invoice",
                "invoice",
                "a@x.com",
            );
            m.account_id = "other".into();
            batch.push((m, vec!["inbox".to_string()]));
        }
        let mut mine = make_test_message("mine", "about something", "one invoice", "b@x.com");
        mine.account_id = "me".into();
        batch.push((mine, vec!["inbox".to_string()]));
        engine.index_messages_batch(&batch).unwrap();
        engine.commit().unwrap();

        let me = vec!["me".to_string()];
        let hits = engine.advanced_search(params("invoice", &me, 3)).unwrap();
        assert_eq!(
            hits.iter()
                .map(|h| h.message_id.as_str())
                .collect::<Vec<_>>(),
            vec!["mine"]
        );
        assert_eq!(
            engine.advanced_count(&params("invoice", &me, 0)).unwrap(),
            1
        );
        let both = vec!["me".to_string(), "other".to_string()];
        assert_eq!(
            engine.advanced_count(&params("invoice", &both, 0)).unwrap(),
            31
        );
    }

    #[test]
    fn a_snapshot_does_not_see_later_commits() {
        let engine = TantivySearch::open_in_memory().unwrap();
        engine
            .index_message(&make_test_message("m1", "report", "report", "a@x.com"), &[])
            .unwrap();
        engine.commit().unwrap();
        let snapshot = engine.snapshot();
        engine
            .index_message(&make_test_message("m2", "report", "report", "a@x.com"), &[])
            .unwrap();
        engine.commit().unwrap();
        assert_eq!(snapshot.count(&params("report", &[], 0)).unwrap(), 1);
        assert_eq!(
            snapshot.search(&params("report", &[], 10)).unwrap().len(),
            1
        );
        assert!(snapshot
            .search(&params("report", &[], 0))
            .unwrap()
            .is_empty());
        assert_eq!(engine.advanced_count(&params("report", &[], 0)).unwrap(), 2);
    }
}
