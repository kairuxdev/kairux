package org.kairux.host;

import android.graphics.Rect;
import android.os.Bundle;
import android.os.SystemClock;
import android.text.InputType;
import android.view.View;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeInfo.AccessibilityAction;
import android.view.accessibility.AccessibilityNodeProvider;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;

/**
 * Exposes the Rust semantics tree to Android accessibility services as
 * virtual nodes under one host view.
 *
 * Rust owns the tree, names and actions. This class keeps the platform
 * side: stable virtual ids, accessibility focus, explore-by-touch and the
 * events that tell services what changed between two snapshots.
 */
final class SemanticsBridge extends AccessibilityNodeProvider {
    // Mirrors kairux::SemanticsActions.
    private static final int CAN_ACTIVATE = 1;
    private static final int CAN_FOCUS = 1 << 1;
    private static final int CAN_TOGGLE = 1 << 2;
    private static final int CAN_SET_VALUE = 1 << 3;
    private static final int CAN_INCREMENT = 1 << 4;
    private static final int CAN_DECREMENT = 1 << 5;
    private static final int CAN_SCROLL_TO = 1 << 6;
    private static final int CAN_SCROLL_FORWARD = 1 << 7;
    private static final int CAN_SCROLL_BACKWARD = 1 << 8;

    // Mirrors encode_semantics in jni_bridge.rs.
    private static final int ENABLED = 1;
    private static final int VISIBLE = 1 << 1;
    private static final int FOCUSED = 1 << 2;
    private static final int HEADING = 1 << 3;
    private static final int SELECTED = 1 << 4;
    private static final int EXPANDABLE = 1 << 5;
    private static final int EXPANDED = 1 << 6;
    private static final int LIVE_POLITE = 1 << 7;
    private static final int LIVE_ASSERTIVE = 1 << 8;
    private static final int PANE = 1 << 9;

    // Action codes of nativePerformSemanticsAction.
    private static final int DO_ACTIVATE = 1;
    private static final int DO_FOCUS = 2;
    private static final int DO_TOGGLE = 3;
    private static final int DO_INCREMENT = 4;
    private static final int DO_DECREMENT = 5;
    private static final int DO_SET_TEXT = 6;
    private static final int DO_SET_NUMBER = 7;
    private static final int DO_SCROLL_TO = 8;
    private static final int DO_SCROLL_FORWARD = 9;
    private static final int DO_SCROLL_BACKWARD = 10;

    private static final int NONE = Integer.MIN_VALUE;
    /** One traversal asks for every node: reuse the snapshot meanwhile. */
    private static final long SNAPSHOT_MS = 50;

    private static final class Node {
        int id;
        int parent;
        String className;
        String label;
        String description;
        final Rect bounds = new Rect();
        int actions;
        int flags;
        int checked;
        String valueText;
        String valueNumber;
        float min;
        float max;
        int scrollX;
        int scrollY;
        int maxScrollX;
        int maxScrollY;
        long nativeId;
        final List<Integer> children = new ArrayList<>();

        boolean can(int action) { return (actions & action) != 0; }
        boolean is(int flag) { return (flags & flag) != 0; }
        boolean isEditText() { return "android.widget.EditText".equals(className); }
        boolean hasRange() { return max > min && !valueNumber.isEmpty(); }

        /** Worth stopping at while exploring by touch. */
        boolean speaks() {
            return !label.isEmpty() || !description.isEmpty() || !valueText.isEmpty()
                    || can(CAN_ACTIVATE | CAN_TOGGLE | CAN_SET_VALUE);
        }

        String spoken() { return label + '\n' + description; }
        String state() { return checked + "\n" + valueText + '\n' + valueNumber + '\n'
                + (flags & (ENABLED | SELECTED | EXPANDED)); }
    }

