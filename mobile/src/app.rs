use base64::Engine as _;
use dioxus::prelude::*;
use ofdbox_reader_ui::{
    PageStage, PasswordDialog, ReaderHandle, ReaderStyles, SettingsDialog,
    use_reader_with_thumbnails,
};

/// Bypass Dioxus' Android file input and let the WebView open the system file picker.
fn pick_file(mut reader: ReaderHandle) {
    spawn(async move {
        let mut eval = document::eval(
            r#"
            const input = document.createElement('input');
            input.type = 'file';
            input.accept = '*/*';
            input.setAttribute('data-dioxus-file-listener', 'true');
            input.style.position = 'fixed';
            input.style.left = '-9999px';
            input.style.width = '1px';
            input.style.height = '1px';
            document.body.appendChild(input);

            const picked = await Promise.race([
                new Promise((resolve) => {
                    input.addEventListener('change', () => resolve(input.files[0] || null), { once: true });
                    input.addEventListener('cancel', () => resolve(null), { once: true });
                    input.click();
                }),
                new Promise((resolve) => setTimeout(() => resolve('__timeout__'), 120000)),
            ]);

            if (picked === '__timeout__') {
                input.remove();
                dioxus.send('timeout');
                return;
            }
            if (!picked) {
                input.remove();
                dioxus.send('cancel');
                return;
            }

            const dataUrl = await new Promise((resolve, reject) => {
                const fileReader = new FileReader();
                fileReader.onload = () => resolve(fileReader.result);
                fileReader.onerror = () => reject(fileReader.error);
                fileReader.readAsDataURL(picked);
            });

            dioxus.send('ok');
            dioxus.send(picked.name);
            dioxus.send(dataUrl);
            input.remove();
            "#,
        );

        let status = match eval.recv::<String>().await {
            Ok(status) => status,
            Err(_) => return,
        };

        match status.as_str() {
            "ok" => {}
            "timeout" => {
                reader.error.set(Some(
                    "system file picker did not respond, please retry".to_owned(),
                ));
                return;
            }
            _ => return,
        }

        let Ok(name) = eval.recv::<String>().await else {
            return;
        };
        let Ok(data_url) = eval.recv::<String>().await else {
            return;
        };

        let lower = name.to_ascii_lowercase();
        if !(lower.ends_with(".ofd") || lower.ends_with(".pdf") || lower.ends_with(".docx")) {
            reader
                .error
                .set(Some("please choose an OFD, PDF or DOCX file".to_owned()));
            return;
        }

        let Some((_, payload)) = data_url.split_once(',') else {
            reader.error.set(Some("invalid file data".to_owned()));
            return;
        };

        match base64::engine::general_purpose::STANDARD.decode(payload) {
            Ok(bytes) => reader.open_bytes(name, bytes),
            Err(error) => reader
                .error
                .set(Some(format!("failed to decode file: {error}"))),
        }
    });
}

/// Mobile layout: title/open button on top, full-screen page in the middle, pager at the bottom.
#[component]
pub fn App() -> Element {
    let mut reader = use_reader_with_thumbnails(false);

    let count = (reader.page_count)();
    let current = (reader.current_page)();
    let file_name = (reader.file_name)();
    let error = (reader.error)();
    let loading = (reader.loading)();
    let url = (reader.page_url)();
    let password_required = (reader.password_pending)().is_some();
    let password_error = (reader.password_error)();

    rsx! {
        ReaderStyles {}
        div { class: "reader mobile",
            header { class: "mobile-top",
                div { class: "brand", "OFDBox" }
                button {
                    class: "open-file",
                    onclick: move |_| pick_file(reader),
                    "打开文件"
                }
                button {
                    class: "open-file",
                    onclick: move |_| {
                        let mut reader = reader;
                        reader.open_settings();
                    },
                    "设置"
                }
            }
            if let Some(name) = file_name {
                div { class: "mobile-file", "{name}" }
            }
            PageStage {
                    reader,
                    url,
                    loading,
                    error,
                    empty: count == 0,
                    on_retry: move |_| {
                        let mut reader = reader;
                        reader.refresh();
                    },
                }
            footer { class: "mobile-bottom",
                button {
                    disabled: current == 0,
                    onclick: move |_| reader.step(-1),
                    "上一页"
                }
                span { class: "page-indicator", "{current + 1} / {count}" }
                button {
                    disabled: count == 0 || current + 1 >= count,
                    onclick: move |_| reader.step(1),
                    "下一页"
                }
            }
            SettingsDialog { reader }
            if password_required {
                PasswordDialog {
                    message: password_error,
                    on_submit: move |password| reader.submit_password(password),
                    on_cancel: move |_| reader.cancel_password(),
                }
            }
        }
    }
}
