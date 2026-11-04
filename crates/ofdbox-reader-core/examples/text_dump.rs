//! Dump the text layer of a document (debug helper).

use ofdbox_reader_core::ReaderSession;

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: text_dump <document>");
        return;
    };
    let bytes = std::fs::read(&path).expect("read document");
    let mut session = ReaderSession::default();
    let count = session.open_bytes(bytes).expect("open document");
    println!("pages: {count}");
    let pages = count.min(3);
    for index in 0..pages {
        match session.page_text(index) {
            Ok(text) => {
                let preview: String = text.chars().take(120).collect();
                println!(
                    "page {index}: {} chars, preview: {:?}",
                    text.chars().count(),
                    preview
                );
            }
            Err(error) => println!("page {index}: error {error}"),
        }
    }
    let outline = session.outline().to_vec();
    println!("outline items: {}", outline.len());
    for item in outline.iter().take(5) {
        println!("  - {} (page {})", item.title, item.destination.page);
    }
    let attachments = session.attachments().to_vec();
    println!("attachments: {}", attachments.len());
    for attachment in &attachments {
        println!(
            "  - {} ({:?}, {} bytes)",
            attachment.name, attachment.format, attachment.size
        );
    }
    for query in ["China", "中国"] {
        match session.search(query) {
            Ok(hits) => println!("search {query:?}: {} hits", hits.len()),
            Err(error) => println!("search {query:?}: error {error}"),
        }
    }
}
