//! Per-page rendering API used by continuous scrolling.

use ofdbox_reader_core::{ReaderError, ReaderSession};

fn session() -> ReaderSession {
    let bytes = include_bytes!("fixtures/encrypted_user.pdf").to_vec();
    let mut session = ReaderSession::default();
    session
        .open_bytes_with_password(bytes, Some("user"))
        .expect("open sample");
    session
}

#[test]
fn renders_any_page_by_index() {
    let mut session = session();
    let count = session.page_count();
    assert!(count >= 1);
    let page = session.render_page(0).expect("render first page");
    assert!(page.data_url().starts_with("data:image/png;base64,"));
    assert!(page.width > 0 && page.height > 0);
}

#[test]
fn rejects_out_of_range_page() {
    let mut session = session();
    let count = session.page_count();
    let error = session
        .render_page(count)
        .expect_err("out of range must fail");
    assert!(matches!(error, ReaderError::PageOutOfRange(_)), "{error:?}");
}
