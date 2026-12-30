use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use flate2::{read::DeflateDecoder, write::DeflateEncoder, Compression};
use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use std::io::{Read, Write};

const MAX_PAYLOAD: usize = 98_304;

#[no_mangle]
pub extern "system" fn Java_app_duet_calls_NativeBridge_nativePackCode<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    input: JString<'local>,
) -> jstring {
    let Ok(s) = env.get_string(&input) else {
        return std::ptr::null_mut();
    };
    let raw: String = s.into();
    if raw.len() > MAX_PAYLOAD {
        return env.new_string("").map(|j| j.into_raw()).unwrap_or(std::ptr::null_mut());
    }

    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    if encoder.write_all(raw.as_bytes()).is_err() {
        return env.new_string("").map(|j| j.into_raw()).unwrap_or(std::ptr::null_mut());
    }
    let Ok(compressed) = encoder.finish() else {
        return env.new_string("").map(|j| j.into_raw()).unwrap_or(std::ptr::null_mut());
    };
    let encoded = format!("duet1.{}", URL_SAFE_NO_PAD.encode(compressed));
    env.new_string(encoded)
        .map(|j| j.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_app_duet_calls_NativeBridge_nativeOpenCode<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    input: JString<'local>,
) -> jstring {
    let Ok(s) = env.get_string(&input) else {
        return std::ptr::null_mut();
    };
    let raw: String = s.into();
    let Some(rest) = raw.strip_prefix("duet1.") else {
        return env.new_string("").map(|j| j.into_raw()).unwrap_or(std::ptr::null_mut());
    };
    let Ok(compressed) = URL_SAFE_NO_PAD.decode(rest) else {
        return env.new_string("").map(|j| j.into_raw()).unwrap_or(std::ptr::null_mut());
    };

    let mut decoder = DeflateDecoder::new(&compressed[..]);
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match decoder.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if out.len() + n > MAX_PAYLOAD {
                    return env.new_string("").map(|j| j.into_raw()).unwrap_or(std::ptr::null_mut());
                }
                out.extend_from_slice(&buf[..n]);
            }
            Err(_) => {
                return env.new_string("").map(|j| j.into_raw()).unwrap_or(std::ptr::null_mut());
            }
        }
    }
    let Ok(decoded) = String::from_utf8(out) else {
        return env.new_string("").map(|j| j.into_raw()).unwrap_or(std::ptr::null_mut());
    };
    env.new_string(decoded)
        .map(|j| j.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_app_duet_calls_NativeBridge_nativeNormalizeMeetingId<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    input: JString<'local>,
) -> jstring {
    let Ok(s) = env.get_string(&input) else {
        return std::ptr::null_mut();
    };
    let raw: String = s.into();
    let digits: Vec<char> = raw
        .chars()
        .filter(|c| *c != ' ' && *c != '-')
        .collect();
    if digits.len() < 9 || digits.len() > 11 || !digits.iter().all(|c| c.is_ascii_digit()) {
        return env.new_string("").map(|j| j.into_raw()).unwrap_or(std::ptr::null_mut());
    }
    let mut out = String::with_capacity(14);
    for (i, ch) in digits.iter().enumerate() {
        if i == 3 || (digits.len() == 11 && i == 7) || (digits.len() != 11 && i == 6) {
            out.push('-');
        }
        out.push(*ch);
    }
    env.new_string(out)
        .map(|j| j.into_raw())
        .unwrap_or(std::ptr::null_mut())
}