    private final View host;
    private final AccessibilityManager manager;
    private final Map<Long, Integer> virtualIds = new HashMap<>();
    private int nextVirtualId = 1;
    private Map<Integer, Node> nodes = new HashMap<>();
    private List<Integer> order = new ArrayList<>();
    private String snapshot = "";
    private long snapshotTime = -SNAPSHOT_MS;
    private int accessibilityFocus = NONE;
    private int hovered = NONE;

    SemanticsBridge(View host) {
        this.host = host;
        manager = host.getContext().getSystemService(AccessibilityManager.class);
        manager.addAccessibilityStateChangeListener(enabled -> reportState());
        manager.addTouchExplorationStateChangeListener(enabled -> reportState());
        reportState();
    }

    private void reportState() {
        if (!manager.isTouchExplorationEnabled()) focusOn(null);
        ImeBridge.nativeSetAccessibility(
                manager.isEnabled(), manager.isTouchExplorationEnabled());
    }

    /** Moves accessibility focus; Rust draws the outline Android cannot. */
    private void focusOn(Node n) {
        accessibilityFocus = n == null ? NONE : n.id;
        ImeBridge.nativeSetAccessibilityFocus(n == null ? 0 : n.nativeId);
    }

    // --- Snapshot -------------------------------------------------------

    /** Periodic check: announces whatever changed since the last one. */
    void poll() {
        if (manager.isEnabled()) refresh(true);
    }

    private void refresh(boolean force) {
        long now = SystemClock.uptimeMillis();
        if (!force && now - snapshotTime < SNAPSHOT_MS) return;
        snapshotTime = now;
        String next = ImeBridge.nativeGetSemanticsSnapshot();
        if (next == null || next.equals(snapshot)) return;
        snapshot = next;
        Map<Integer, Node> before = nodes;
        List<Integer> beforeOrder = order;
        parse(next);
        if (manager.isEnabled()) announceChanges(before, beforeOrder);
    }

    private void parse(String text) {
        Map<Integer, Node> parsed = new HashMap<>();
        List<Integer> parsedOrder = new ArrayList<>();
        Set<Long> present = new HashSet<>();
        for (String line : text.split("\n")) {
            String[] f = line.split("\t", -1);
            if (f.length != 20) continue;
            Node n = new Node();
            n.nativeId = Long.parseUnsignedLong(f[0]);
            long parent = Long.parseUnsignedLong(f[1]);
            present.add(n.nativeId);
            n.id = virtualId(n.nativeId);
            // Zero is reserved: the node hangs off the host view.
            n.parent = parent == 0 ? HOST_VIEW_ID : virtualId(parent);
            n.className = f[2];
            n.label = f[3];
            n.description = f[4];
            n.bounds.set(Integer.parseInt(f[5]), Integer.parseInt(f[6]),
                    Integer.parseInt(f[7]), Integer.parseInt(f[8]));
            n.actions = Integer.parseInt(f[9]);
            n.flags = Integer.parseInt(f[10]);
            n.checked = Integer.parseInt(f[11]);
            n.valueText = f[12];
            n.valueNumber = f[13];
            n.min = Float.parseFloat(f[14]);
            n.max = Float.parseFloat(f[15]);
            n.scrollX = Integer.parseInt(f[16]);
            n.scrollY = Integer.parseInt(f[17]);
            n.maxScrollX = Integer.parseInt(f[18]);
            n.maxScrollY = Integer.parseInt(f[19]);
            parsed.put(n.id, n);
            parsedOrder.add(n.id);
        }
        for (int id : parsedOrder) {
            Node parent = parsed.get(parsed.get(id).parent);
            if (parent != null) parent.children.add(id);
        }
        nodes = parsed;
        order = parsedOrder;
        // Long virtual lists would otherwise grow the map forever.
        // Retired ids are never handed out again.
        if (virtualIds.size() > 4096) virtualIds.keySet().retainAll(present);
    }

    private int virtualId(long nativeId) {
        return virtualIds.computeIfAbsent(nativeId, key -> nextVirtualId++);
    }

    // --- Events ---------------------------------------------------------

