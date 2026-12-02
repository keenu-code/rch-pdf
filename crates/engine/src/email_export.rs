//! Export emails as PDFs with their attachments as separate files, one folder per message. The
//! folder is named by when the message was sent, its subject and who sent it
//! (`2023-08-23 1414 RE Quarterly figures (Ada Lovelace)`), so a folder of exports sorted by name
//! is in the order the messages were sent. Inside, the message is `0 Email.pdf` and its
//! attachments follow, numbered in the order it lists them (`1 logs.pdf`, `2 photo.pdf`). Names
//! are kept short ([`MAX_FOLDER`], [`MAX_ATTACHMENT`]) so the whole path stays inside the 260
//! characters Windows allows even a few folders deep. For gathering correspondence into a brief.
//!
//! An attachment PdfCraft can make a PDF of becomes one: a PDF stays as it is; a picture, text,
//! HTML file or attached email is converted; a Word, Excel or PowerPoint file is converted with
//! LibreOffice when it is installed, else (on macOS, Word files) with the system's own reader;
//! anything else, or anything a conversion fails on, is written out as the original file, so
//! nothing is lost.

use std::sync::Arc;

use pdfcraft_create::{EmailFacts, SourceKind};

use crate::{EditError, Session};

/// The most bytes (UTF-8) a message's folder name may take: the date and time (16), the subject,
/// and the sender (`(Ada Lovelace)`, at most [`MAX_SENDER`] plus 3). Windows counts the whole path
/// against 260 characters, and a UTF-8 byte is never fewer than one of those.
pub const MAX_FOLDER: usize = 90;
/// The most bytes the sender's name takes in a folder name.
const MAX_SENDER: usize = 24;
/// The most bytes an attachment's name (before its extension) takes in its file name.
pub const MAX_ATTACHMENT: usize = 40;

/// What exporting one message writes: a folder of files.
#[derive(Debug, Clone)]
pub struct EmailExport {
    /// The folder's name, `YYYY-MM-DD HHMM Subject (Sender)` ([`folder_name`]); a folder export
    /// numbers it, `… (2)`, when another message (or an earlier export) has it.
    pub folder: String,
    pub files: Vec<ExportFile>,
}

/// One file an email export writes.
#[derive(Debug, Clone)]
pub struct ExportFile {
    /// The file's name in the message's folder: `0 Email.pdf`, `1 logs.pdf`… (the numbers are
    /// zero-padded to one width, so ten or more attachments still sort in order).
    pub name: String,
    pub bytes: Arc<Vec<u8>>,
    /// How the file came about: the email itself, an attachment made into a PDF, or an
    /// attachment written as it was (with why, when a conversion failed).
    pub kind: ExportKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportKind {
    Email,
    Converted,
    Original { reason: Option<String> },
}

impl Session {
    /// The folder and files exporting the email `bytes` (a `.eml` or an Outlook `.msg`, file
    /// `name`) writes: the email as a PDF on the session's paper, then each attachment, in the
    /// order the message lists them. Times are local to this computer ([`folder_name`]). The
    /// attachments are converted first and the email's PDF drawn last, so the list at its end
    /// names the files as written.
    pub fn export_email(&self, name: &str, bytes: &[u8]) -> Result<EmailExport, EditError> {
        let (_, facts) = pdfcraft_create::email_with_facts(name, bytes, self.paper(), 10.0)?;
        let EmailFacts { sent, subject, from, attachments, .. } = facts;
        let folder =
            folder_name(sent.map(|s| (s, local_offset_at(s))), subject.as_deref().or_else(|| file_stem(name)), sender_name(&from).as_deref());
        let width = attachments.len().to_string().len();
        let mut parts = Vec::with_capacity(attachments.len());
        for (i, (attachment, data)) in attachments.into_iter().enumerate() {
            let (bytes, kind, ext) = self.attachment_output(&attachment, data);
            let label = clean_name(file_stem(&attachment).unwrap_or("attachment"), MAX_ATTACHMENT);
            let label = if label.is_empty() { "attachment".to_string() } else { label };
            parts.push(ExportFile { name: format!("{:0width$} {label}.{ext}", i + 1), bytes, kind });
        }
        let saved: Vec<String> = parts.iter().map(|p| p.name.clone()).collect();
        let (doc, _) = pdfcraft_create::email_with_saved_names(name, bytes, self.paper(), 10.0, &saved)?;
        let mut files = vec![ExportFile { name: format!("{:0width$} Email.pdf", 0), bytes: self.write_new(&doc)?, kind: ExportKind::Email }];
        files.extend(parts);
        Ok(EmailExport { folder, files })
    }

