package app.duet.calls;

import android.util.Base64;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.zip.Deflater;
import java.util.zip.DeflaterOutputStream;
import java.util.zip.Inflater;
import java.util.zip.InflaterInputStream;

/**
 * Native Rust JNI bridge (`libduet_native.so`) with pure-Java fallback for JVM unit tests
 * and graceful degradation. Preserves 100% compatibility with original `duet1.` invite codes.
 */
public final class NativeBridge {
    private static final int MAX_BYTES = 98304;
    private static final boolean NATIVE_LOADED;

    static {
        boolean loaded = false;
        try {
            System.loadLibrary("duet_native");
            loaded = true;
        } catch (Throwable ignored) {
            loaded = false;
        }
        NATIVE_LOADED = loaded;
    }

    private NativeBridge() {}

    public static boolean isNativeLoaded() {
        return NATIVE_LOADED;
    }

    private static native String nativePackCode(String input);
    private static native String nativeOpenCode(String input);
    private static native String nativeNormalizeMeetingId(String input);

    public static String code(String op, String body) {
        if (body == null || body.length() > MAX_BYTES) {
            return "";
        }
        if (NATIVE_LOADED) {
            try {
                String res = "pack".equals(op) ? nativePackCode(body) : nativeOpenCode(body);
                return res != null ? res : "";
            } catch (Throwable ignored) {
                // Fall back to Java implementation
            }
        }
        return codeFallback(op, body);
    }

    public static String codeFallback(String op, String body) {
        if (body == null || body.length() > MAX_BYTES) {
            return "";
        }
        try {
            if ("pack".equals(op)) {
                ByteArrayOutputStream baos = new ByteArrayOutputStream();
                Deflater deflater = new Deflater(6, true);
                try (DeflaterOutputStream dos = new DeflaterOutputStream(baos, deflater)) {
                    dos.write(body.getBytes(StandardCharsets.UTF_8));
                } finally {
                    deflater.end();
                }
                return "duet1." + Base64.encodeToString(baos.toByteArray(), Base64.NO_WRAP | Base64.NO_PADDING | Base64.URL_SAFE);
            } else {
                if (!body.startsWith("duet1.")) {
                    return "";
                }
                byte[] decoded = Base64.decode(body.substring(6), Base64.NO_WRAP | Base64.NO_PADDING | Base64.URL_SAFE);
                ByteArrayOutputStream baos = new ByteArrayOutputStream();
                Inflater inflater = new Inflater(true);
                try (InflaterInputStream iis = new InflaterInputStream(new ByteArrayInputStream(decoded), inflater)) {
                    byte[] buf = new byte[4096];
                    int read;
                    while ((read = iis.read(buf)) != -1) {
                        if (baos.size() + read > MAX_BYTES) {
                            return "";
                        }
                        baos.write(buf, 0, read);
                    }
                } finally {
                    inflater.end();
                }
                return baos.toString(StandardCharsets.UTF_8.name());
            }
        } catch (Exception e) {
            return "";
        }
    }

    public static String normalizeMeetingId(String raw) {
        if (raw == null) return "";
        if (NATIVE_LOADED) {
            try {
                String res = nativeNormalizeMeetingId(raw);
                return res != null ? res : "";
            } catch (Throwable ignored) {}
        }
        return normalizeMeetingIdFallback(raw);
    }

    public static String normalizeMeetingIdFallback(String raw) {
        if (raw == null) return "";
        StringBuilder digits = new StringBuilder();
        for (int i = 0; i < raw.length(); i++) {
            char c = raw.charAt(i);
            if (c == ' ' || c == '-') continue;
            if (c < '0' || c > '9') return "";
            digits.append(c);
            if (digits.length() > 11) return "";
        }
        int len = digits.length();
        if (len < 9 || len > 11) return "";
        StringBuilder out = new StringBuilder();
        for (int i = 0; i < len; i++) {
            if (i == 3 || (len == 11 && i == 7) || (len != 11 && i == 6)) {
                out.append('-');
            }
            out.append(digits.charAt(i));
        }
        return out.toString();
    }
}
