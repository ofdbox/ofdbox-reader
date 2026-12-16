use ofdbox_reader_core::ReaderDocument;

#[test]
fn lists_and_reads_embedded_files() {
    let bytes = include_bytes!("fixtures/attachment.pdf").to_vec();
    let mut document = ReaderDocument::open_bytes(bytes).expect("open");
    let attachments = document.attachments().to_vec();
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].name, "readme.txt");
    assert_eq!(attachments[0].format.as_deref(), Some("text/plain"));
    assert_eq!(attachments[0].size, 5);
    let data = document
        .attachment_bytes(attachments[0].id)
        .expect("attachment bytes");
    assert_eq!(data, b"hello");
}
