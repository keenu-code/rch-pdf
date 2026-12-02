//! `email_export`: folders of email messages to PDFs, a folder per message named by its sent
//! time, subject and sender, holding the message and each attachment as its own file.

use std::path::Path;

use pdfcraft_automation::{Automation, Content, ToolError};
use serde_json::{Value, json};

fn auto(dir: &Path) -> Automation {
    Automation::new().with_root(dir).unwrap().with_clock(|| 1_700_000_000)
}

fn ok(a: &mut Automation, tool: &str, args: Value) -> Value {
    match a.call(tool, &args) {
        Ok(mut c) => match c.remove(0) {
            Content::Json(v) => v,
            other => panic!("{tool}: expected JSON, got {other:?}"),
        },
        Err(e) => panic!("{tool} {args}: {e}"),
    }
}

/// A message sent at `date` with a text attachment `name` holding `text`.
fn eml(subject: &str, date: &str, attachment: Option<(&str, &str)>) -> String {
    let mut out = format!(
        "From: Ada <ada@example.com>\r\nTo: b@example.com\r\nSubject: {subject}\r\nDate: {date}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"B\"\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nHello.\r\n"
    );
    if let Some((name, text)) = attachment {
        out.push_str(&format!(
            "--B\r\nContent-Type: text/plain; name=\"{name}\"\r\nContent-Disposition: attachment; filename=\"{name}\"\r\n\r\n{text}\r\n"
        ));
    }
    out.push_str("--B--\r\n");
    out
}

#[test]
fn email_export_writes_dated_pdfs_and_separate_attachments() {
    let dir = tempfile::tempdir().unwrap();
    let mail = dir.path().join("mail");
    std::fs::create_dir_all(mail.join("2025")).unwrap();
    std::fs::write(mail.join("b.eml"), eml("RE: Second", "Wed, 4 Nov 2026 10:00:00 +0000", Some(("minutes.txt", "Kea minutes")))).unwrap();
    std::fs::write(mail.join("2025/a.EML"), eml("First / draft", "Tue, 3 Nov 2026 10:00:00 +0000", None)).unwrap();
    std::fs::write(mail.join("notes.txt"), "not an email").unwrap();
    std::fs::write(mail.join("broken.msg"), "not an Outlook message").unwrap();
    let mut a = auto(dir.path());

    let made = ok(&mut a, "email_export", json!({ "paths": ["mail"], "out_dir": "out" }));
    assert_eq!(made["emails"], 2);
    let failed = made["failed"].as_array().unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0]["file"], "broken.msg");
    let listing = |dir: &Path| -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    };
    let folders = listing(&dir.path().join("out"));
    // The local time zone decides the hour; the order and the shape don't depend on it.
    assert_eq!(folders.len(), 2, "{folders:?}");
    assert!(folders[0].ends_with(" First draft (Ada)") && folders[1].ends_with(" RE Second (Ada)"), "{folders:?}");
    assert!(folders.iter().all(|n| n.as_bytes()[4] == b'-' && n.as_bytes()[7] == b'-' && n.as_bytes()[10] == b' '), "{folders:?}");
    assert_eq!(listing(&dir.path().join("out").join(&folders[0])), ["0 Email.pdf"]);
    assert_eq!(listing(&dir.path().join("out").join(&folders[1])), ["0 Email.pdf", "1 minutes.pdf"]);
    let minutes = dir.path().join("out").join(&folders[1]).join("1 minutes.pdf");
    let doc = ok(&mut a, "doc_open", json!({ "path": minutes.to_string_lossy() }))["doc"].as_u64().unwrap();
    let text = ok(&mut a, "text_extract", json!({ "doc": doc }))["pages"][0]["text"].as_str().unwrap().to_string();
    assert!(text.contains("Kea minutes"), "{text}");

    // Again into the same folder: nothing is replaced; the message gets a folder numbered (2).
    let again = ok(&mut a, "email_export", json!({ "paths": ["mail/b.eml"], "out_dir": "out" }));
    let written: Vec<&str> = again["written"].as_array().unwrap().iter().map(|p| p.as_str().unwrap()).collect();
    assert!(written[0].ends_with(" RE Second (Ada) (2)/0 Email.pdf") && written[1].ends_with(" RE Second (Ada) (2)/1 minutes.pdf"), "{written:?}");
    // The email's own list names the attachment file it sits beside.
    let doc = ok(&mut a, "doc_open", json!({ "path": written[0] }))["doc"].as_u64().unwrap();
    let text = ok(&mut a, "text_extract", json!({ "doc": doc }))["pages"][0]["text"].as_str().unwrap().to_string();
    let minutes = std::path::Path::new(written[1]).file_name().unwrap().to_string_lossy().into_owned();
    assert!(text.contains("ATTACHMENT:") && text.contains(&format!("saved as \"{minutes}\"")), "{text}");
    assert_eq!(std::fs::read_dir(dir.path().join("out")).unwrap().count(), 3);
}