    /// An attachment as the export writes it: its bytes, how, and the file extension.
    pub(crate) fn attachment_output(&self, name: &str, data: Vec<u8>) -> (Arc<Vec<u8>>, ExportKind, String) {
        let data = Arc::new(data);
        let original = |reason: Option<String>| {
            let ext = name.rsplit_once('.').map(|(_, e)| clean_name(e, 16)).filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()));
            (Arc::clone(&data), ExportKind::Original { reason }, ext.unwrap_or_else(|| "bin".into()))
        };
        let converted = match pdfcraft_create::source_kind(name, &data) {
            None => return original(None),
            Some(SourceKind::Pdf) => return (Arc::clone(&data), ExportKind::Converted, "pdf".into()),
            Some(SourceKind::Office) => self.convert_to_pdf(name, &data).map(|(_, pdf)| pdf).or_else(|e| word_fallback(self, name, &data).ok_or(e)),
            Some(_) => self.convert_to_pdf(name, &data).map(|(_, pdf)| pdf),
        };
        match converted {
            Ok(pdf) => (pdf, ExportKind::Converted, "pdf".into()),
            Err(e) => original(Some(e.to_string())),
        }
    }
}

/// A Word file read by macOS's own text system, when LibreOffice couldn't convert it.
#[cfg(target_os = "macos")]
fn word_fallback(session: &Session, name: &str, data: &[u8]) -> Option<Arc<Vec<u8>>> {
    let html = pdfcraft_create::word_to_html_macos(name, data).ok()?;
    session.create_from_html(&format!("{}.html", file_stem(name).unwrap_or("document")), &html).ok()
}

#[cfg(not(target_os = "macos"))]
fn word_fallback(_session: &Session, _name: &str, _data: &[u8]) -> Option<Arc<Vec<u8>>> {
    None
}

/// This computer's offset from UTC at an instant ([`pdfcraft_create::local_offset_at`]).
pub(crate) use pdfcraft_create::local_offset_at;

/// `YYYY-MM-DD HHMM <subject> (<sender>)` for a message sent at `sent` (Unix seconds, with the
/// offset to apply), `undated …` without a time; the subject and sender cleaned for a file name,
/// `(no subject)` when there is none, the sender left out when unknown. The subject is cut so the
/// whole name fits in [`MAX_FOLDER`] bytes.
pub fn folder_name(sent: Option<(i64, i64)>, subject: Option<&str>, sender: Option<&str>) -> String {
    let when = sent
        .and_then(|(secs, offset)| chrono::DateTime::from_timestamp(secs.checked_add(offset)?, 0))
        .map_or_else(|| "undated".to_string(), |t| t.format("%Y-%m-%d %H%M").to_string());
    let sender = sender.map(|s| clean_name(s, MAX_SENDER)).filter(|s| !s.is_empty()).map(|s| format!(" ({s})")).unwrap_or_default();
    let room = MAX_FOLDER.saturating_sub(when.len() + 1 + sender.len());
    let subject = subject.map(|s| clean_name(s, room)).filter(|s| !s.is_empty()).unwrap_or_else(|| "(no subject)".into());
    format!("{when} {subject}{sender}")
}

/// Who sent a message, for its folder name, from the From line the PDF shows (`Ada Lovelace
/// <ada@example.com>`, or an address alone): the first sender's name, else their address.
fn sender_name(from: &str) -> Option<String> {
    let first = match from.split_once('<') {
        Some((name, rest)) => {
            Some(name.trim().trim_matches('"').trim()).filter(|n| !n.is_empty()).unwrap_or_else(|| rest.split('>').next().unwrap_or(""))
        }
        None => from.split(',').next().unwrap_or(""),
    };
    Some(first.trim().to_string()).filter(|s| !s.is_empty())
}

