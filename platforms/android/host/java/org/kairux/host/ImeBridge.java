package org.kairux.host;

/** Puente JNI: Rust es la fuente de verdad. */
public final class ImeBridge {
    static {
        System.loadLibrary("kairux_android_host");
    }

    private long lastSession = Long.MIN_VALUE;
    private long lastGeneration = Long.MIN_VALUE;

    public static native boolean nativeIsTextEditorActive();
    public static native boolean nativeIsMultilineEditor();
    public static native int[] nativeGetSelectionUtf16();
    public static native String nativeGetTextBeforeCursor(int n, int flags);
    public static native String nativeGetTextAfterCursor(int n, int flags);
    public static native String nativeGetSelectedText(int flags);
    public static native boolean nativeCommitText(String text, int newCursorPosition);
    public static native boolean nativeSetComposingText(String text, int newCursorPosition);
    public static native boolean nativeSetComposingRegion(int start, int end);
    public static native boolean nativeFinishComposingText();
    public static native boolean nativeSetSelection(int start, int end);
    public static native boolean nativeDeleteSurroundingText(int beforeLength, int afterLength);
    public static native boolean nativeDeleteSurroundingTextInCodePoints(int beforeLength, int afterLength);
    public static native boolean nativeSendKeyEvent(int action, int keyCode);
    public static native boolean nativeBackPressed();
    public static native void nativeSetReducedMotion(boolean reduced);
    public static native void nativeSetAccessibility(boolean enabled, boolean touchExploration);
    /** Node to outline; zero for none. */
    public static native void nativeSetAccessibilityFocus(long id);
    public static native String nativeGetSemanticsSnapshot();
    public static native boolean nativePerformSemanticsAction(long id, int code, String text, float value);
    public static native boolean nativePerformEditorAction(int action);
    public static native void nativeCloseConnection();
    public static native void nativeReportSystemDark(boolean dark);
    public static native void nativeReportTextScale(float scale);
    public static native long[] nativeGetImeSession(); // [session, generation]

    public boolean isTextEditorActive() { return nativeIsTextEditorActive(); }
    public boolean isMultilineEditor() { return nativeIsMultilineEditor(); }
    public int[] getSelectionUtf16() {
        int[] r = nativeGetSelectionUtf16();
        if (r == null || r.length != 2) return new int[] { -1, -1 };
        return r;
    }
    public String getTextBeforeCursor(int n, int flags) { return nativeGetTextBeforeCursor(n, flags); }
    public String getTextAfterCursor(int n, int flags) { return nativeGetTextAfterCursor(n, flags); }
    public String getSelectedText(int flags) { return nativeGetSelectedText(flags); }
    public boolean commitText(String text, int newCursorPosition) { return nativeCommitText(text, newCursorPosition); }
    public boolean setComposingText(String text, int newCursorPosition) { return nativeSetComposingText(text, newCursorPosition); }
    public boolean setComposingRegion(int start, int end) { return nativeSetComposingRegion(start, end); }
    public boolean finishComposingText() { return nativeFinishComposingText(); }
    public boolean setSelection(int start, int end) { return nativeSetSelection(start, end); }
    public boolean deleteSurroundingText(int beforeLength, int afterLength) { return nativeDeleteSurroundingText(beforeLength, afterLength); }
    public boolean deleteSurroundingTextInCodePoints(int beforeLength, int afterLength) { return nativeDeleteSurroundingTextInCodePoints(beforeLength, afterLength); }
    public boolean sendKeyEvent(int action, int keyCode) { return nativeSendKeyEvent(action, keyCode); }
    public boolean backPressed() { return nativeBackPressed(); }
    public void setReducedMotion(boolean reduced) { nativeSetReducedMotion(reduced); }
    public boolean performEditorAction(int action) { return nativePerformEditorAction(action); }
    public void closeConnection() { nativeCloseConnection(); }
    public long[] getImeSession() {
        long[] r = nativeGetImeSession();
        if (r == null || r.length != 2) return new long[] {0,0};
        return r;
    }

    public boolean sessionChanged() {
        long[] s = getImeSession();
        boolean changed = (s[0] != lastSession || s[1] != lastGeneration);
        lastSession = s[0];
        lastGeneration = s[1];
        return changed;
    }
}
