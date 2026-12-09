//! Reads the display name of an Android `content://` URI.
//!
//! The file picker hands over a URI, and only some providers put a readable name inside
//! it. The authoritative name lives in the provider's `OpenableColumns.DISPLAY_NAME`
//! column, which is what a file manager shows, so it has to be queried from the
//! `ContentResolver` over JNI.
//!
//! Tauri runs the app inside its own JNI setup and does not install `ndk_context`, so the
//! environment and the Activity both come from `WebviewWindow::with_webview` + the wry
//! `JniHandle`. Everything is fallible on purpose: a failure here must never stop a
//! document from opening, it only costs the title.

#[cfg(target_os = "android")]
pub use android::display_name;

#[cfg(not(target_os = "android"))]
pub fn display_name(_window: &tauri::WebviewWindow, _uri: &str) -> Option<String> {
    // No content providers outside Android.
    None
}

#[cfg(target_os = "android")]
mod android {
    use jni::JNIEnv;
    use jni::objects::{JObject, JString, JValue};
    use std::sync::mpsc;
    use std::time::Duration;
    use tauri::WebviewWindow;

    /// Column that holds the name a file manager would show.
    const DISPLAY_NAME: &str = "_display_name";
    /// The lookup runs on the UI thread; a slow provider must not hang the command.
    const TIMEOUT: Duration = Duration::from_millis(3000);

    pub fn display_name(window: &WebviewWindow, uri: &str) -> Option<String> {
        let (sender, receiver) = mpsc::channel();
        let uri = uri.to_owned();
        let dispatched = window.with_webview(move |webview| {
            let handle = webview.jni_handle();
            handle.exec(move |env, activity, _webview| {
                let _ = sender.send(query(env, activity, &uri));
            });
        });
        dispatched.ok()?;
        receiver.recv_timeout(TIMEOUT).ok().flatten()
    }

    /// `activity.contentResolver.query(uri, [OpenableColumns.DISPLAY_NAME], null, null, null)`.
    fn query(env: &mut JNIEnv<'_>, activity: &JObject<'_>, uri: &str) -> Option<String> {
        let uri_text = env.new_string(uri).ok()?;
        let uri_class = env.find_class("android/net/Uri").ok()?;
        let parsed = env
            .call_static_method(
                uri_class,
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&uri_text)],
            )
            .ok()?
            .l()
            .ok()?;

        let resolver = env
            .call_method(
                activity,
                "getContentResolver",
                "()Landroid/content/ContentResolver;",
                &[],
            )
            .ok()?
            .l()
            .ok()?;

        let column = env.new_string(DISPLAY_NAME).ok()?;
        let projection = env.new_object_array(1, "java/lang/String", &column).ok()?;
        let none = JObject::null();
        let cursor = env
            .call_method(
                &resolver,
                "query",
                "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;",
                &[
                    JValue::Object(&parsed),
                    JValue::Object(&projection),
                    JValue::Object(&none),
                    JValue::Object(&none),
                    JValue::Object(&none),
                ],
            )
            .ok()?
            .l()
            .ok()?;

        let name = read_name(env, &cursor, &column);
        let _ = env.call_method(&cursor, "close", "()V", &[]);
        name.filter(|text| !text.trim().is_empty())
    }

    fn read_name(
        env: &mut JNIEnv<'_>,
        cursor: &JObject<'_>,
        column: &JString<'_>,
    ) -> Option<String> {
        if cursor.is_null() {
            return None;
        }
        let has_row = env
            .call_method(cursor, "moveToFirst", "()Z", &[])
            .ok()?
            .z()
            .ok()?;
        if !has_row {
            return None;
        }
        let index = env
            .call_method(
                cursor,
                "getColumnIndex",
                "(Ljava/lang/String;)I",
                &[JValue::Object(column)],
            )
            .ok()?
            .i()
            .ok()?;
        if index < 0 {
            return None;
        }
        let value = env
            .call_method(
                cursor,
                "getString",
                "(I)Ljava/lang/String;",
                &[JValue::Int(index)],
            )
            .ok()?
            .l()
            .ok()?;
        if value.is_null() {
            return None;
        }
        env.get_string(&JString::from(value)).ok().map(String::from)
    }
}
