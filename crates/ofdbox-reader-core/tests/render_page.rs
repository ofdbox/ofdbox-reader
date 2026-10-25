//! 连续滚动视图依赖的逐页渲染接口。

use ofdbox_reader_core::{ReaderError, ReaderSession};

fn session() -> ReaderSession {
    let bytes = include_bytes!("fixtures/encrypted_user.pdf").to_vec();
    let mut session = ReaderSession::default();
    session
        .open_bytes_with_password(bytes, Some("user"))
        .expect("打开样例");
    session
}

#[test]
fn renders_any_page_by_index() {
    let mut session = session();
    let count = session.page_count();
    assert!(count >= 1);
    let page = session.render_page(0).expect("渲染第一页");
    assert!(page.data_url().starts_with("data:image/png;base64,"));
    assert!(page.width > 0 && page.height > 0);
}

#[test]
fn rejects_out_of_range_page() {
    let mut session = session();
    let count = session.page_count();
    let error = session.render_page(count).expect_err("越界应报错");
    assert!(matches!(error, ReaderError::PageOutOfRange(_)), "{error:?}");
}
