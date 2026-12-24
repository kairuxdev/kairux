package org.kairux.host;

import android.app.NativeActivity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.os.Bundle;
import android.view.Choreographer;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.os.Handler;
import android.os.Looper;

/** NativeActivity con una View enfocada que actúa como cliente IME.
 *  La lógica de edición/render vive en Rust; esta capa solo reenvía. */
public class ImeActivity extends NativeActivity {
    private ImeEditorView editorView;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private boolean lastActive = false;
    private long lastSession = Long.MIN_VALUE;
    private long lastGeneration = Long.MIN_VALUE;
    private SemanticsBridge semantics;
    private boolean framePending;
    private static native void nativeFrame();
    private static native void nativePollLiveText();

    private final Choreographer.FrameCallback frameCallback = time -> {
        framePending = false;
        nativeFrame();
    };

    // Llamado por el host en el hilo de la actividad; el layout y el
    // rasterizado siguen ejecutándose en Rust.
    // Callable from any thread (Phase 07E worker wake):
    // Choreographer requires a Looper, so hop to the main
    // handler first; on the main thread this still posts
    // before the next vsync in practice.
    private void requestKairuxFrame() {
        handler.post(this::requestKairuxFrameOnMain);
    }

    private void requestKairuxFrameOnMain() {
        if (!framePending) {
            framePending = true;
            Choreographer.getInstance().postFrameCallback(frameCallback);
        }
    }

    // Called by the host while a finger explores the screen
    // (NativeActivity owns the input queue, so hover never
    // reaches the view hierarchy). Posted: Rust is still
    // inside its input callback here.
    private void kairuxExplore(float x, float y) {
        handler.post(() -> {
            if (semantics != null) semantics.explore(x, y);
        });
    }

    // Clipboard bridge (M10.2): invoked from Rust through JNI on
    // the host dispatch thread. ClipboardManager access hops to
    // the main thread when called from elsewhere, bounded by a
    // latch timeout; payloads are never logged. Returns null /
    // false on any failure (best-effort platform contract).
    public String kairuxClipboardGetText() {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            return clipboardGetTextOnMain();
        }
        final String[] result = new String[1];
        final java.util.concurrent.CountDownLatch latch =
            new java.util.concurrent.CountDownLatch(1);
        handler.post(() -> {
            try {
                result[0] = clipboardGetTextOnMain();
            } catch (Exception e) {
                result[0] = null;
            }
            latch.countDown();
        });
        try {
            if (!latch.await(2, java.util.concurrent.TimeUnit.SECONDS)) {
                return null;
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return null;
        }
        return result[0];
    }