/// `s` made safe as part of a file name: the characters no file system takes (`/ \ : * ? " < > |`)
/// and control characters dropped, whitespace runs collapsed, leading and trailing dots and
/// spaces trimmed, cut to at most `max` bytes at a character boundary.
pub(crate) fn clean_name(s: &str, max: usize) -> String {
    let kept: String = s.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c }).collect();
    let words: Vec<&str> = kept.split_whitespace().collect();
    let mut joined = String::new();
    for c in words.join(" ").chars() {
        if joined.len() + c.len_utf8() > max {
            break;
        }
        joined.push(c);
    }
    joined.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string()
}

/// A file name's stem (the part before its last dot), if it has one.
fn file_stem(name: &str) -> Option<&str> {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    (!stem.trim().is_empty()).then_some(stem)
}

/// The most folder levels [`email_files`] goes down, and the largest message it reads.
#[cfg(not(target_arch = "wasm32"))]
const MAX_DEPTH: usize = 16;
pub const MAX_EMAIL_BYTES: u64 = 512 * 1024 * 1024;

/// What exporting a folder of emails did.
#[derive(Debug, Clone, Default)]
pub struct FolderExport {
    pub emails: usize,
    /// Files written (emails and attachments), as written.
    pub written: Vec<std::path::PathBuf>,
    /// Attachments written as the original file because a conversion failed: (file, why).
    pub originals: Vec<(String, String)>,
    /// Messages not exported, and files not written: (file, why).
    pub failed: Vec<(String, String)>,
}

/// The `.eml` and `.msg` files in `dir` and its subfolders (at most [`MAX_DEPTH`] deep,
/// symbolic links not followed), sorted by path; folders that can't be read are skipped.
#[cfg(not(target_arch = "wasm32"))]
pub fn email_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    fn walk(dir: &std::path::Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if meta.is_dir() && depth < MAX_DEPTH {
                walk(&path, depth + 1, out);
            } else if meta.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("eml") || e.eq_ignore_ascii_case("msg")) {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, 0, &mut out);
    out.sort();
    out
}

impl Session {
    /// Export each of `paths` into `out_dir` ([`Session::export_email`]): a new folder per
    /// message, named so no file or folder in `out_dir` has it yet, with every file written by
    /// `write` (the caller's atomic write), calling `progress(done, total)` after each message.
    /// A message or a file that fails is listed and the rest go on.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn export_email_files(
        &self,
        paths: &[std::path::PathBuf],
        out_dir: &std::path::Path,
        write: &mut dyn FnMut(&std::path::Path, &[u8]) -> std::io::Result<()>,
        progress: &mut dyn FnMut(usize, usize),
    ) -> FolderExport {
        let mut report = FolderExport::default();
        // The names already in the folder, lower-cased (macOS and Windows compare names without
        // regard to case), and every folder made since.
        let mut taken: std::collections::HashSet<String> =
            std::fs::read_dir(out_dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_lowercase()).collect()).unwrap_or_default();
        for (i, path) in paths.iter().enumerate() {
            let shown = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
            let export = match std::fs::metadata(path) {
                Ok(meta) if meta.len() > MAX_EMAIL_BYTES => Err(format!("larger than {} MB", MAX_EMAIL_BYTES >> 20)),
                Ok(_) => {
                    std::fs::read(path).map_err(|e| e.to_string()).and_then(|bytes| self.export_email(&shown, &bytes).map_err(|e| e.to_string()))
                }
                Err(e) => Err(e.to_string()),
            };
            match export.and_then(|export| new_folder(out_dir, &export.folder, &mut taken).map(|dir| (dir, export))) {
                Err(why) => report.failed.push((shown, why)),
                Ok((dir, EmailExport { folder, files })) => {
                    report.emails += 1;
                    for file in files {
                        // A new folder, and every name in it numbered: nothing to overwrite.
                        let target = dir.join(&file.name);
                        let shown = format!("{folder}/{}", file.name);
                        match write(&target, &file.bytes) {
                            Ok(()) => {
                                if let ExportKind::Original { reason: Some(why) } = &file.kind {
                                    report.originals.push((shown, why.clone()));
                                }
                                report.written.push(target);
                            }
                            Err(e) => report.failed.push((shown, e.to_string())),
                        }
                    }
                }
            }
            progress(i + 1, paths.len());
        }
        report
    }
}

