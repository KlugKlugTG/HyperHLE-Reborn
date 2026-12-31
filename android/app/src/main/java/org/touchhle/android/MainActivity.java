/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 *
 * Parts of this file are derived from SDL 2's Android project template, which
 * has a different license. Please see vendor/SDL/LICENSE.txt for details.
 */
package org.touchhle.android;

import android.app.Activity;
import android.content.ContentResolver;
import android.content.Intent;
import android.content.res.Configuration;
import android.content.res.Resources;
import android.net.wifi.WifiManager;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Matrix;
import android.media.ExifInterface;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.LocaleList;
import android.provider.OpenableColumns;
import android.util.Log;

import org.libsdl.app.SDLActivity;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.Locale;

/**
 * A wrapper class over SDLActivity
 */

public class MainActivity extends SDLActivity {
    private static final String TAG = "touchHLE";

    // Public accessor for SDLActivity's protected static mSingleton, so
    // helper classes in this package (HostMedia) can reach the Activity.
    public static android.app.Activity getActivity() {
        return mSingleton;
    }

    // Keeps Wi-Fi multicast packets flowing while the app runs. Without this
    // the Android Wi-Fi driver filters mDNS (224.0.0.251:5353), breaking
    // Bonjour/CFNetService local multiplayer discovery. Held for the process
    // lifetime; released when the activity is destroyed.
    private static android.net.wifi.WifiManager.MulticastLock multicastLock;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        // Acquire the multicast lock here (not just declare it): Android
        // Wi-Fi drivers drop multicast unless the app holds it, which broke
        // Bonjour/NSNetService LAN discovery (GameKit, Gameloft games).
        try {
            android.net.wifi.WifiManager wm =
                    (android.net.wifi.WifiManager) getApplicationContext()
                            .getSystemService(android.content.Context.WIFI_SERVICE);
            if (wm != null && multicastLock == null) {
                multicastLock = wm.createMulticastLock("touchHLE_mdns");
                multicastLock.setReferenceCounted(false);
                multicastLock.acquire();
                Log.i(TAG, "Wi-Fi multicast lock acquired (mDNS discovery enabled)");
            }
        } catch (Exception e) {
            Log.w(TAG, "Couldn't acquire Wi-Fi multicast lock", e);
        }
    }

    @Override
    protected void onDestroy() {
        try {
            if (multicastLock != null) {
                if (multicastLock.isHeld()) {
                    multicastLock.release();
                }
                multicastLock = null;
            }
        } catch (Exception e) {
            Log.w(TAG, "Couldn't release Wi-Fi multicast lock", e);
        }
        super.onDestroy();
    }

    // Message ID sent from the Rust app picker (see window.rs) to open the
    // .ipa file picker. Must match window.rs ADD_IPA_COMMAND.
    private static final int MSG_ADD_IPA = 0x8000;

    // The same for a photo in the dashboard, see src/achievements/dashboard/
    // dialog.rs. 0x8001 is reserved, see onUnhandledMessage.
    private static final int MSG_CHOOSE_PHOTO = 0x8002;

    // Request codes for system document pickers started by this activity.
    private static final int REQUEST_ADD_IPA = 1;
    private static final int REQUEST_OPEN_APPS_FOLDER = 2;
    private static final int REQUEST_INSTALL_UNKNOWN_APPS = 3;
    private static final int REQUEST_CHOOSE_PHOTO = 4;

    // More than any camera makes; it has to fit into memory.
    private static final int MAXIMUM_PHOTO = 64 * 1024 * 1024;
    // The longest side of what HyperHLE gets. It makes them smaller itself.
    private static final int PHOTO_SIDE = 2048;

    // APK queued for installation while the user grants the "Install unknown
    // apps" permission on Android 8.0+.
    private static volatile File pendingInstallApkFile = null;

    // =====================================================================
    // Real WebView overlay support (called from Rust via JNI; see
    // src/android_web_view.rs). Each UIWebView in the emulated app can
    // display a genuine Android WebView layered on top of the SDL surface,
    // with real page loading (HTML/CSS/JS), link navigation, back/forward
    // and JavaScript evaluation.
    // =====================================================================
    private static final java.util.HashMap<Integer, android.webkit.WebView> webOverlays =
            new java.util.HashMap<Integer, android.webkit.WebView>();
    private static int nextWebOverlayId = 1;
    // What the web view of the emulated iPhone says it is.
    private static volatile String webUserAgent = null;

    // Must match WebEventKind in src/android_web_view.rs.
    private static final int WEB_NAVIGATE = 0;
    private static final int WEB_LINK = 1;
    private static final int WEB_STARTED = 2;
    private static final int WEB_FINISHED = 3;
    private static final int WEB_FAILED = 4;

    // Tells the emulated app what happens in an overlay. This only queues the
    // event, so that the UI thread never waits for the app.
    private static native void webOverlayEvent(int id, int kind, int code, String url);

    public static void setWebUserAgent(final String userAgent) {
        webUserAgent = userAgent;
    }

    // Reports the pages of one overlay to the app, which decides about every
    // navigation (-webView:shouldStartLoadWithRequest:navigationType:). For
    // example, the end of a login is a redirect to an address that only the
    // app knows.
    private static final class OverlayClient extends android.webkit.WebViewClient {
        private final int id;
        // Whether the app is being asked about a navigation. The page that is
        // interrupted for that didn't finish.
        private boolean asking = false;
        private boolean failed = false;

        OverlayClient(int id) {
            this.id = id;
        }

        @Override
        @SuppressWarnings("deprecation")
        public boolean shouldOverrideUrlLoading(android.webkit.WebView view, String url) {
            return ask(view, url, true, false);
        }

        @Override
        @android.annotation.TargetApi(Build.VERSION_CODES.N)
        public boolean shouldOverrideUrlLoading(android.webkit.WebView view,
                                                android.webkit.WebResourceRequest request) {
            return ask(view, request.getUrl().toString(), request.isForMainFrame(),
                    request.hasGesture() && !request.isRedirect());
        }

        private boolean ask(android.webkit.WebView view, String url, boolean mainFrame,
                            boolean gesture) {
            if (!mainFrame && url.matches("(?i)(https?|about|data|blob):.*")) {
                return false;
            }
            int hit = view.getHitTestResult().getType();
            boolean link = gesture
                    && (hit == android.webkit.WebView.HitTestResult.SRC_ANCHOR_TYPE
                    || hit == android.webkit.WebView.HitTestResult.SRC_IMAGE_ANCHOR_TYPE);
            asking = mainFrame;
            webOverlayEvent(id, link ? WEB_LINK : WEB_NAVIGATE, 0, url);
            return true;
        }

        @Override
        public void onPageStarted(android.webkit.WebView view, String url,
                                  android.graphics.Bitmap icon) {
            asking = false;
            failed = false;
            webOverlayEvent(id, WEB_STARTED, 0, url);
        }

        @Override
        public void onPageFinished(android.webkit.WebView view, String url) {
            if (!asking && !failed) {
                webOverlayEvent(id, WEB_FINISHED, 0, url);
            }
        }

        @Override
        @SuppressWarnings("deprecation")
        public void onReceivedError(android.webkit.WebView view, int code, String description,
                                    String url) {
            // Since Android 6 this one is called for the main frame only, by
            // the default implementation of the newer callback.
            failed = true;
            webOverlayEvent(id, WEB_FAILED, code, url);
        }
    }

    // Open a URL in the system browser (or the app that owns the scheme,
    // e.g. a mailto: handler). Called from Rust via JNI (see
    // src/android_web_view.rs) when the emulated app opens a URL link
    // (UIApplication openURL: / OpenAL-style URL launching).
    public static int openExternalUrl(final String url) {
        android.app.Activity act = mSingleton;
        if (act == null || url == null || url.isEmpty()) {
            return -1;
        }
        try {
            android.content.Intent i = new android.content.Intent(
                    android.content.Intent.ACTION_VIEW);
            i.setData(android.net.Uri.parse(url));
            // For content:// URIs from our DocumentsProvider the receiving
            // file manager needs read/write permission granted explicitly.
            if (url != null && url.startsWith("content://")) {
                i.addFlags(android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION
                        | android.content.Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
                // Try to give a MIME type so the system can find a handler.
                // DocumentsProvider directories use vnd.android.document/directory.
                // Using setDataAndType instead of setData alone helps the
                // chooser on some OEMs.
                try {
                    i.setDataAndType(android.net.Uri.parse(url), "vnd.android.document/directory");
                    i.addFlags(android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION
                            | android.content.Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
                } catch (Throwable ignore) {
                    i.setData(android.net.Uri.parse(url));
                }
            }
            i.addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK);
            act.startActivity(i);
        } catch (Throwable t) {
            Log.e(TAG, "openExternalUrl failed for " + url, t);
            return -1;
        }
        return 0;
    }

    // Open a content:// URI from our DocumentsProvider in the system file
    // manager. This is used for the "File manager" button on Android.
    // Unlike openExternalUrl it always grants URI permissions and uses a
    // chooser so the user can pick a file manager if there are multiple.
    public static int openContentUri(final String uriStr) {
        android.app.Activity act = mSingleton;
        if (act == null || uriStr == null || uriStr.isEmpty()) {
            return -1;
        }
        // ACTION_VIEW with a directory MIME type is not consistently handled
        // by Android file managers (many devices have no matching activity).
        // Use the Storage Access Framework's tree picker instead; it is backed
        // by DocumentsProvider and works even when no third-party file manager
        // is installed. EXTRA_INITIAL_URI asks Android 8+ to start in the
        // touchHLE apps directory.
        try {
            final android.net.Uri uri = android.net.Uri.parse(uriStr);
            final android.content.Intent intent = new android.content.Intent(
                    android.content.Intent.ACTION_OPEN_DOCUMENT_TREE);
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) {
                intent.putExtra(android.provider.DocumentsContract.EXTRA_INITIAL_URI, uri);
            }
            // ACTION_OPEN_DOCUMENT_TREE is an activity-for-result contract.
            // Start it on the UI thread and use startActivityForResult rather
            // than a fire-and-forget startActivity; some Android versions do
            // not present the picker reliably without the result contract.
            act.runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    try {
                        act.startActivityForResult(intent, REQUEST_OPEN_APPS_FOLDER);
                    } catch (Throwable t) {
                        Log.e(TAG, "Couldn't launch apps folder picker for " + uri, t);
                    }
                }
            });
            return 0;
        } catch (Throwable t) {
            Log.e(TAG, "openContentUri tree picker setup failed for " + uriStr, t);
            return -1;
        }
    }

    // Launch the Android system package installer for a downloaded update APK
    // (located inside getExternalFilesDir(null)). Called from Rust via JNI
    // when the built-in iOS 6 Software Update screen finishes downloading.
    public static int installApk(final String apkPath) {
        final android.app.Activity act = mSingleton;
        if (act == null || apkPath == null || apkPath.isEmpty()) {
            return -1;
        }
        final File apkFile = new File(apkPath);
        if (!apkFile.exists() || !apkFile.isFile() || apkFile.length() <= 0) {
            Log.e(TAG, "installApk: missing or empty APK at " + apkPath);
            return -1;
        }
        act.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                try {
                    if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O
                            && !act.getPackageManager().canRequestPackageInstalls()) {
                        pendingInstallApkFile = apkFile;
                        Intent permIntent = new Intent(
                                android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                                Uri.parse("package:" + act.getPackageName()));
                        act.startActivityForResult(permIntent, REQUEST_INSTALL_UNKNOWN_APPS);
                        return;
                    }
                    launchApkInstaller(act, apkFile);
                } catch (Throwable t) {
                    Log.e(TAG, "installApk failed for " + apkPath, t);
                }
            }
        });
        return 0;
    }

    private static void launchApkInstaller(android.app.Activity act, File apkFile) {
        try {
            File baseDir = act.getExternalFilesDir(null);
            Uri uri;
            if (baseDir != null && apkFile.getCanonicalPath().startsWith(baseDir.getCanonicalPath())) {
                String rel = apkFile.getCanonicalPath().substring(baseDir.getCanonicalPath().length());
                while (rel.startsWith("/")) {
                    rel = rel.substring(1);
                }
                String docId = "root/" + rel;
                uri = android.provider.DocumentsContract.buildDocumentUri(
                        act.getPackageName() + ".provider", docId);
            } else {
                uri = Uri.fromFile(apkFile);
            }
            Intent intent = new Intent(Intent.ACTION_VIEW);
            intent.setDataAndType(uri, "application/vnd.android.package-archive");
            intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION
                    | Intent.FLAG_ACTIVITY_NEW_TASK);
            act.startActivity(intent);
        } catch (Throwable t) {
            Log.e(TAG, "launchApkInstaller failed for " + apkFile, t);
        }
    }

    // Create a new overlay WebView loading `url` (may be empty to create it
    // blank). x/y/w/h are in window pixels; w or h <= 0 means "match the
    // window" on that axis. Returns the overlay id (always > 0).
    public static int showWebOverlay(final String url, final int x, final int y,
                                     final int w, final int h) {
        final int id = nextWebOverlayId++;
        mSingleton.runOnUiThread(new Runnable() {
            public void run() {
                createWebOverlay(id, url, x, y, w, h);
            }
        });
        return id;
    }

    // A page with places where the app is shown, and gets the touches.
    private static final class OverlayView extends android.webkit.WebView {
        // Left, top, right and bottom of each place in the window.
        private int[] holes = new int[0];

        OverlayView(android.content.Context context) {
            super(context);
        }

        void setHoles(int[] holes) {
            this.holes = holes;
            invalidate();
        }

        @Override
        public void draw(android.graphics.Canvas canvas) {
            int saved = canvas.save();
            float left = getTranslationX() - getScrollX();
            float top = getTranslationY() - getScrollY();
            for (int i = 0; i + 3 < holes.length; i += 4) {
                android.graphics.RectF hole = new android.graphics.RectF(holes[i] - left,
                        holes[i + 1] - top, holes[i + 2] - left, holes[i + 3] - top);
                if (android.os.Build.VERSION.SDK_INT >= 26) {
                    canvas.clipOutRect(hole);
                } else {
                    canvas.clipRect(hole, android.graphics.Region.Op.DIFFERENCE);
                }
            }
            super.draw(canvas);
            canvas.restoreToCount(saved);
        }

        @Override
        public boolean dispatchTouchEvent(android.view.MotionEvent event) {
            if (event.getActionMasked() == android.view.MotionEvent.ACTION_DOWN) {
                float x = event.getX() + getTranslationX();
                float y = event.getY() + getTranslationY();
                for (int i = 0; i + 3 < holes.length; i += 4) {
                    if (x >= holes[i] && y >= holes[i + 1]
                            && x < holes[i + 2] && y < holes[i + 3]) {
                        // The view behind this one gets the touch.
                        return false;
                    }
                }
            }
            return super.dispatchTouchEvent(event);
        }
    }

    public static void setWebOverlayHoles(final int id, String list) {
        String[] parts = list.isEmpty() ? new String[0] : list.split(",");
        final int[] holes = new int[parts.length];
        for (int i = 0; i < parts.length; i++) {
            holes[i] = Integer.parseInt(parts[i]);
        }
        withWebOverlay(id, new Runnable() {
            public void run() {
                ((OverlayView) webOverlays.get(id)).setHoles(holes);
            }
        });
    }

    private static void createWebOverlay(int id, String url, int x, int y, int w, int h) {
        android.app.Activity act = mSingleton;
        if (act == null) return;
        try {
            android.webkit.WebView wv = new OverlayView(act);
            android.webkit.WebSettings ws = wv.getSettings();
            ws.setJavaScriptEnabled(true);
            ws.setDomStorageEnabled(true);
            ws.setLoadWithOverviewMode(true);
            ws.setUseWideViewPort(true);
            ws.setBuiltInZoomControls(true);
            ws.setDisplayZoomControls(false);
            ws.setSupportZoom(true);
            ws.setMediaPlaybackRequiresUserGesture(false);
            wv.setWebChromeClient(new android.webkit.WebChromeClient());
            if (webUserAgent != null) {
                ws.setUserAgentString(webUserAgent);
            }
            wv.setWebViewClient(new OverlayClient(id));
            wv.setFocusable(true);
            wv.setFocusableInTouchMode(true);
            // Transparent background so the emulated app shows through before
            // the page paints.
            wv.setBackgroundColor(android.graphics.Color.TRANSPARENT);

            android.view.ViewGroup content =
                    (android.view.ViewGroup) act.findViewById(android.R.id.content);
            int width = w > 0 ? w : android.view.ViewGroup.LayoutParams.MATCH_PARENT;
            int height = h > 0 ? h : android.view.ViewGroup.LayoutParams.MATCH_PARENT;
            android.widget.FrameLayout.LayoutParams lp =
                    new android.widget.FrameLayout.LayoutParams(width, height);
            content.addView(wv, lp);
            wv.setTranslationX(x);
            wv.setTranslationY(y);
            content.bringChildToFront(wv);

            if (url != null && !url.isEmpty()) {
                wv.loadUrl(url);
            }
            webOverlays.put(id, wv);
        } catch (Throwable t) {
            Log.e(TAG, "createWebOverlay failed", t);
        }
    }

    // Navigate an existing overlay to a new URL.
    public static void navigateWebOverlay(final int id, final String url) {
        withWebOverlay(id, new Runnable() {
            public void run() {
                webOverlays.get(id).loadUrl(url);
            }
        });
    }

    // Send a form of the app. Every character of the body is one byte.
    public static void postWebOverlay(final int id, final String url, final String body) {
        withWebOverlay(id, new Runnable() {
            public void run() {
                webOverlays.get(id).postUrl(url,
                        body.getBytes(java.nio.charset.StandardCharsets.ISO_8859_1));
            }
        });
    }

    // Go to a page that the app has agreed to (see OverlayClient).
    public static void continueWebOverlay(final int id, final String url) {
        withWebOverlay(id, new Runnable() {
            public void run() {
                android.webkit.WebView wv = webOverlays.get(id);
                java.util.HashMap<String, String> headers =
                        new java.util.HashMap<String, String>();
                String from = wv.getUrl();
                // Like a browser, don't tell an unencrypted site.
                if (from != null && from.startsWith("http")
                        && (from.startsWith("http:") || url.startsWith("https:"))) {
                    headers.put("Referer", from);
                }
                wv.loadUrl(url, headers);
            }
        });
    }

    // Load raw data (e.g. loadHTMLString:) into an existing overlay.
    public static void loadDataWebOverlay(final int id, final String data,
                                          final String mime, final String base) {
        withWebOverlay(id, new Runnable() {
            public void run() {
                webOverlays.get(id).loadDataWithBaseURL(base, data,
                        mime != null ? mime : "text/html", "utf-8", null);
            }
        });
    }

    // Move/resize an existing overlay (window pixels).
    public static void setWebOverlayBounds(final int id, final int x, final int y,
                                           final int w, final int h) {
        withWebOverlay(id, new Runnable() {
            public void run() {
                android.webkit.WebView wv = webOverlays.get(id);
                if (w == 0 && h == 0) {
                    wv.setVisibility(android.view.View.INVISIBLE);
                    return;
                }
                wv.setVisibility(android.view.View.VISIBLE);
                android.view.ViewGroup.LayoutParams lp0 = wv.getLayoutParams();
                int width = w > 0 ? w : lp0.width;
                int height = h > 0 ? h : lp0.height;
                android.widget.FrameLayout.LayoutParams lp;
                if (lp0 instanceof android.widget.FrameLayout.LayoutParams) {
                    lp = (android.widget.FrameLayout.LayoutParams) lp0;
                    lp.width = width;
                    lp.height = height;
                } else {
                    lp = new android.widget.FrameLayout.LayoutParams(width, height);
                    wv.setLayoutParams(lp);
                }
                wv.setTranslationX(x);
                wv.setTranslationY(y);
                wv.requestLayout();
            }
        });
    }

    // Remove and destroy an overlay.
    public static void hideWebOverlay(final int id) {
        android.app.Activity act = mSingleton;
        if (act == null) return;
        act.runOnUiThread(new Runnable() {
            public void run() {
                android.webkit.WebView wv = webOverlays.remove(id);
                if (wv == null) return;
                try {
                    android.view.ViewGroup parent = (android.view.ViewGroup) wv.getParent();
                    if (parent != null) parent.removeView(wv);
                    wv.stopLoading();
                    wv.destroy();
                    // Keys go to the game again.
                    if (webOverlays.isEmpty() && mSurface != null) {
                        mSurface.requestFocus();
                    }
                } catch (Throwable t) {
                    Log.e(TAG, "hideWebOverlay failed", t);
                }
            }
        });
    }

    public static void goBackWebOverlay(final int id) {
        withWebOverlay(id, new Runnable() {
            public void run() {
                if (webOverlays.get(id).canGoBack()) webOverlays.get(id).goBack();
            }
        });
    }

    public static void goForwardWebOverlay(final int id) {
        withWebOverlay(id, new Runnable() {
            public void run() {
                if (webOverlays.get(id).canGoForward()) webOverlays.get(id).goForward();
            }
        });
    }

    public static boolean canGoBackWebOverlay(final int id) {
        return withWebOverlayResult(id, new java.util.concurrent.Callable<Boolean>() {
            public Boolean call() {
                return webOverlays.get(id).canGoBack();
            }
        }, Boolean.FALSE);
    }

    public static boolean canGoForwardWebOverlay(final int id) {
        return withWebOverlayResult(id, new java.util.concurrent.Callable<Boolean>() {
            public Boolean call() {
                return webOverlays.get(id).canGoForward();
            }
        }, Boolean.FALSE);
    }

    // Evaluate JavaScript synchronously (called from the SDL thread; blocks
    // the caller for up to ~5s until the UI thread produces the result).
    public static String evalJsWebOverlay(final int id, final String script) {
        android.app.Activity act = mSingleton;
        // The result arrives on the UI thread, so that thread can't wait.
        if (act == null
                || android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
            return "";
        }
        final java.util.concurrent.CountDownLatch latch =
                new java.util.concurrent.CountDownLatch(1);
        final String[] result = new String[]{""};
        act.runOnUiThread(new Runnable() {
            public void run() {
                android.webkit.WebView wv = webOverlays.get(id);
                if (wv == null) {
                    latch.countDown();
                    return;
                }
                wv.evaluateJavascript(script, new android.webkit.ValueCallback<String>() {
                    public void onReceiveValue(String value) {
                        result[0] = value != null ? value : "";
                        latch.countDown();
                    }
                });
            }
        });
        try {
            if (!latch.await(5, java.util.concurrent.TimeUnit.SECONDS)) {
                return "";
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        return result[0];
    }

    public static void stopLoadingWebOverlay(final int id) {
        withWebOverlay(id, new Runnable() {
            public void run() {
                webOverlays.get(id).stopLoading();
            }
        });
    }

    private static void withWebOverlay(final int id, final Runnable r) {
        android.app.Activity act = mSingleton;
        if (act == null) return;
        act.runOnUiThread(new Runnable() {
            public void run() {
                if (webOverlays.containsKey(id)) r.run();
            }
        });
    }

    // Run a Callable that touches a WebView on the UI thread and block the
    // SDL thread until the result is available (or timeout).
    @SuppressWarnings("unchecked")
    private static <T> T withWebOverlayResult(final int id,
                                              final java.util.concurrent.Callable<T> c,
                                              T fallback) {
        final java.util.concurrent.CountDownLatch latch =
                new java.util.concurrent.CountDownLatch(1);
        final Object[] out = new Object[1];
        final Throwable[] err = new Throwable[1];
        Runnable body = new Runnable() {
            public void run() {
                try {
                    if (webOverlays.containsKey(id)) out[0] = c.call();
                } catch (Throwable t) {
                    err[0] = t;
                } finally {
                    latch.countDown();
                }
            }
        };
        android.app.Activity act = mSingleton;
        if (act == null) return fallback;
        if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
            body.run();
        } else {
            act.runOnUiThread(body);
        }
        try {
            latch.await(5, java.util.concurrent.TimeUnit.SECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        if (err[0] != null) {
            Log.e(TAG, "webOverlay call failed", err[0]);
            return fallback;
        }
        if (out[0] == null) return fallback;
        return (T) out[0];
    }

    @Override
    protected String[] getLibraries() {
        return new String[]{
            "SDL2",
            "touchHLE"
        };
    }

    private static native void setSystemUiLanguage(int code);

    // The bytes of the chosen picture, or null.
    private static native void photoChosen(byte[] bytes);

    private static int systemLanguageCode() {
        try {
            Configuration config = Resources.getSystem().getConfiguration();
            Locale primary;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                LocaleList locales = config.getLocales();
                primary = locales.isEmpty() ? null : locales.get(0);
            } else {
                primary = config.locale;
            }
            String language = primary == null ? "" : primary.getLanguage();
            if (language.length() != 2) {
                return 0;
            }
            return (language.charAt(0) << 8) | language.charAt(1);
        } catch (RuntimeException error) {
            Log.w(TAG, "Couldn't read the Android system language", error);
            return 0;
        }
    }

    // The app that a shortcut starts, by its path in the apps directory.
    private static final String EXTRA_APP = "org.touchhle.android.APP";
    // Must match src/paths.rs.
    private static final String APPS_DIR = "HyperHLE_apps";

    // Any other app can send an intent to this activity, so only accept what
    // is in the apps directory.
    private static File appForIntent(android.app.Activity act, Intent intent) {
        String name = intent == null ? null : intent.getStringExtra(EXTRA_APP);
        File base = act.getExternalFilesDir(null);
        if (name == null || base == null) {
            return null;
        }
        try {
            File apps = new File(base, APPS_DIR).getCanonicalFile();
            File app = new File(apps, name).getCanonicalFile();
            boolean valid = app.getPath().startsWith(apps.getPath() + File.separator);
            return valid && app.exists() ? app : null;
        } catch (java.io.IOException e) {
            Log.w(TAG, "Couldn't find the app of a shortcut", e);
            return null;
        }
    }

    // These are the arguments of SDL_main() in src/lib.rs.
    @Override
    protected String[] getArguments() {
        setSystemUiLanguage(systemLanguageCode());
        File app = appForIntent(this, getIntent());
        if (app != null) {
            return new String[]{"--app-picker-settings", app.getPath()};
        }
        return super.getArguments();
    }

    private static native boolean isShowingAppPicker();

    private boolean isRunning(File app) {
        if (mBrokenLibraries || isShowingAppPicker()) {
            return false;
        }
        // Rust writes this whenever an app starts. See src/paths.rs.
        File lastApp = new File(getExternalFilesDir(null), "HyperHLE_last_app.txt");
        try (java.io.BufferedReader reader =
                     new java.io.BufferedReader(new java.io.FileReader(lastApp))) {
            String path = reader.readLine();
            return path != null && new File(path.trim()).getCanonicalFile().equals(app);
        } catch (java.io.IOException e) {
            return false;
        }
    }

    // A shortcut was used while the emulator was running already.
    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        File app = appForIntent(this, intent);
        if (app == null || isRunning(app)) {
            return;
        }
        // There is no way to replace a running app, so start over.
        Intent restart = Intent.makeRestartActivityTask(
                new android.content.ComponentName(this, MainActivity.class));
        restart.putExtra(EXTRA_APP, intent.getStringExtra(EXTRA_APP));
        startActivity(restart);
        Runtime.getRuntime().exit(0);
    }

    // Ask the launcher to add a shortcut to the app in the file appPath, with
    // the PNG file iconPath as its icon. Called from Rust via JNI. Returns 0 if
    // the launcher supports it.
    public static int addShortcut(String appPath, String name, String iconPath) {
        final android.app.Activity act = mSingleton;
        if (act == null || appPath == null || name == null || iconPath == null) {
            return -1;
        }
        try {
            File base = act.getExternalFilesDir(null);
            String apps = new File(base, APPS_DIR).getCanonicalPath() + File.separator;
            String app = new File(appPath).getCanonicalPath();
            android.graphics.Bitmap icon = android.graphics.BitmapFactory.decodeFile(iconPath);
            if (!app.startsWith(apps) || icon == null) {
                return -1;
            }
            app = app.substring(apps.length());
            Intent intent = new Intent(act, MainActivity.class);
            intent.setAction(Intent.ACTION_MAIN);
            intent.putExtra(EXTRA_APP, app);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                android.content.pm.ShortcutManager manager =
                        act.getSystemService(android.content.pm.ShortcutManager.class);
                if (manager == null || !manager.isRequestPinShortcutSupported()) {
                    return -1;
                }
                android.content.pm.ShortcutInfo info =
                        new android.content.pm.ShortcutInfo.Builder(act, "app:" + app)
                                .setShortLabel(name)
                                .setIcon(android.graphics.drawable.Icon.createWithBitmap(icon))
                                .setIntent(intent)
                                .build();
                return manager.requestPinShortcut(info, null) ? 0 : -1;
            }
            // Older launchers listen for a broadcast instead. They can't take
            // big icons.
            int size = act.getResources().getDimensionPixelSize(
                    android.R.dimen.app_icon_size);
            Intent install = new Intent("com.android.launcher.action.INSTALL_SHORTCUT");
            install.putExtra(Intent.EXTRA_SHORTCUT_INTENT, intent);
            install.putExtra(Intent.EXTRA_SHORTCUT_NAME, name);
            install.putExtra(Intent.EXTRA_SHORTCUT_ICON,
                    android.graphics.Bitmap.createScaledBitmap(icon, size, size, true));
            act.sendBroadcast(install);
            return 0;
        } catch (Throwable t) {
            Log.e(TAG, "addShortcut failed for " + appPath, t);
            return -1;
        }
    }

    @Override
    public void onConfigurationChanged(Configuration configuration) {
        super.onConfigurationChanged(configuration);
        if (!mBrokenLibraries) {
            setSystemUiLanguage(systemLanguageCode());
        }
    }

    @Override
    protected boolean onUnhandledMessage(int message, Object data) {
        if (message == MSG_ADD_IPA) {
            // The message arrives on SDL's native thread; the file picker
            // must be started from the UI thread.
            runOnUiThread(new Runnable() {
                public void run() {
                    openIpaPicker();
                }
            });
            return true;
        }
        if (message == MSG_CHOOSE_PHOTO) {
            runOnUiThread(new Runnable() {
                public void run() {
                    openPhotoPicker();
                }
            });
            return true;
        }
        // MSG_WEB_OVERLAY (0x8001) is reserved: native code notifies the
        // emulated app about page loads itself (via NSTimer), so there is
        // nothing to handle here yet.
        return super.onUnhandledMessage(message, data);
    }

    private void openIpaPicker() {
        Intent intent = new Intent(Intent.ACTION_GET_CONTENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType("*/*");
        intent.putExtra(Intent.EXTRA_MIME_TYPES, new String[]{
            "application/octet-stream", "application/zip",
            "application/x-zip-compressed"});
        try {
            startActivityForResult(
                Intent.createChooser(intent, "Add game (.ipa)"),
                REQUEST_ADD_IPA);
        } catch (Exception e) {
            Log.e(TAG, "Couldn't open file picker", e);
        }
    }

    private void openPhotoPicker() {
        // Android's own photo picker shows the pictures at once. It needs no
        // permission. Older versions only have the file browser, whose first
        // page can be empty although there are photos.
        // https://developer.android.com/training/data-storage/shared/photo-picker
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.TIRAMISU) {
            Intent photos = new Intent(android.provider.MediaStore.ACTION_PICK_IMAGES);
            photos.setType("image/*");
            try {
                startActivityForResult(photos, REQUEST_CHOOSE_PHOTO);
                return;
            } catch (Exception e) {
                Log.w(TAG, "No photo picker, using the file browser", e);
            }
        }
        // https://developer.android.com/guide/components/intents-common#GetFile
        Intent intent = new Intent(Intent.ACTION_GET_CONTENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType("image/*");
        try {
            startActivityForResult(intent, REQUEST_CHOOSE_PHOTO);
        } catch (Exception e) {
            Log.e(TAG, "Couldn't open photo picker", e);
        }
    }

    // Android opens more kinds of photos than HyperHLE, such as the HEIC files
    // that many phones make. This also makes them upright and not needlessly
    // large. Returns the original if Android can't open it.
    // https://developer.android.com/media/platform/supported-formats#image-formats
    private static byte[] convertPhoto(byte[] bytes) {
        try {
            BitmapFactory.Options options = new BitmapFactory.Options();
            options.inJustDecodeBounds = true;
            BitmapFactory.decodeByteArray(bytes, 0, bytes.length, options);
            int longest = Math.max(options.outWidth, options.outHeight);
            if (longest <= 0) {
                return bytes;
            }
            options.inJustDecodeBounds = false;
            options.inSampleSize = 1;
            while (longest / options.inSampleSize > 2 * PHOTO_SIDE) {
                options.inSampleSize *= 2;
            }
            Bitmap photo = BitmapFactory.decodeByteArray(bytes, 0, bytes.length, options);
            if (photo == null) {
                return bytes;
            }
            longest = Math.max(photo.getWidth(), photo.getHeight());
            Matrix matrix = turnOf(bytes);
            if (longest > PHOTO_SIDE) {
                float zoom = (float) PHOTO_SIDE / longest;
                matrix.postScale(zoom, zoom);
            }
            photo = Bitmap.createBitmap(
                    photo, 0, 0, photo.getWidth(), photo.getHeight(), matrix, true);
            java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
            // PNG keeps what is transparent.
            boolean isWritten = photo.hasAlpha()
                    ? photo.compress(Bitmap.CompressFormat.PNG, 100, out)
                    : photo.compress(Bitmap.CompressFormat.JPEG, 95, out);
            return isWritten ? out.toByteArray() : bytes;
        } catch (RuntimeException | OutOfMemoryError e) {
            Log.e(TAG, "Couldn't convert photo", e);
            return bytes;
        }
    }

    // Cameras don't turn the picture, but note how it was held.
    // https://developer.android.com/reference/android/media/ExifInterface#TAG_ORIENTATION
    private static Matrix turnOf(byte[] bytes) {
        Matrix matrix = new Matrix();
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) {
            return matrix;
        }
        int orientation = ExifInterface.ORIENTATION_NORMAL;
        try {
            orientation = new ExifInterface(new java.io.ByteArrayInputStream(bytes))
                    .getAttributeInt(ExifInterface.TAG_ORIENTATION, orientation);
        } catch (IOException e) {
            // Not all kinds of files have it.
        }
        switch (orientation) {
            case ExifInterface.ORIENTATION_FLIP_HORIZONTAL:
                matrix.setScale(-1, 1);
                break;
            case ExifInterface.ORIENTATION_ROTATE_180:
                matrix.setRotate(180);
                break;
            case ExifInterface.ORIENTATION_FLIP_VERTICAL:
                matrix.setScale(1, -1);
                break;
            case ExifInterface.ORIENTATION_TRANSPOSE:
                matrix.setRotate(90);
                matrix.postScale(-1, 1);
                break;
            case ExifInterface.ORIENTATION_ROTATE_90:
                matrix.setRotate(90);
                break;
            case ExifInterface.ORIENTATION_TRANSVERSE:
                matrix.setRotate(-90);
                matrix.postScale(-1, 1);
                break;
            case ExifInterface.ORIENTATION_ROTATE_270:
                matrix.setRotate(270);
                break;
            default:
                break;
        }
        return matrix;
    }

    private void readPhoto(final Uri uri) {
        // It may come from the network.
        new Thread(new Runnable() {
            public void run() {
                // Nothing in it means that it didn't work.
                byte[] bytes = new byte[0];
                try (InputStream in = getContentResolver().openInputStream(uri)) {
                    java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                    byte[] buffer = new byte[65536];
                    int read;
                    while (in != null && (read = in.read(buffer)) >= 0
                            && out.size() <= MAXIMUM_PHOTO) {
                        out.write(buffer, 0, read);
                    }
                    if (out.size() <= MAXIMUM_PHOTO) {
                        bytes = convertPhoto(out.toByteArray());
                    }
                } catch (IOException | RuntimeException e) {
                    Log.e(TAG, "Couldn't read photo", e);
                }
                photoChosen(bytes);
            }
        }).start();
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQUEST_INSTALL_UNKNOWN_APPS) {
            File pending = pendingInstallApkFile;
            pendingInstallApkFile = null;
            if (pending != null && pending.exists()
                    && (android.os.Build.VERSION.SDK_INT < android.os.Build.VERSION_CODES.O
                        || getPackageManager().canRequestPackageInstalls())) {
                launchApkInstaller(this, pending);
            }
            return;
        }
        if (requestCode == REQUEST_CHOOSE_PHOTO) {
            // Some galleries answer as if there were several photos.
            if (resultCode == Activity.RESULT_OK && data != null) {
                if (data.getData() != null) {
                    readPhoto(data.getData());
                } else if (data.getClipData() != null
                        && data.getClipData().getItemCount() > 0) {
                    readPhoto(data.getClipData().getItemAt(0).getUri());
                }
            }
            return;
        }
        if (requestCode != REQUEST_ADD_IPA || resultCode != Activity.RESULT_OK
                || data == null || data.getData() == null) {
            return;
        }
        Uri uri = data.getData();
        String name = displayName(uri);
        if (name == null || name.isEmpty()) {
            name = "game.ipa";
        }
        if (!name.toLowerCase().endsWith(".ipa")) {
            name += ".ipa";
        }
        copyIpa(uri, name);
    }

    private String displayName(Uri uri) {
        ContentResolver resolver = getContentResolver();
        Cursor cursor = null;
        try {
            cursor = resolver.query(uri, null, null, null, null);
            if (cursor != null && cursor.moveToFirst()) {
                int idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (idx >= 0 && !cursor.isNull(idx)) {
                    return cursor.getString(idx);
                }
            }
        } catch (Exception e) {
            Log.w(TAG, "Couldn't query display name", e);
        } finally {
            if (cursor != null) {
                cursor.close();
            }
        }
        String last = uri.getLastPathSegment();
        return last == null ? null : last.substring(last.lastIndexOf('/') + 1);
    }

    private void copyIpa(Uri uri, String name) {
        // HyperHLE lists apps from this directory (see APPS_DIR in paths.rs);
        // it matches SDL_AndroidGetExternalStoragePath() on Android.
        File appsDir = new File(getExternalFilesDir(null), "HyperHLE_apps");
        if (!appsDir.exists() && !appsDir.mkdirs()) {
            Log.e(TAG, "Couldn't create " + appsDir);
            return;
        }
        InputStream in = null;
        FileOutputStream out = null;
        try {
            in = getContentResolver().openInputStream(uri);
            if (in == null) {
                Log.e(TAG, "Couldn't open " + uri);
                return;
            }
            out = new FileOutputStream(new File(appsDir, name));
            byte[] buffer = new byte[65536];
            int read;
            while ((read = in.read(buffer)) >= 0) {
                out.write(buffer, 0, read);
            }
            out.flush();
            Log.i(TAG, "Added game to " + appsDir + ": " + name);
        } catch (IOException | SecurityException e) {
            Log.e(TAG, "Couldn't copy .ipa file: " + name, e);
        } finally {
            if (in != null) {
                try {
                    in.close();
                } catch (IOException e) {
                    // Nothing to do.
                }
            }
            if (out != null) {
                try {
                    out.close();
                } catch (IOException e) {
                    // Nothing to do.
                }
            }
        }
    }
}