    private void announceChanges(Map<Integer, Node> before, List<Integer> beforeOrder) {
        boolean moved = !order.equals(beforeOrder);
        for (int id : order) {
            Node now = nodes.get(id);
            Node old = before.get(id);
            boolean live = now.is(LIVE_POLITE | LIVE_ASSERTIVE);
            if (old == null) {
                if (now.is(PANE)) {
                    contentChanged(now, AccessibilityEvent.CONTENT_CHANGE_TYPE_PANE_APPEARED);
                } else if (live) {
                    contentChanged(now, AccessibilityEvent.CONTENT_CHANGE_TYPE_TEXT);
                }
            } else {
                moved |= now.parent != old.parent || !now.bounds.equals(old.bounds);
                if (!now.spoken().equals(old.spoken())) {
                    contentChanged(now, AccessibilityEvent.CONTENT_CHANGE_TYPE_TEXT);
                }
                if (now.isEditText() && !now.valueText.equals(old.valueText)) {
                    textChanged(now, old.valueText);
                } else if (!now.state().equals(old.state())) {
                    contentChanged(now,
                            AccessibilityEvent.CONTENT_CHANGE_TYPE_STATE_DESCRIPTION);
                }
                if (now.scrollX != old.scrollX || now.scrollY != old.scrollY) {
                    scrolled(now, old);
                }
            }
            if (now.is(FOCUSED) && (old == null || !old.is(FOCUSED))) {
                send(event(AccessibilityEvent.TYPE_VIEW_FOCUSED, now));
            }
        }
        if (accessibilityFocus != NONE && !nodes.containsKey(accessibilityFocus)) {
            focusOn(null);
        }
        if (hovered != NONE && !nodes.containsKey(hovered)) hovered = NONE;
        if (moved) {
            AccessibilityEvent event =
                    new AccessibilityEvent(AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED);
            event.setContentChangeTypes(AccessibilityEvent.CONTENT_CHANGE_TYPE_SUBTREE);
            event.setPackageName(host.getContext().getPackageName());
            event.setSource(host);
            send(event);
        }
    }

    private void contentChanged(Node n, int types) {
        AccessibilityEvent event = event(AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED, n);
        event.setContentChangeTypes(types);
        send(event);
    }

    private void textChanged(Node n, String old) {
        String now = n.valueText;
        int start = 0;
        int limit = Math.min(old.length(), now.length());
        while (start < limit && old.charAt(start) == now.charAt(start)) start++;
        int end = 0;
        while (end < limit - start
                && old.charAt(old.length() - 1 - end) == now.charAt(now.length() - 1 - end)) {
            end++;
        }
        AccessibilityEvent event = event(AccessibilityEvent.TYPE_VIEW_TEXT_CHANGED, n);
        event.getText().clear();
        event.getText().add(now);
        event.setBeforeText(old);
        event.setFromIndex(start);
        event.setRemovedCount(old.length() - start - end);
        event.setAddedCount(now.length() - start - end);
        send(event);
    }

    private void scrolled(Node now, Node old) {
        AccessibilityEvent event = event(AccessibilityEvent.TYPE_VIEW_SCROLLED, now);
        event.setScrollable(true);
        event.setScrollX(now.scrollX);
        event.setScrollY(now.scrollY);
        event.setMaxScrollX(now.maxScrollX);
        event.setMaxScrollY(now.maxScrollY);
        event.setScrollDeltaX(now.scrollX - old.scrollX);
        event.setScrollDeltaY(now.scrollY - old.scrollY);
        send(event);
    }

    private AccessibilityEvent event(int type, Node n) {
        AccessibilityEvent event = new AccessibilityEvent(type);
        event.setPackageName(host.getContext().getPackageName());
        event.setClassName(n.className);
        event.setEnabled(n.is(ENABLED));
        if (n.checked >= 0) event.setChecked(n.checked == 1);
        if (!n.label.isEmpty()) event.getText().add(n.label);
        event.setSource(host, n.id);
        return event;
    }