#[test]
fn email_export_refuses_what_it_cannot_do() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("empty")).unwrap();
    let mut a = auto(dir.path());
    assert!(
        matches!(a.call("email_export", &json!({ "paths": ["empty"], "out_dir": "out" })), Err(ToolError::InvalidArgs(m)) if m.contains("no .eml or .msg"))
    );
    assert!(matches!(a.call("email_export", &json!({ "paths": [], "out_dir": "out" })), Err(ToolError::InvalidArgs(_))));
    assert!(a.call("email_export", &json!({ "paths": ["empty"] })).is_err());
    // Outside the automation root, for reading or for writing.
    assert!(a.call("email_export", &json!({ "paths": ["/etc"], "out_dir": "out" })).is_err());
    std::fs::write(dir.path().join("empty/m.eml"), eml("s", "Tue, 3 Nov 2026 10:00:00 +0000", None)).unwrap();
    assert!(a.call("email_export", &json!({ "paths": ["empty"], "out_dir": "../escape" })).is_err());
    assert!(!dir.path().join("../escape").exists());
}

/// B2 + B5: what the index says each message starts at is the Bates number stamped on the page
/// its bookmark opens, for every message, and the numbers run on every page without a gap.
#[test]
fn email_bundle_index_numbers_match_the_stamped_pages() {
    let dir = tempfile::tempdir().unwrap();
    let mail = dir.path().join("mail");
    std::fs::create_dir_all(&mail).unwrap();
    for (i, day) in [3, 4, 5, 6, 9].iter().enumerate() {
        let attachment = (i % 2 == 0).then_some(("note.txt", "Attached note.\u{000C}Second page of the note."));
        std::fs::write(mail.join(format!("m{i}.eml")), eml(&format!("Item {i}"), &format!("Tue, {day} Nov 2026 10:00:00 +0000"), attachment))
            .unwrap();
    }
    std::fs::write(
        mail.join("m0 again.eml"),
        eml("Item 0", "Tue, 3 Nov 2026 10:00:00 +0000", Some(("note.txt", "Attached note.\u{000C}Second page of the note."))),
    )
    .unwrap();
    let mut a = auto(dir.path());
    let made =
        ok(&mut a, "email_bundle", json!({ "paths": ["mail"], "out_dir": "out", "title": "Test matter", "numbering": "bates", "prefix": "TM-" }));
    assert_eq!(made["emails"], 6);
    assert_eq!(made["duplicates"].as_array().unwrap().len(), 1, "{made}");
    let pages = made["pages"].as_u64().unwrap() as usize;
    let doc = ok(&mut a, "doc_open", json!({ "path": made["bundle"].as_str().unwrap() }))["doc"].as_u64().unwrap();
    let text: Vec<String> = ok(&mut a, "text_extract", json!({ "doc": doc }))["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(text.len(), pages);
    // B5: every page carries its own Bates number, in sequence from TM-000001.
    for (i, t) in text.iter().enumerate() {
        assert!(t.contains(&format!("TM-{:06}", i + 1)), "page {}: {t}", i + 1);
    }
    // B2: each index entry's "- TM-nnnnnn" is the (1-based) page its bookmark opens.
    let marks = ok(&mut a, "bookmark_list", json!({ "doc": doc }))["bookmarks"].as_array().unwrap().clone();
    assert_eq!(marks.len(), 7, "index + 6 messages");
    assert_eq!(marks[0]["title"], "Correspondence index");
    let first = marks[1]["page"].as_u64().unwrap() as usize;
    let index_text = text[..first - 1].join("\n");
    for m in marks.iter().skip(1) {
        let title = m["title"].as_str().unwrap();
        let number = title.split('.').next().unwrap();
        let page = m["page"].as_u64().unwrap() as usize;
        let entry_line = index_text.lines().find(|l| l.trim_start().starts_with(&format!("{number}. "))).unwrap_or_default();
        assert!(entry_line.trim_end().ends_with(&format!("TM-{page:06}")), "{title}: index line {entry_line:?}, bookmark page {page}");
        assert!(text[page - 1].contains("Subject:") && text[page - 1].contains(&format!("TM-{page:06}")), "{title} opens on its message");
    }
    assert!(index_text.contains("DUPLICATE of 1") && index_text.contains("ALSO APPEARS as 2"), "{index_text}");
}
