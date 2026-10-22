use ofdbox_reader_core::ReaderDocument;

#[test]
fn reports_and_accepts_password() {
    let bytes = include_bytes!("fixtures/encrypted_user.pdf").to_vec();
    let error = ReaderDocument::open_bytes(bytes.clone())
        .err()
        .expect("password required");
    assert!(error.is_password_required());

    let error = ReaderDocument::open_bytes_with_password(bytes.clone(), Some("wrong"))
        .err()
        .expect("wrong password");
    assert!(error.is_password_incorrect());

    let mut document = ReaderDocument::open_bytes_with_password(bytes, Some("user")).expect("open");
    assert_eq!(document.page_count(), 1);
    let rendered = document.render_page(0, 96.0).expect("render");
    assert!(rendered.png.starts_with(b"\x89PNG"));
}

#[test]
fn opens_permission_only_document() {
    let bytes = include_bytes!("fixtures/encrypted_owner.pdf").to_vec();
    let document = ReaderDocument::open_bytes(bytes).expect("open without password");
    assert_eq!(document.page_count(), 1);
}