    private void send(AccessibilityEvent event) {
        if (manager.isEnabled() && host.getParent() != null) {
            host.getParent().requestSendAccessibilityEvent(host, event);
        }
    }

    // --- Explore by touch -----------------------------------------------

    /** Finger position in window pixels; negative when it left. */
    void explore(float x, float y) {
        refresh(false);
        int target = NONE;
        if (x >= 0 && y >= 0) {
            // Later nodes paint on top of, or inside, earlier ones.
            for (int i = order.size() - 1; i >= 0 && target == NONE; i--) {
                Node n = nodes.get(order.get(i));
                if (n.is(VISIBLE) && n.speaks() && n.bounds.contains((int) x, (int) y)) {
                    target = n.id;
                }
            }
        }
        if (target == hovered) return;
        Node left = nodes.get(hovered);
        hovered = target;
        Node entered = nodes.get(target);
        if (entered != null) send(event(AccessibilityEvent.TYPE_VIEW_HOVER_ENTER, entered));
        if (left != null) send(event(AccessibilityEvent.TYPE_VIEW_HOVER_EXIT, left));
    }

    // --- Nodes ----------------------------------------------------------

    @Override
    public AccessibilityNodeInfo createAccessibilityNodeInfo(int virtualViewId) {
        refresh(false);
        if (virtualViewId == HOST_VIEW_ID) return hostInfo();
        Node n = nodes.get(virtualViewId);
        return n == null ? null : nodeInfo(n);
    }

    private AccessibilityNodeInfo hostInfo() {
        AccessibilityNodeInfo info = new AccessibilityNodeInfo(host);
        info.setPackageName(host.getContext().getPackageName());
        info.setClassName("android.widget.FrameLayout");
        Rect bounds = new Rect(0, 0, host.getWidth(), host.getHeight());
        info.setBoundsInParent(bounds);
        info.setBoundsInScreen(onScreen(bounds));
        info.setVisibleToUser(true);
        info.setEnabled(true);
        for (int id : order) {
            if (!nodes.containsKey(nodes.get(id).parent)) info.addChild(host, id);
        }
        return info;
    }

    private Rect onScreen(Rect window) {
        int[] origin = new int[2];
        host.getLocationOnScreen(origin);
        Rect screen = new Rect(window);
        screen.offset(origin[0], origin[1]);
        return screen;
    }

    private AccessibilityNodeInfo nodeInfo(Node n) {
        AccessibilityNodeInfo info = new AccessibilityNodeInfo(host, n.id);
        info.setPackageName(host.getContext().getPackageName());
        info.setClassName(n.className);
        Node parent = nodes.get(n.parent);
        Rect inParent = new Rect(n.bounds);
        if (parent == null) {
            info.setParent(host);
        } else {
            info.setParent(host, parent.id);
            inParent.offset(-parent.bounds.left, -parent.bounds.top);
        }
        for (int child : n.children) info.addChild(host, child);
        info.setBoundsInParent(inParent);
        info.setBoundsInScreen(onScreen(n.bounds));
        info.setVisibleToUser(n.is(VISIBLE));
        info.setEnabled(n.is(ENABLED));
        info.setSelected(n.is(SELECTED));
        info.setHeading(n.is(HEADING));
        if (n.is(PANE)) info.setPaneTitle(n.label);
        if (n.is(LIVE_ASSERTIVE)) {
            info.setLiveRegion(View.ACCESSIBILITY_LIVE_REGION_ASSERTIVE);
        } else if (n.is(LIVE_POLITE)) {
            info.setLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        }
        describe(info, n);
        if (n.checked >= 0) {
            info.setCheckable(true);
            info.setChecked(n.checked == 1);
        }
        if (n.hasRange()) {
            info.setRangeInfo(new AccessibilityNodeInfo.RangeInfo(
                    AccessibilityNodeInfo.RangeInfo.RANGE_TYPE_FLOAT,
                    n.min, n.max, Float.parseFloat(n.valueNumber)));
        }
        if (n.id == accessibilityFocus) {
            info.setAccessibilityFocused(true);
            info.addAction(AccessibilityAction.ACTION_CLEAR_ACCESSIBILITY_FOCUS);
        } else {
            info.addAction(AccessibilityAction.ACTION_ACCESSIBILITY_FOCUS);
        }
        if (n.can(CAN_SCROLL_TO)) info.addAction(AccessibilityAction.ACTION_SHOW_ON_SCREEN);
        info.setFocusable(n.can(CAN_FOCUS));
        info.setFocused(n.is(FOCUSED));
        if (n.is(ENABLED)) {
            addControlActions(info, n);
        } else if (n.checked >= 0 || "android.widget.Button".equals(n.className)) {
            // Like native views: a disabled control stays clickable
            // without the action, so services still stop on it.
            info.setClickable(true);
        }
        return info;
    }