/// Makes the folder `out_dir/name`, or `name (2)`… when the name is taken (in `taken`, lower-cased,
/// or on disk), and adds it to `taken`. Fails if no number up to 10 000 is free or the folder
/// can't be made.
#[cfg(not(target_arch = "wasm32"))]
fn new_folder(out_dir: &std::path::Path, name: &str, taken: &mut std::collections::HashSet<String>) -> Result<std::path::PathBuf, String> {
    // Names come from `clean_name`, but check, never assume: the folder must sit in `out_dir`.
    if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
        return Err(format!("{name:?} is not a folder name"));
    }
    for n in 1..10_000 {
        let candidate = if n == 1 { name.to_string() } else { format!("{name} ({n})") };
        if taken.contains(&candidate.to_lowercase()) {
            continue;
        }
        let dir = out_dir.join(&candidate);
        match std::fs::create_dir(&dir) {
            Ok(()) => {
                taken.insert(candidate.to_lowercase());
                return Ok(dir);
            }
            // Made since the folder was read (another export, a sync client): the next number.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                taken.insert(candidate.to_lowercase());
            }
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        }
    }
    Err("no unused folder name".into())
}

/// `dir/name`, or `dir/name (2)`… when a file has it; `None` if `name` would leave `dir` or
/// no number up to 10 000 is free.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn unused_path(dir: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    // Names come from `clean`, but the folder is the user's: check, never assume.
    if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
        return None;
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    (1..10_000).find_map(|n| {
        let candidate = match (n, ext.is_empty()) {
            (1, _) => name.to_string(),
            (_, true) => format!("{stem} ({n})"),
            (_, false) => format!("{stem} ({n}).{ext}"),
        };
        let path = dir.join(&candidate);
        (path.parent() == Some(dir) && std::fs::symlink_metadata(&path).is_err()).then_some(path)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// B1/B3/B4: a messy folder becomes one bundle with every message exactly once, in order,
    /// each with its attachments under it; duplicates and undated flagged, nothing dropped; the
    /// optional date range is the only thing that keeps a message out.
    #[test]
    fn a_folder_becomes_one_bundle_with_nothing_dropped() {
        use crate::email_bundle::{BundleOptions, Numbering};
        let src = temp_dir("bundle-src");
        let out = temp_dir("bundle-out");
        let base = 1_790_000_000i64;
        let day = 86_400i64;
        std::fs::write(src.join("a.eml"), eml("First", Some(base), &[("notes.txt", b"kea notes".as_slice())])).unwrap();
        std::fs::write(src.join("b.msg"), msg("Second", Some(base + day), &[("clip.mov", b"\x00\x00\x00\x18ftypqt  ".as_slice())])).unwrap();
        // The same message saved twice, under two names: kept twice, flagged.
        let third = eml("Third", Some(base + 2 * day), &[]);
        std::fs::write(src.join("c.eml"), &third).unwrap();
        std::fs::write(src.join("c copy.eml"), &third).unwrap();
        std::fs::write(src.join("d.eml"), eml("No date", None, &[])).unwrap();
        std::fs::write(src.join("e.msg"), b"not an Outlook message").unwrap();
        std::fs::write(src.join("f.eml"), eml("Much later", Some(base + 40 * day), &[])).unwrap();
        let files = email_files(&src);
        assert_eq!(files.len(), 7);
        let session = Session::new();
        let options = |from, to| BundleOptions {
            title: "Smith v Jones".into(),
            from,
            to,
            index: true,
            numbering: Numbering::Bates { prefix: "RCH-".into(), start: 1, digits: 6 },
        };
        let mut write = |p: &std::path::Path, b: &[u8]| std::fs::write(p, b);
        let report = session.assemble_bundle(&files, &options(None, None), &out, &mut write, &mut |_, _| {}).unwrap();
        assert_eq!(report.emails, 7, "every file is in the bundle, the unreadable one included");
        assert_eq!(report.duplicates.len(), 1);
        assert_eq!(report.undated, 1);
        assert_eq!(report.unreadable.len(), 1);
        assert_eq!(report.not_printable.len(), 1, "{:?}", report.not_printable);
        assert_eq!(report.outside_range, 0);
        let bundle = report.bundle.clone().unwrap();
        assert!(bundle.ends_with("Smith v Jones - Brief bundle.pdf"));
        // The video and the unreadable file are saved beside the bundle, not lost.
        let side = out.join("Smith v Jones - not printable");
        let saved: Vec<String> = std::fs::read_dir(&side).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(saved.iter().any(|n| n.ends_with("clip.mov")) && saved.iter().any(|n| n.ends_with("e.msg")), "{saved:?}");

        let mut s = Session::new();
        let id = s.open("bundle.pdf", None, std::sync::Arc::new(std::fs::read(&bundle).unwrap()), None).unwrap();
        assert_eq!(s.get(id).unwrap().info.pages.len(), report.pages);
        let tree = s.outline_tree(id, &[]).unwrap().unwrap().nodes;
        let titles: Vec<&str> = tree.iter().map(|n| n.title.as_str()).collect();
        assert_eq!(titles.len(), 8, "the index and one bookmark per message: {titles:?}");
        assert_eq!(titles[0], "Correspondence index");
        assert!(titles[1].starts_with("1. ") && titles[1].ends_with(" - First"));
        assert!(titles[2].ends_with(" - Second") && tree[2].children.len() == 1 && tree[2].children[0].title.contains("clip.mov"));
        assert!(titles[3].ends_with(" - Third") && titles[4].ends_with(" - Third (DUPLICATE)"));
        assert!(titles[5].ends_with(" - Much later"));
        assert!(titles[6].starts_with("6. Undated - No date"));
        assert!(titles[7].starts_with("7. Could not be read: e.msg"));
        assert_eq!(tree[1].children.len(), 1, "notes.txt under its message");
        // Every bookmark points inside the bundle, in order.
        let pages: Vec<usize> = tree.iter().map(|n| n.page.unwrap()).collect();
        assert!(pages.windows(2).all(|w| w[0] < w[1]) && *pages.last().unwrap() < report.pages, "{pages:?}");

        // B4: a date range keeps out only what it says; undated and unreadable stay in.
        let out2 = temp_dir("bundle-out2");
        let from = chrono::DateTime::from_timestamp(base + day + local_offset_at(base + day), 0).unwrap().date_naive();
        let to = chrono::DateTime::from_timestamp(base + 2 * day + local_offset_at(base + 2 * day), 0).unwrap().date_naive();
        let ranged = session.assemble_bundle(&files, &options(Some(from), Some(to)), &out2, &mut write, &mut |_, _| {}).unwrap();
        assert_eq!(ranged.outside_range, 2, "First and Much later");
        assert_eq!(ranged.emails, 5, "Second, Third twice, undated, unreadable");
        for dir in [&src, &out, &out2] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn folder_names_start_with_the_local_sent_time_and_are_short_and_safe() {
        // 2026-11-02 23:14 UTC is 09:14 on the 3rd in Brisbane (UTC+10).
        assert_eq!(
            folder_name(Some((1_793_661_240, 36_000)), Some("RE: Quarterly figures"), Some("Ada Lovelace")),
            "2026-11-03 0914 RE Quarterly figures (Ada Lovelace)"
        );
        assert_eq!(folder_name(None, Some("Minutes"), None), "undated Minutes");
        assert_eq!(folder_name(Some((0, 0)), None, None), "1970-01-01 0000 (no subject)");
        assert_eq!(folder_name(None, Some("../../etc/passwd"), Some("a/b")), "undated etc passwd (a b)");
        assert_eq!(folder_name(None, Some("a\r\nb\0c"), None), "undated a b c");
        assert_eq!(folder_name(None, Some(" ... "), Some(" ")), "undated (no subject)");
        assert_eq!(folder_name(Some((i64::MAX, 1)), Some("s"), None), "undated s", "an instant chrono can't hold");
        // A long subject is cut, the sender kept, the whole name inside the limit.
        let long = folder_name(Some((1_793_661_240, 36_000)), Some(&"x".repeat(300)), Some(&"Bartholomew ".repeat(10)));
        assert!(long.len() <= MAX_FOLDER && long.starts_with("2026-11-03 0914 xxxx") && long.ends_with(')'), "{long}");
        // Bytes, not characters: a Japanese subject stays inside it too.
        let japanese = folder_name(None, Some(&"議事録".repeat(100)), Some("山田太郎"));
        let subject = japanese.strip_prefix("undated ").and_then(|s| s.strip_suffix(" (山田太郎)")).unwrap_or_default();
        assert!(japanese.len() <= MAX_FOLDER && subject.len() > 30 && "議事録".repeat(100).starts_with(subject), "{japanese}");
        // The sender is the first From's name, else its address.
        assert_eq!(sender_name("Ada Lovelace <ada@example.com>").as_deref(), Some("Ada Lovelace"));
        assert_eq!(sender_name("Smith, John <j@example.com>, b@example.com").as_deref(), Some("Smith, John"));
        assert_eq!(sender_name("<ada@example.com>").as_deref(), Some("ada@example.com"));
        assert_eq!(sender_name("ada@example.com, b@example.com").as_deref(), Some("ada@example.com"));
        assert_eq!(sender_name(" "), None);
    }

    /// Two messages that would get the same folder (the same message saved twice), beside an
    /// earlier export's folder of that name in another case: each gets its own folder, numbered,
    /// and the earlier one is left as it was.
    #[test]
    fn messages_with_the_same_name_get_their_own_folders_and_nothing_is_overwritten() {
        let src = temp_dir("same-src");
        let out = temp_dir("same-out");
        let sent = 1_790_000_000i64;
        let same = eml("Same", Some(sent), &[("a.txt", b"one".as_slice())]);
        std::fs::write(src.join("1.eml"), &same).unwrap();
        std::fs::write(src.join("2.eml"), &same).unwrap();
        let name = folder_name(Some((sent, local_offset_at(sent))), Some("Same"), Some("a@example.com"));
        let earlier = out.join(name.to_uppercase());
        std::fs::create_dir(&earlier).unwrap();
        std::fs::write(earlier.join("0 Email.pdf"), b"mine").unwrap();
        let mut write = |p: &std::path::Path, b: &[u8]| std::fs::write(p, b);
        let report = Session::new().export_email_files(&email_files(&src), &out, &mut write, &mut |_, _| {});
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.emails, 2);
        let mut folders: Vec<String> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        folders.sort();
        assert_eq!(folders.len(), 3, "{folders:?}");
        for numbered in [format!("{name} (2)"), format!("{name} (3)")] {
            let mut inside: Vec<String> =
                std::fs::read_dir(out.join(&numbered)).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
            inside.sort();
            assert_eq!(inside, ["0 Email.pdf", "1 a.pdf"], "{numbered}");
        }
        assert_eq!(std::fs::read(earlier.join("0 Email.pdf")).unwrap(), b"mine");
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&out);
    }

    /// A message with a very long subject, sender and attachment names: its folder and files stay
    /// short enough for a Windows path a few folders deep.
    #[test]
    fn long_names_stay_inside_windows_path_limits() {
        let src = temp_dir("long-src");
        let out = temp_dir("long-out");
        let subject = "RE: FW: Quarterly figures and the site inspection follow-up ".repeat(4);
        let attachment = format!("{}.txt", "Inspection report with photographs and appendices ".repeat(4).trim());
        let mut message = eml(&subject, Some(1_790_000_000), &[(attachment.as_str(), b"notes".as_slice())]);
        let from = format!("From: \"{}\" <someone@example.com>", "Bartholomew Featherstonehaugh-Smythe ".repeat(3).trim());
        message = String::from_utf8(message).unwrap().replacen("From: a@example.com", &from, 1).into_bytes();
        std::fs::write(src.join("long.eml"), &message).unwrap();
        let mut write = |p: &std::path::Path, b: &[u8]| std::fs::write(p, b);
        let report = Session::new().export_email_files(&email_files(&src), &out, &mut write, &mut |_, _| {});
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.written.len(), 2);
        for path in &report.written {
            let inside = path.strip_prefix(&out).unwrap().to_string_lossy().into_owned();
            let (folder, file) = inside.split_once('/').unwrap();
            assert!(folder.len() <= MAX_FOLDER && folder.contains("RE FW Quarterly figures") && folder.ends_with(')'), "{folder}");
            assert!(file.len() <= "1 ".len() + MAX_ATTACHMENT + ".pdf".len(), "{file}");
            assert!(inside.len() <= 140, "{} bytes: {inside}", inside.len());
        }
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&out);
    }

    /// A minimal Outlook message: subject, sent time, plain text, attachments.
    fn msg(subject: &str, sent: Option<i64>, attachments: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_le_bytes).collect() };
        let props = |header: usize, entries: &[(u32, u64)]| -> Vec<u8> {
            let mut out = vec![0u8; header];
            for (tag, value) in entries {
                out.extend_from_slice(&tag.to_le_bytes());
                out.extend_from_slice(&6u32.to_le_bytes());
                out.extend_from_slice(&value.to_le_bytes());
            }
            out
        };
        let mut cf = cfb::CompoundFile::create(std::io::Cursor::new(Vec::new())).unwrap();
        let mut put = |path: &str, bytes: &[u8]| cf.create_stream(path).unwrap().write_all(bytes).unwrap();
        let time: Vec<(u32, u64)> = sent.map(|s| (0x0039_0040, u64::try_from(s + 11_644_473_600).unwrap() * 10_000_000)).into_iter().collect();
        put("/__properties_version1.0", &props(32, &time));
        put("/__substg1.0_0037001F", &utf16(subject));
        put("/__substg1.0_1000001F", &utf16("Body."));
        drop(put);
        for (i, (name, bytes)) in attachments.iter().enumerate() {
            let a = format!("/__attach_version1.0_#{i:08X}");
            cf.create_storage(&a).unwrap();
            cf.create_stream(format!("{a}/__properties_version1.0")).unwrap().write_all(&props(8, &[(0x3705_0003, 1)])).unwrap();
            cf.create_stream(format!("{a}/__substg1.0_3707001F")).unwrap().write_all(&utf16(name)).unwrap();
            cf.create_stream(format!("{a}/__substg1.0_37010102")).unwrap().write_all(bytes).unwrap();
        }
        cf.flush().unwrap();
        cf.into_inner().into_inner()
    }

    /// An `.eml` with `attachments` (base64), sent at `sent`.
    fn eml(subject: &str, sent: Option<i64>, attachments: &[(&str, &[u8])]) -> Vec<u8> {
        use base64::Engine as _;
        let mut out = format!("From: a@example.com\r\nSubject: {subject}\r\nMIME-Version: 1.0\r\n");
        if let Some(t) = sent {
            out.push_str(&format!("Date: {}\r\n", chrono::DateTime::from_timestamp(t, 0).unwrap().to_rfc2822()));
        }
        out.push_str("Content-Type: multipart/mixed; boundary=\"B\"\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nBody.\r\n");
        for (name, bytes) in attachments {
            let data = base64::engine::general_purpose::STANDARD.encode(bytes);
            out.push_str(&format!("--B\r\nContent-Type: application/octet-stream; name=\"{name}\"\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{data}\r\n"));
        }
        out.push_str("--B--\r\n");
        out.into_bytes()
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("pdfcraft-email-export-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// K2/K3: a folder of 200 messages (half Outlook, in subfolders, some undated, some with an
    /// email attached) exports to exactly one folder per message, holding the message as
    /// `0 Email.pdf` and its attachments numbered after it in order; the folders sort in sending
    /// order.
    #[test]
    fn a_folder_of_emails_exports_every_message_into_its_own_folder_in_order() {
        let src = temp_dir("src");
        let out = temp_dir("out");
        std::fs::create_dir_all(src.join("sub/deeper")).unwrap();
        let pdf = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj 2 0 obj<</Type/Pages/Kids[]/Count 0>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF";
        let inner = eml("Inner", Some(1_700_000_000), &[]);
        let mut expected = 0usize;
        let mut attachments_of = std::collections::HashMap::new();
        let base = 1_790_000_000i64;
        for i in 0..200usize {
            let sent = (i % 67 != 5).then(|| base - i64::try_from(i).unwrap() * 3_600);
            let mut atts: Vec<(&str, &[u8])> = Vec::new();
            for k in 0..i % 5 {
                atts.push(match k {
                    0 => ("notes.txt", b"some notes".as_slice()),
                    1 => ("logs.pdf", pdf.as_slice()),
                    2 => ("data.xyz", b"\x00\x01binary".as_slice()),
                    _ => ("forwarded.eml", inner.as_slice()),
                });
            }
            expected += 1 + atts.len();
            attachments_of.insert(i, atts.len());
            let (dir, name, bytes) = match i % 3 {
                0 => (src.clone(), format!("m{i}.eml"), eml(&format!("Subject {i}"), sent, &atts)),
                1 => (src.join("sub"), format!("m{i}.MSG"), msg(&format!("Subject {i}"), sent, &atts)),
                _ => (src.join("sub/deeper"), format!("m{i}.msg"), msg(&format!("Subject {i}"), sent, &atts)),
            };
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        std::fs::write(src.join("ignore.txt"), b"not an email").unwrap();
        // A file already in the folder keeps its name and content.
        std::fs::write(out.join("keep.pdf"), b"mine").unwrap();

        let files = email_files(&src);
        assert_eq!(files.len(), 200);
        let session = Session::new();
        let mut calls = 0;
        let mut write = |p: &std::path::Path, b: &[u8]| std::fs::write(p, b);
        let report = session.export_email_files(&files, &out, &mut write, &mut |done, total| {
            calls += 1;
            assert_eq!(total, 200);
            assert_eq!(done, calls);
        });
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.emails, 200);
        assert_eq!(report.written.len(), expected, "one file per message and per attachment");
        assert!(
            report.written.iter().all(|p| p.parent().and_then(std::path::Path::parent) == Some(out.as_path())),
            "every file in a folder of its own"
        );
        assert_eq!(std::fs::read(out.join("keep.pdf")).unwrap(), b"mine");
        let mut folders: Vec<String> = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap())
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(folders.len(), 200, "one folder per message");
        // Name order (plain byte order; Finder's agrees for these names) is sending order: the
        // dated messages oldest first (a higher index was sent earlier), the undated after them.
        folders.sort();
        let index = |folder: &str| -> usize { folder.split("Subject ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap() };
        let dated: Vec<usize> = folders.iter().filter(|f| !f.starts_with("undated ")).map(|f| index(f)).collect();
        assert!(dated.windows(2).all(|w| w[0] > w[1]), "{dated:?}");
        assert_eq!(folders.iter().filter(|f| f.starts_with("undated ")).count(), 3);
        assert!(folders.iter().skip(dated.len()).all(|f| f.starts_with("undated ")), "undated last");
        // Each folder: the message first, then its attachments in the order it lists them.
        for folder in &folders {
            assert!(folder.len() <= MAX_FOLDER, "{folder}");
            let mut inside: Vec<String> =
                std::fs::read_dir(out.join(folder)).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
            inside.sort();
            let i = index(folder);
            assert_eq!(inside.len(), 1 + attachments_of[&i], "{folder}: {inside:?}");
            assert_eq!(inside[0], "0 Email.pdf", "{folder}");
            for (k, name) in inside.iter().enumerate().skip(1) {
                let label = ["notes.pdf", "logs.pdf", "data.xyz", "forwarded.pdf"][k - 1];
                assert_eq!(name, &format!("{k} {label}"), "{folder}");
            }
            // The .eml fixtures are from a@example.com; the .msg ones name no sender.
            assert_eq!(folder.ends_with(" (a@example.com)"), i % 3 == 0, "{folder}");
        }
        // The unknown attachment is its original bytes.
        let raw = report.written.iter().find(|p| p.ends_with("3 data.xyz")).unwrap();
        assert_eq!(std::fs::read(raw).unwrap(), b"\x00\x01binary");
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&out);
    }
}
