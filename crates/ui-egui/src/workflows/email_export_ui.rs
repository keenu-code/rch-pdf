//! Create a PDF ▸ Export emails to PDF…: pick a folder of email messages (`.eml`, Outlook `.msg`;
//! subfolders included), then a folder for the PDFs. Each message gets a folder of its own, named
//! by when it was sent, holding the message as `0 Email.pdf` and its attachments numbered after it
//! ([`pdfcraft_engine::EmailExport`]). The export runs on its own thread with its own session, so
//! a large folder doesn't hold up the window; its progress shows on a card, its summary as a notice.

use crate::PdfCraftApp;
#[cfg(not(target_arch = "wasm32"))]
use crate::notices::{self, ProgressKey, ProgressNotice};

/// (messages done, messages in all, the summary once finished, the count the progress card shows).
pub(crate) type EmailExportStatus = std::sync::Arc<std::sync::Mutex<(usize, usize, Option<String>, usize)>>;

/// How many file names a summary lists before saying how many more.
#[cfg(not(target_arch = "wasm32"))]
const LISTED: usize = 5;

impl PdfCraftApp {
    /// Ask for the folder of emails, then for the folder the PDFs go in, then export.
    pub fn export_emails_dialog(&mut self) {
        #[cfg(target_arch = "wasm32")]
        self.notify_tr("Exporting a folder of emails works in the desktop app");
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.email_export_status.is_some() {
                self.notify_tr("Emails are already being exported");
                return;
            }
            let pick_source =
                craft::host::PickRequest::folder("email-export-source").title(tl!("Choose the folder of emails (.eml, .msg) to export").to_string());
            self.pick_first(pick_source, None, |app, _, source| {
                let pick_out = craft::host::PickRequest::folder("email-export-out").title(tl!("Choose a folder for the PDFs").to_string());
                app.pick_first(pick_out, None, move |app, _, out| {
                    app.start_email_export(&source, out);
                });
            });
        }
    }

    /// Export every `.eml` and `.msg` in `source` (and its subfolders) into `out`, on a thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn start_email_export(&mut self, source: &std::path::Path, out: std::path::PathBuf) {
        if self.email_export_status.is_some() {
            self.notify_tr("Emails are already being exported");
            return;
        }
        let paths = pdfcraft_engine::email_files(source);
        if paths.is_empty() {
            self.notify_fmt("No .eml or .msg files in {dir}", &[("dir", &source.display().to_string())]);
            return;
        }
        let count = paths.len();
        let status: EmailExportStatus = std::sync::Arc::new(std::sync::Mutex::new((0, count, None, usize::MAX)));
        let shared = std::sync::Arc::clone(&status);
        let paper = self.session.paper();
        let wake = self.wake.clone();
        let spawned = std::thread::Builder::new().name("email-export".into()).spawn(move || {
            let set = |done: usize, total: usize, summary: Option<String>| {
                if let Ok(mut s) = shared.lock() {
                    (s.0, s.1, s.2) = (done, total, summary);
                }
                wake.wake();
            };
            // A panic in a conversion ends the export with a message, never the app.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut session = pdfcraft_engine::Session::new();
                session.set_paper(paper);
                let mut write = |path: &std::path::Path, bytes: &[u8]| craft::atomic::atomic_write(path, bytes);
                session.export_email_files(&paths, &out, &mut write, &mut |done, total| set(done, total, None))
            }));
            let summary = match result {
                Ok(report) => summary(&report, &out),
                Err(_) => tl!("The email export stopped unexpectedly; the files written so far are in the folder").to_string(),
            };
            set(0, 0, Some(summary));
        });
        match spawned {
            Ok(_) => {
                self.email_export_status = Some(status);
                self.poll_email_export();
            }
            Err(e) => self.notify_fmt("Couldn't start the export: {e}", &[("e", &e.to_string())]),
        }
    }

    /// Each pass while an export runs: its progress card, moved when the count changes, then its
    /// summary.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn poll_email_export(&mut self) {
        let Some(status) = self.email_export_status.clone() else { return };
        let snapshot = status.lock().ok().map(|mut s| {
            let changed = s.3 != s.0;
            s.3 = s.0;
            (s.0, s.1, s.2.take(), changed)
        });
        match snapshot {
            Some((_, _, Some(summary), _)) => {
                self.email_export_status = None;
                notices::end_progress(self, ProgressKey::Emails);
                self.notify(summary);
            }
            Some((done, total, None, true)) if total > 0 => {
                let label = crate::i18n::fmt(tl!("{d} of {t} emails"), &[("d", &done.to_string()), ("t", &total.to_string())]);
                notices::set_progress(self, ProgressKey::Emails, ProgressNotice { label, fraction: done as f32 / total as f32, cancellable: false });
            }
            None => {
                // A poisoned lock: the worker panicked while holding it.
                self.email_export_status = None;
                notices::end_progress(self, ProgressKey::Emails);
                self.notify_tr("The email export stopped unexpectedly");
            }
            _ => {}
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn poll_email_export(&mut self) {}
}

/// What a finished export says: how many messages and files, where, and what needs a look.
#[cfg(not(target_arch = "wasm32"))]
fn summary(report: &pdfcraft_engine::FolderExport, out: &std::path::Path) -> String {
    let list = |items: &[(String, String)]| {
        let mut shown: Vec<String> = items.iter().take(LISTED).map(|(file, why)| format!("{file} ({why})")).collect();
        if items.len() > LISTED {
            shown.push(crate::i18n::fmt(tl!("and {n} more"), &[("n", &(items.len() - LISTED).to_string())]));
        }
        shown.join(", ")
    };
    let mut text = crate::i18n::fmt(
        tl!("Exported {emails} emails, each in its own folder, to {dir}"),
        &[("emails", &report.emails.to_string()), ("dir", &out.display().to_string())],
    );
    if !report.originals.is_empty() {
        text.push_str(". ");
        text.push_str(&crate::i18n::fmt(tl!("Kept as the original file: {names}"), &[("names", &list(&report.originals))]));
    }
    if !report.failed.is_empty() {
        text.push_str(". ");
        text.push_str(&crate::i18n::fmt(tl!("Left out: {names}"), &[("names", &list(&report.failed))]));
    }
    text
}