    private static void describe(AccessibilityNodeInfo info, Node n) {
        String name = n.label.isEmpty() || n.description.isEmpty()
                ? n.label + n.description
                : n.label + ", " + n.description;
        if (n.isEditText()) {
            boolean empty = n.valueText.isEmpty();
            info.setEditable(n.can(CAN_SET_VALUE));
            info.setInputType(InputType.TYPE_CLASS_TEXT);
            info.setHintText(name);
            info.setShowingHintText(empty);
            info.setText(empty ? name : n.valueText);
            return;
        }
        if (!n.label.isEmpty()) info.setText(n.label);
        if (!n.description.isEmpty()) info.setContentDescription(name);
        if (!n.valueText.isEmpty()) info.setStateDescription(n.valueText);
    }

    private static void addControlActions(AccessibilityNodeInfo info, Node n) {
        if (n.can(CAN_ACTIVATE | CAN_TOGGLE) || (n.isEditText() && n.can(CAN_FOCUS))) {
            info.setClickable(true);
            info.addAction(AccessibilityAction.ACTION_CLICK);
        }
        if (n.can(CAN_FOCUS)) info.addAction(AccessibilityAction.ACTION_FOCUS);
        if (n.is(EXPANDABLE) && n.can(CAN_ACTIVATE)) {
            info.addAction(n.is(EXPANDED)
                    ? AccessibilityAction.ACTION_COLLAPSE
                    : AccessibilityAction.ACTION_EXPAND);
        }
        if (n.can(CAN_SET_VALUE)) {
            info.addAction(n.isEditText()
                    ? AccessibilityAction.ACTION_SET_TEXT
                    : AccessibilityAction.ACTION_SET_PROGRESS);
        }
        // Services adjust range controls through the scroll actions.
        if (n.can(CAN_SCROLL_FORWARD | CAN_SCROLL_BACKWARD)) info.setScrollable(true);
        if (n.can(CAN_SCROLL_FORWARD | CAN_INCREMENT)) {
            info.addAction(AccessibilityAction.ACTION_SCROLL_FORWARD);
        }
        if (n.can(CAN_SCROLL_BACKWARD | CAN_DECREMENT)) {
            info.addAction(AccessibilityAction.ACTION_SCROLL_BACKWARD);
        }
    }

    @Override
    public List<AccessibilityNodeInfo> findAccessibilityNodeInfosByText(
            String text, int virtualViewId) {
        refresh(false);
        List<AccessibilityNodeInfo> found = new ArrayList<>();
        String needle = text == null ? "" : text.toLowerCase();
        if (needle.isEmpty()) return found;
        for (int id : order) {
            Node n = nodes.get(id);
            boolean matches = (n.spoken() + '\n' + n.valueText).toLowerCase().contains(needle);
            if (matches && isInside(n, virtualViewId)) found.add(nodeInfo(n));
        }
        return found;
    }

