package app.duet.calls;

import android.Manifest;
import android.app.Activity;
import android.app.DownloadManager;
import android.content.ActivityNotFoundException;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.media.projection.MediaProjectionManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.os.IBinder;
import android.provider.CalendarContract;
import android.view.View;
import android.view.WindowInsets;
import android.webkit.JavascriptInterface;
import android.webkit.PermissionRequest;
import android.webkit.URLUtil;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.Toast;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.List;

public final class MainActivity extends Activity {
    private static final String LOCAL = "https://appassets.androidplatform.net";
    private static final int REQ_PERMISSIONS = 12;
    private static final int REQ_FILE_CHOOSER = 13;
    private static final int REQ_SCREEN_CAPTURE = 14;

    private LinearLayout root;
    private LinearLayout bar;
    private WebView home;
    private WebView zoom;
    private String zoomUrl;
    PermissionRequest pending;
    private ValueCallback<Uri[]> filePathCallback;

    private AudioRouteManager audioRouteManager;
    private GoogleAuthHelper googleAuthHelper;
    private CallForegroundService callService;
    private boolean serviceBound = false;
    private OnBackInvokedCallback backCallback;

    private final ServiceConnection serviceConn = new ServiceConnection() {
        @Override
        public void onServiceConnected(ComponentName name, IBinder binder) {
            callService = ((CallForegroundService.LocalBinder) binder).getService();
            serviceBound = true;
        }

        @Override
        public void onServiceDisconnected(ComponentName name) {
            callService = null;
            serviceBound = false;
        }
    };

    void toast(String msg) {
        Toast.makeText(this, msg, Toast.LENGTH_SHORT).show();
    }

    boolean approved(Uri uri) {
        return uri != null
            && "https".equals(uri.getScheme())
            && uri.getUserInfo() == null
            && uri.getPort() == -1;
    }

    boolean isZoom(Uri uri) {
        if (!approved(uri)) return false;
        String host = uri.getHost();
        if (host == null) return false;
        return "zoom.us".equals(host)
            || host.endsWith(".zoom.us")
            || "zoom.com".equals(host)
            || host.endsWith(".zoom.com");
    }

    void openExternal(Uri uri) {
        if (!approved(uri)) return;
        try {
            Intent intent = new Intent(Intent.ACTION_VIEW, uri);
            intent.addCategory(Intent.CATEGORY_BROWSABLE);
            startActivity(intent);
        } catch (ActivityNotFoundException e) {
            toast("No browser available");
        }
    }

    void cancelPermission() {
        if (pending != null) {
            pending.deny();
            pending = null;
        }
    }

    void request(PermissionRequest req, boolean local) {
        Uri origin = req.getOrigin();
        if (pending != null) {
            req.deny();
            return;
        }
        String originStr = origin != null ? origin.getScheme() + "://" + origin.getAuthority() : "";
        boolean allowedOrigin = local ? LOCAL.equals(originStr) : isZoom(origin);
        if (!allowedOrigin) {
            req.deny();
            return;
        }

        List<String> needed = new ArrayList<>();
        for (String r : req.getResources()) {
            String perm;
            if (PermissionRequest.RESOURCE_AUDIO_CAPTURE.equals(r)) {
                perm = Manifest.permission.RECORD_AUDIO;
            } else if (PermissionRequest.RESOURCE_VIDEO_CAPTURE.equals(r)) {
                perm = Manifest.permission.CAMERA;
            } else {
                req.deny();
                return;
            }
            if (checkSelfPermission(perm) != PackageManager.PERMISSION_GRANTED) {
                needed.add(perm);
            }
        }
        if (needed.isEmpty()) {
            req.grant(req.getResources());
        } else {
            pending = req;
            requestPermissions(needed.toArray(new String[0]), REQ_PERMISSIONS);
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == REQ_PERMISSIONS && pending != null) {
            PermissionRequest req = pending;
            pending = null;
            for (int r : grantResults) {
                if (r != PackageManager.PERMISSION_GRANTED) {
                    req.deny();
                    return;
                }
            }
            if (grantResults.length > 0) {
                req.grant(req.getResources());
            } else {
                req.deny();
            }
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_FILE_CHOOSER) {
            if (filePathCallback != null) {
                Uri[] results = WebChromeClient.FileChooserParams.parseResult(resultCode, data);
                filePathCallback.onReceiveValue(results);
                filePathCallback = null;
            }
        } else if (requestCode == REQ_SCREEN_CAPTURE) {
            if (resultCode == RESULT_OK && data != null && callService != null) {
                callService.startScreenCapture(resultCode, data, dataUrl -> runOnUiThread(() -> {
                    if (home != null) {
                        home.evaluateJavascript(
                            "window.__duetOnNativeScreenFrame && window.__duetOnNativeScreenFrame(" + quoteJs(dataUrl) + ");",
                            null
                        );
                    }
                }));
            } else {
                toast("Screen share permission canceled");
            }
        }
    }

