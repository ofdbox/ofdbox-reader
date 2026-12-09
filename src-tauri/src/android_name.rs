//! Reads the display name of an Android `content://` URI.
//!
//! The file picker hands over a URI, and only some providers put a readable name inside
//! it. The authoritative name lives in the provider's `OpenableColumns.DISPLAY_NAME`
//! column, which is what a file manager shows. There is no Rust API for that, so this
//! module queries the `ContentResolver` over JNI.
//!
//! Everything is fallible on purpose: a failure here must never stop a document from
//! opening, it only costs the title.

#[cfg(target_os = "android")]
pub fn display_name(uri: &str) -> Option<String> {
    use jni::JavaVM;
    use jni::objects::{JObject, JString, JValue};

    let context = ndk_context::android_context();
    // Safety: the context is installed by Tauri's Android glue before the app starts.
    let vm = unsafe { JavaVM::from_raw(context.vm().cast()) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;

    let uri_class = env.find_class("android/net/Uri").ok()?;
    let uri_text = env.new_string(uri).ok()?;
    let parsed_uri = env
        .call_static_method(
            uri_class,
            "parse",
            "(Ljava/lang/String;)Landroid/net/Uri;",
            &[JValue::Object(&uri_text)],
        )
        .ok()?
        .l()
        .ok()?;
    if parsed_uri.is_null() {
        return None;
    }

    // Safety: the handle points at the Activity, which outlives this call.
    let activity = unsafe { JObject::from_raw(context.context().cast()) };
    let resolver = env
        .call_method(
            &activity,
            "getContentResolver",
            "()Landroid/content/ContentResolver;",
            &[],
        )
        .ok()?
        .l()
        .ok()?;
    if resolver.is_null() {
        return None;
    }

    // OpenableColumns.DISPLAY_NAME
    let column = env.new_string("_display_name").ok()?;
    let projection = env.new_object_array(1, "java/lang/String", &column).ok()?;
    let null = JObject::null();
    let cursor = env
        .call_method(
            &resolver,
            "query",
            "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;",
            &[
                JValue::Object(&parsed_uri),
                JValue::Object(&projection),
                JValue::Object(&null),
                JValue::Object(&null),
                JValue::Object(&null),
            ],
        )
        .ok()?
        .l()
        .ok()?;
    if cursor.is_null() {
        return None;
    }

    let has_row = env
        .call_method(&cursor, "moveToFirst", "()Z", &[])
        .ok()?
        .z()
        .ok()?;
    if !has_row {
        let _ = env.call_method(&cursor, "close", "()V", &[]);
        return None;
    }

    let index = env
        .call_method(
            &cursor,
            "getColumnIndex",
            "(Ljava/lang/String;)I",
            &[JValue::Object(&column)],
        )
        .ok()?
        .i()
        .ok()?;
    let name = if index < 0 {
        None
    } else {
        let value = env
            .call_method(
                &cursor,
                "getString",
                "(I)Ljava/lang/String;",
                &[JValue::Int(index)],
            )
            .ok()?
            .l()
            .ok()?;
        if value.is_null() {
            None
        } else {
            env.get_string(&JString::from(value))
                .ok()
                .map(|text| String::from(text))
        }
    };
    let _ = env.call_method(&cursor, "close", "()V", &[]);

    name.filter(|text| !text.trim().is_empty())
}

/// Non-Android hosts have no content providers, so there is nothing to look up.
#[cfg(not(target_os = "android"))]
pub fn display_name(_uri: &str) -> Option<String> {
    None
}