    private boolean isInside(Node n, int ancestor) {
        if (ancestor == HOST_VIEW_ID) return true;
        for (Node at = n; at != null; at = nodes.get(at.parent)) {
            if (at.id == ancestor) return true;
        }
        return false;
    }

    @Override
    public AccessibilityNodeInfo findFocus(int focus) {
        refresh(false);
        if (focus == AccessibilityNodeInfo.FOCUS_ACCESSIBILITY) {
            Node n = nodes.get(accessibilityFocus);
            return n == null ? null : nodeInfo(n);
        }
        for (int id : order) {
            if (nodes.get(id).is(FOCUSED)) return nodeInfo(nodes.get(id));
        }
        return null;
    }

    // --- Actions --------------------------------------------------------

    @Override
    public boolean performAction(int virtualViewId, int action, Bundle arguments) {
        refresh(false);
        Node n = nodes.get(virtualViewId);
        if (n == null) return false;
        if (action == AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS) {
            return takeAccessibilityFocus(n);
        }
        if (action == AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS) {
            if (n.id != accessibilityFocus) return false;
            focusOn(null);
            send(event(AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED, n));
            return true;
        }
        boolean done = performControlAction(n, action, arguments);
        if (done) {
            if (action == AccessibilityNodeInfo.ACTION_CLICK) {
                send(event(AccessibilityEvent.TYPE_VIEW_CLICKED, n));
            }
            refresh(true);
        }
        return done;
    }

    private boolean takeAccessibilityFocus(Node n) {
        if (n.id == accessibilityFocus) return false;
        Node previous = nodes.get(accessibilityFocus);
        focusOn(n);
        if (previous != null) {
            send(event(AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED, previous));
        }
        if (n.can(CAN_SCROLL_TO)) perform(n, DO_SCROLL_TO, null, 0f);
        send(event(AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUSED, n));
        refresh(true);
        return true;
    }

    private boolean performControlAction(Node n, int action, Bundle arguments) {
        if (action == AccessibilityNodeInfo.ACTION_CLICK
                || action == AccessibilityNodeInfo.ACTION_EXPAND
                || action == AccessibilityNodeInfo.ACTION_COLLAPSE) {
            if (n.can(CAN_ACTIVATE)) return perform(n, DO_ACTIVATE, null, 0f);
            if (n.can(CAN_TOGGLE)) return perform(n, DO_TOGGLE, null, 0f);
            return perform(n, DO_FOCUS, null, 0f);
        }
        if (action == AccessibilityNodeInfo.ACTION_FOCUS) return perform(n, DO_FOCUS, null, 0f);
        if (action == AccessibilityAction.ACTION_SHOW_ON_SCREEN.getId()) {
            return perform(n, DO_SCROLL_TO, null, 0f);
        }
        if (action == AccessibilityNodeInfo.ACTION_SCROLL_FORWARD) {
            return perform(n, n.can(CAN_INCREMENT) ? DO_INCREMENT : DO_SCROLL_FORWARD, null, 0f);
        }
        if (action == AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD) {
            return perform(n, n.can(CAN_DECREMENT) ? DO_DECREMENT : DO_SCROLL_BACKWARD, null, 0f);
        }
        if (action == AccessibilityNodeInfo.ACTION_SET_TEXT) {
            CharSequence text = arguments == null ? null : arguments.getCharSequence(
                    AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE);
            return perform(n, DO_SET_TEXT, Objects.toString(text, ""), 0f);
        }
        String progress = AccessibilityNodeInfo.ACTION_ARGUMENT_PROGRESS_VALUE;
        if (action == AccessibilityAction.ACTION_SET_PROGRESS.getId()
                && arguments != null && arguments.containsKey(progress)) {
            return perform(n, DO_SET_NUMBER, null, arguments.getFloat(progress));
        }
        return false;
    }

    private static boolean perform(Node n, int code, String text, float value) {
        return ImeBridge.nativePerformSemanticsAction(n.nativeId, code, text, value);
    }
}