    private static String quoteJs(String s) {
        return "\"" + s.replace("\\", "\\\\").replace("\"", "\\\"").replace("\n", "") + "\"";
    }

    private static String mimeForPath(String path) {
        if (path.endsWith(".html")) return "text/html";
        if (path.endsWith(".js")) return "text/javascript";
        if (path.endsWith(".css")) return "text/css";
        if (path.endsWith(".svg")) return "image/svg+xml";
        if (path.endsWith(".png")) return "image/png";
        if (path.endsWith(".json")) return "application/json";
        if (path.endsWith(".wasm")) return "application/wasm";
        return "application/octet-stream";
    }

    private WebView make(boolean local) {
        WebView wv = new WebView(this);
        wv.setBackgroundColor(Color.parseColor("#0B1014"));
        WebSettings s = wv.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setAllowContentAccess(false);
        s.setAllowFileAccess(false);
        s.setMediaPlaybackRequiresUserGesture(false);
        s.setMixedContentMode(local ? WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE : WebSettings.MIXED_CONTENT_NEVER_ALLOW);

        wv.setWebChromeClient(new WebChromeClient() {
            @Override
            public void onPermissionRequest(PermissionRequest req) {
                request(req, local);
            }

            @Override
            public void onPermissionRequestCanceled(PermissionRequest req) {
                if (pending == req) pending = null;
            }

            @Override
            public boolean onShowFileChooser(WebView view, ValueCallback<Uri[]> cb, FileChooserParams params) {
                if (!local) return false;
                if (filePathCallback != null) filePathCallback.onReceiveValue(null);
                filePathCallback = cb;
                try {
                    startActivityForResult(params.createIntent(), REQ_FILE_CHOOSER);
                    return true;
                } catch (ActivityNotFoundException e) {
                    filePathCallback = null;
                    return false;
                }
            }
        });

        wv.setDownloadListener((url, ua, cd, mime, len) -> {
            try {
                if (url.startsWith("http://") || url.startsWith("https://")) {
                    DownloadManager.Request req = new DownloadManager.Request(Uri.parse(url));
                    req.setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED);
                    String filename = URLUtil.guessFileName(url, cd, mime);
                    req.setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, filename);
                    DownloadManager dm = (DownloadManager) getSystemService(Context.DOWNLOAD_SERVICE);
                    if (dm != null) {
                        dm.enqueue(req);
                        toast("Downloading " + filename);
                    }
                }
            } catch (Throwable ignored) {}
        });

        wv.setWebViewClient(new WebViewClient() {
            @Override
            public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest req) {
                if (!local) return null;
                Uri uri = req.getUrl();
                if (!"https".equals(uri.getScheme()) || !"appassets.androidplatform.net".equals(uri.getHost())) {
                    return null;
                }
                String path = uri.getPath();
                if (path == null || path.isEmpty() || "/".equals(path)) path = "/index.html";
                String rel = path.startsWith("/") ? path.substring(1) : path;
                if (rel.contains("..") || rel.contains("\\")) {
                    return forbidden();
                }
                try {
                    InputStream is = getAssets().open(rel);
                    return new WebResourceResponse(mimeForPath(rel), "utf-8", is);
                } catch (IOException e) {
                    return forbidden();
                }
            }

            private WebResourceResponse forbidden() {
                return new WebResourceResponse("text/plain", "utf-8", 403, "Forbidden", null, new ByteArrayInputStream(new byte[0]));
            }

            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest req) {
                if (!req.isForMainFrame()) return local;
                Uri uri = req.getUrl();
                if (isZoom(uri)) {
                    if (!local) return false;
                    openZoom(uri);
                    return true;
                }
                if (approved(uri) && (!local || "meet.jit.si".equals(uri.getHost()))) {
                    openExternal(uri);
                    return true;
                }
                if (!local) toast("Use Open externally if Zoom needs another app.");
                return true;
            }

            @Override
            public void onReceivedError(WebView view, WebResourceRequest req, WebResourceError err) {
                if (!local && req.isForMainFrame()) {
                    toast("Unable to load Zoom. Try Open externally.");
                }
            }
        });

        return wv;
    }

    void openZoom(Uri uri) {
        if (zoom != null) return;
        zoomUrl = uri.toString();
        home.setVisibility(View.GONE);
        bar.setVisibility(View.VISIBLE);
        zoom = make(false);
        root.addView(zoom, new LinearLayout.LayoutParams(-1, 0, 1.0f));
        zoom.loadUrl(zoomUrl);
    }

    void closeZoom() {
        if (zoom == null) return;
        cancelPermission();
        root.removeView(zoom);
        zoom.stopLoading();
        zoom.destroy();
        zoom = null;
        bar.setVisibility(View.GONE);
        home.setVisibility(View.VISIBLE);
    }

    private void handleBack() {
        if (zoom != null) {
            closeZoom();
            return;
        }
        if (home != null) {
            home.evaluateJavascript(
                "document.getElementById('meetingRoom').hidden",
                val -> {
                    if ("false".equals(val)) {
                        home.evaluateJavascript("document.getElementById('ctlLeaveBtn').click()", null);
                    } else {
                        finish();
                    }
                }
            );
        } else {
            finish();
        }
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        handleBack();
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        audioRouteManager = new AudioRouteManager(this);
        googleAuthHelper = new GoogleAuthHelper(this);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            backCallback = this::handleBack;
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                backCallback
            );
            if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS}, 15);
            }
        }

        root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(Color.parseColor("#0B1014"));
        root.setOnApplyWindowInsetsListener((v, insets) -> {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                android.graphics.Insets sys = insets.getInsets(WindowInsets.Type.systemBars());
                v.setPadding(sys.left, sys.top, sys.right, sys.bottom);
            } else {
                v.setPadding(
                    insets.getSystemWindowInsetLeft(),
                    insets.getSystemWindowInsetTop(),
                    insets.getSystemWindowInsetRight(),
                    insets.getSystemWindowInsetBottom()
                );
            }
            return insets;
        });
        setContentView(root);

        bar = new LinearLayout(this);
        Button backBtn = new Button(this);
        backBtn.setText("‹ Duet");
        backBtn.setOnClickListener(v -> closeZoom());
        Button extBtn = new Button(this);
        extBtn.setText("Open externally");
        extBtn.setOnClickListener(v -> openExternal(Uri.parse(zoomUrl)));
        bar.addView(backBtn);
        bar.addView(extBtn);
        bar.setVisibility(View.GONE);
        root.addView(bar);

        home = make(true);
        home.addJavascriptInterface(new LocalBridge(), "Mobile");
        root.addView(home, new LinearLayout.LayoutParams(-1, 0, 1.0f));
        home.loadUrl(LOCAL + "/index.html");
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (home != null) home.onResume();
        if (zoom != null) zoom.onResume();
    }

    @Override
    protected void onPause() {
        if (zoom != null) zoom.onPause();
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        cancelPermission();
        closeZoom();
        if (serviceBound) {
            try { unbindService(serviceConn); } catch (Throwable ignored) {}
            serviceBound = false;
        }
        if (home != null) {
            root.removeView(home);
            home.destroy();
            home = null;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && backCallback != null) {
            try { getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(backCallback); } catch (Throwable ignored) {}
        }
        super.onDestroy();
    }

    public final class LocalBridge {
        @JavascriptInterface
        public String code(String op, String body) {
            return NativeBridge.code(op, body);
        }

        @JavascriptInterface
        public void calendar(String url, long startMs, long endMs) {
            calendar(url, startMs, endMs, "DUET Meeting");
        }

        @JavascriptInterface
        public void calendar(String url, long startMs, long endMs, String title) {
            if (url == null || endMs <= startMs || (endMs - startMs) > 86_400_000L) return;
            boolean validUrl = url.matches("https://meet[.]jit[.]si/Duet[a-f0-9]{32}")
                || url.startsWith("http://")
                || url.startsWith("https://");
            if (!validUrl) return;
            runOnUiThread(() -> {
                try {
                    Intent i = new Intent(Intent.ACTION_INSERT)
                        .setData(CalendarContract.Events.CONTENT_URI)
                        .putExtra("beginTime", startMs)
                        .putExtra("endTime", endMs)
                        .putExtra("title", title != null && !title.isEmpty() ? title : "DUET Meeting")
                        .putExtra("description", url);
                    startActivity(i);
                } catch (ActivityNotFoundException e) {
                    toast("No calendar available. Copy the meeting link instead.");
                }
            });
        }

        @JavascriptInterface
        public void startCallService(String meetingCode) {
            runOnUiThread(() -> {
                Intent svc = new Intent(MainActivity.this, CallForegroundService.class);
                svc.setAction(CallForegroundService.ACTION_START);
                svc.putExtra(CallForegroundService.EXTRA_MEETING_CODE, meetingCode);
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    startForegroundService(svc);
                } else {
                    startService(svc);
                }
                bindService(svc, serviceConn, Context.BIND_AUTO_CREATE);
                audioRouteManager.setCallMode(true);
            });
        }

        @JavascriptInterface
        public void stopCallService() {
            runOnUiThread(() -> {
                audioRouteManager.setCallMode(false);
                if (serviceBound) {
                    try { unbindService(serviceConn); } catch (Throwable ignored) {}
                    serviceBound = false;
                }
                Intent svc = new Intent(MainActivity.this, CallForegroundService.class);
                svc.setAction(CallForegroundService.ACTION_STOP);
                startService(svc);
            });
        }

        @JavascriptInterface
        public void setAudioRoute(String route) {
            runOnUiThread(() -> audioRouteManager.setRoute(route));
        }

        @JavascriptInterface
        public void startScreenShare() {
            runOnUiThread(() -> {
                MediaProjectionManager mpm = (MediaProjectionManager) getSystemService(Context.MEDIA_PROJECTION_SERVICE);
                if (mpm != null) {
                    startActivityForResult(mpm.createScreenCaptureIntent(), REQ_SCREEN_CAPTURE);
                }
            });
        }

        @JavascriptInterface
        public void stopScreenShare() {
            runOnUiThread(() -> {
                if (callService != null) callService.stopCapture();
            });
        }

        @JavascriptInterface
        public boolean isNativeLoaded() {
            return NativeBridge.isNativeLoaded();
        }

        @JavascriptInterface
        public boolean hasNativeGoogleSignIn() {
            return googleAuthHelper != null;
        }

        @JavascriptInterface
        public void startGoogleSignIn(String serverClientId, String nonce) {
            runOnUiThread(() -> {
                if (googleAuthHelper == null) return;
                googleAuthHelper.signIn(serverClientId, nonce, (ok, cancelled, idToken, error) -> runOnUiThread(() -> {
                    if (home == null) return;
                    String jsonPayload = "{"
                        + "\"ok\":" + ok + ","
                        + "\"cancelled\":" + cancelled + ","
                        + "\"id_token\":" + (idToken != null ? quoteJs(idToken) : "null") + ","
                        + "\"error\":" + (error != null ? quoteJs(error) : "null")
                        + "}";
                    home.evaluateJavascript(
                        "window.__duetOnGoogleAuthResult && window.__duetOnGoogleAuthResult(" + jsonPayload + ");",
                        null
                    );
                }));
            });
        }

        @JavascriptInterface
        public void signOutGoogle() {
            runOnUiThread(() -> {
                if (googleAuthHelper != null) googleAuthHelper.signOut();
            });
        }
    }
}
