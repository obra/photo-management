//! What an import says when it is over: the numbers, and every file that was not added with its reason.

use std::fmt::Write;

use serde_json::{Value, json};

use super::ledger::{Account, merge};

/// How a report is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// Lists for a program.
    #[default]
    Json,
    /// Plain text for a person.
    Text,
    /// A table with a row for every file that was not added.
    Csv,
}

impl Format {
    pub const NAMES: &'static [(&'static str, Format)] = &[("json", Format::Json), ("text", Format::Text), ("csv", Format::Csv)];

    pub fn parse(name: &str) -> Option<Format> {
        Self::NAMES.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
    }
}

fn joined(folder: &str, name: &str) -> String {
    let path = std::path::PathBuf::from(super::disk::native_name(folder)).join(super::disk::native_name(name));
    if let Some(text) = path.to_str() {
        text.to_owned()
    } else {
        // Keep the human-readable portion, followed by the lossless path so two
        // undecodable paths with the same replacement characters are still distinguishable.
        format!("{} [{}]", path.to_string_lossy(), super::disk::record_name(path.as_os_str()).trim_start_matches('\0'))
    }
}

/// The files a report names one by one: path, what became of it, and more about it.
fn rows(account: &Account) -> impl Iterator<Item = (String, &'static str, String)> {
    let files = account.folders.values().flat_map(|l| {
        let refused = l.refused.iter().map(|r| {
            let more = if r.detail.is_empty() { r.why.text().to_owned() } else { format!("{}: {}", r.why.text(), r.detail) };
            (joined(&l.folder, &r.name), "not added", more)
        });
        let copies = l.copies.iter().map(|c| (joined(&l.folder, &c.name), "copy", c.of.clone()));
        let changed = l.changed.iter().map(|name| (joined(&l.folder, name), "changed", "The file is not what it was when it was added".into()));
        refused.chain(copies).chain(changed)
    });
    let partial = account.folders.values().filter(|l| l.partial).map(|l| (l.folder.clone(), "folder", "Some of it could not be listed".into()));
    files.chain(partial).chain(account.unreadable.iter().map(|(folder, why)| (folder.clone(), "folder", why.clone())))
}

pub(super) fn write(account: &Account, summary: Value, format: Format) -> Value {
    match format {
        Format::Json => {
            let refused = account.folders.values().flat_map(|l| {
                l.refused.iter().map(|r| json!({"path": joined(&l.folder, &r.name), "why": r.why, "text": r.why.text(), "detail": r.detail}))
            });
            let copies = account.folders.values().flat_map(|l| l.copies.iter().map(|c| json!({"path": joined(&l.folder, &c.name), "of": c.of})));
            let changed = account.folders.values().flat_map(|l| l.changed.iter().map(|n| joined(&l.folder, n)));
            let left_out = account.folders.values().flat_map(|l| l.left_out.iter().map(|n| joined(&l.folder, n)));
            let partial = account.folders.values().filter(|l| l.partial).map(|l| json!({"path": l.folder, "why": "some of it could not be listed"}));
            let unreadable = account.unreadable.iter().map(|(path, why)| json!({"path": path, "why": why})).chain(partial);
            let mut out = summary;
            let lists = json!({
                "refusedFiles": refused.collect::<Vec<_>>(), "copyFiles": copies.collect::<Vec<_>>(), "changedFiles": changed.collect::<Vec<_>>(),
                "leftOutFolders": left_out.collect::<Vec<_>>(), "unreadable": unreadable.collect::<Vec<_>>(),
            });
            merge(&mut out, lists);
            out
        }
        Format::Text => json!({"id": account.asked.id, "text": text(account)}),
        Format::Csv => {
            let mut out = String::from("path,result,more\n");
            for (path, result, more) in rows(account) {
                let _ = writeln!(out, "{},{result},{}", quoted(&path), quoted(&more));
            }
            json!({"id": account.asked.id, "text": out})
        }
    }
}

fn quoted(field: &str) -> String {
    format!("\"{}\"", field.replace('"', "\"\""))
}

fn text(account: &Account) -> String {
    let t = account.tally();
    let mut out = String::new();
    let _ = writeln!(out, "Added from {}", account.asked.paths.join(", "));
    let _ = writeln!(out, "Started {}, ended {}", account.asked.stamp, account.at);
    let _ = writeln!(out);
    let _ = writeln!(out, "Photos found: {}", t.found);
    let _ = writeln!(out, "  added: {}", t.added);
    let _ = writeln!(out, "  already here: {} (of them copies of other photos: {}, changed since: {})", t.here, t.copies, t.changed);
    let _ = writeln!(out, "  not added: {}", t.refused);
    let _ = writeln!(
        out,
        "Not photos (not added as photos; left in place by this import): {} videos, {} sidecars, {} hidden files, {} other files",
        t.videos, t.sidecars, t.hidden, t.other
    );
    let _ = writeln!(out, "Left out: {}; folders that could not be read: {}", t.left_out, t.unreadable_folders);
    for (title, kind) in
        [("Not added", "not added"), ("Folders that could not be read", "folder"), ("Copies", "copy"), ("Changed since they were added", "changed")]
    {
        let mut rows = rows(account).filter(|(_, result, _)| *result == kind).peekable();
        if rows.peek().is_some() {
            let _ = writeln!(out, "\n{title}");
        }
        for (path, _, more) in rows {
            let _ = writeln!(out, "  {path}: {more}");
        }
    }
    out
}