    private String clipboardGetTextOnMain() {
        try {
            ClipboardManager cm =
                (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
            if (cm == null) {
                return null;
            }
            ClipData clip = cm.getPrimaryClip();
            if (clip == null || clip.getItemCount() == 0) {
                return null;
            }
            CharSequence text = clip.getItemAt(0).coerceToText(this);
            return text == null ? null : text.toString();
        } catch (Exception e) {
            return null;
        }
    }

    public boolean kairuxClipboardSetText(String text) {
        if (text == null) {
            return false;
        }
        if (Looper.myLooper() == Looper.getMainLooper()) {
            return clipboardSetTextOnMain(text);
        }
        final boolean[] result = new boolean[1];
        final java.util.concurrent.CountDownLatch latch =
            new java.util.concurrent.CountDownLatch(1);
        handler.post(() -> {
            try {
                result[0] = clipboardSetTextOnMain(text);
            } catch (Exception e) {
                result[0] = false;
            }
            latch.countDown();
        });
        try {
            if (!latch.await(2, java.util.concurrent.TimeUnit.SECONDS)) {
                return false;
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return false;
        }
        return result[0];
    }

    private boolean clipboardSetTextOnMain(String text) {
        try {
            ClipboardManager cm =
                (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
            if (cm == null) {
                return false;
            }
            cm.setPrimaryClip(ClipData.newPlainText("Kairux", text));
            return true;
        } catch (Exception e) {
            return false;
        }
    }

    private final Runnable poll = new Runnable() {
        @Override public void run() {
            try {
                if (editorView != null) {
                    nativePollLiveText();
                    boolean active = editorView.getBridge().isTextEditorActive();
                    long[] sg = editorView.getBridge().getImeSession();
                    boolean sessionChanged = (sg[0] != lastSession || sg[1] != lastGeneration);
                    if (active && (!lastActive || sessionChanged)) {
                        lastActive = true;
                        lastSession = sg[0];
                        lastGeneration = sg[1];
                        editorView.requestFocus();
                        android.view.inputmethod.InputMethodManager imm =
                            (android.view.inputmethod.InputMethodManager)
                                getSystemService(INPUT_METHOD_SERVICE);
                        if (imm != null) {
                            if (sessionChanged) imm.restartInput(editorView);
                            imm.showSoftInput(editorView, android.view.inputmethod.InputMethodManager.SHOW_IMPLICIT);
                        }
                    } else if (!active && lastActive) {
                        lastActive = false;
                        android.view.inputmethod.InputMethodManager imm =
                            (android.view.inputmethod.InputMethodManager)
                                getSystemService(INPUT_METHOD_SERVICE);
                        if (imm != null) imm.hideSoftInputFromWindow(editorView.getWindowToken(), 0);
                    }
                }
            } catch (Throwable ignored) {
            }
            if (semantics != null) semantics.poll();
            handler.postDelayed(this, 120);
        }
    };

    // M07.1 appearance: report night-mode state to Rust so
    // ThemeMode::System resolves. Called on create (after
    // super, when the native host state is installed) and on
    // every configuration change (manifest declares uiMode
    // and fontScale). The font scale travels the same way.
    private void reportSystemAppearance(android.content.res.Configuration config) {
        boolean dark = (config.uiMode & android.content.res.Configuration.UI_MODE_NIGHT_MASK)
            == android.content.res.Configuration.UI_MODE_NIGHT_YES;
        ImeBridge.nativeReportSystemDark(dark);
        ImeBridge.nativeReportTextScale(config.fontScale);
    }

    @Override
    public void onConfigurationChanged(android.content.res.Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        reportSystemAppearance(newConfig);
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        reportSystemAppearance(getResources().getConfiguration());
        editorView = new ImeEditorView(this);
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(1, 1);
        editorView.setLayoutParams(lp);
        editorView.setFocusable(true);
        editorView.setFocusableInTouchMode(true);
        editorView.setAlpha(0f);
        try {
            ViewGroup content = (ViewGroup) getWindow().getDecorView();
            content.addView(editorView);
        } catch (Throwable ignored) {
        }
        editorView.requestFocus();
        // Expose the Rust semantics tree as virtual
        // accessibility nodes on the decor view.
        android.view.View decor = getWindow().getDecorView();
        semantics = new SemanticsBridge(decor);
        decor.setAccessibilityDelegate(new android.view.View.AccessibilityDelegate() {
            @Override
            public android.view.accessibility.AccessibilityNodeProvider getAccessibilityNodeProvider(android.view.View host) {
                return semantics;
            }
        });
        decor.setImportantForAccessibility(android.view.View.IMPORTANT_FOR_ACCESSIBILITY_YES);
        editorView.setImportantForAccessibility(android.view.View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
        handler.post(poll);
    }

    // Phase 07D: system Back goes to Rust first (IME ->
    // overlays -> navigation). Only when nothing consumes
    // it does the default activity finish run. With the
    // soft keyboard visible the system delivers Back to
    // the IME instead, which hides it before reaching us.
    //
    // M06.4.1 note: the framework OnBackPressedCallback /
    // dispatcher classes are not present in the public SDK
    // stub jars (verified against API 34/35 android.jar; they
    // ship with AndroidX), so this legacy override remains the
    // single dispatch entry — exactly one nativeBackPressed
    // call per Back press, no double dispatch. Predictive-back
    // support stays disabled until an AndroidX dependency is
    // acceptable; functional Back behavior is unaffected.
    @Override
    public void onBackPressed() {
        boolean consumed = false;
        try {
            consumed = ImeBridge.nativeBackPressed();
        } catch (Throwable ignored) {
        }
        if (!consumed) {
            super.onBackPressed();
        }
    }

    @Override
    protected void onDestroy() {
        handler.removeCallbacks(poll);
        Choreographer.getInstance().removeFrameCallback(frameCallback);
        super.onDestroy();
    }

    // Phase 07G: report the system reduced-motion
    // preference (read-only: animator duration scale 0
    // means animations are disabled system-wide).
    @Override
    protected void onResume() {
        super.onResume();
        try {
            float scale = android.provider.Settings.Global.getFloat(
                    getContentResolver(),
                    android.provider.Settings.Global.ANIMATOR_DURATION_SCALE,
                    1.0f);
            ImeBridge.nativeSetReducedMotion(scale == 0.0f);
        } catch (Throwable ignored) {
        }
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus && editorView != null) {
            editorView.requestFocus();
        }
    }
}
