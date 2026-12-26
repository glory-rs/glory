package rs.glory.counter;

import android.graphics.Rect;
import android.os.Bundle;
import android.view.View;
import android.view.ViewParent;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;

/**
 * Protocol-v1 Android TalkBack AccessibilityNodeProvider host matching
 * `glory_apace::AndroidAccessibilityHost`. Holds no strong Activity references;
 * inbound TalkBack actions are queued as bounded v1 packets for Rust to drain
 * on the UI loop.
 */
public final class GloryAccessibilityHost {
    private static final int PROTOCOL_VERSION = 1;
    private static final int MAX_NODES = 4096;
    private static final int MAX_EVENTS = 64;
    private static final int FLAG_HIDDEN = 1 << 0;
    private static final int FLAG_DISABLED = 1 << 1;
    private static final int FLAG_SELECTED = 1 << 2;
    private static final int FLAG_TOGGLED_TRUE = 1 << 5;
    private static final int FLAG_HAS_BOUNDS = 1 << 12;
    private static final int FLAG_HAS_TRANSFORM = 1 << 13;
    private static final int ACTION_CLICK = 1 << 0;
    private static final int ACTION_FOCUS = 1 << 1;

    private static final class NodeSnapshot {
        final long id;
        final int role;
        final int flags;
        final int actions;
        final boolean hasBounds;
        final double x0, y0, x1, y1;
        final double[] transform;
        final String label;
        final String value;
        final String description;
        final long[] children;

        NodeSnapshot(long id, int role, int flags, int actions, boolean hasBounds,
                     double x0, double y0, double x1, double y1, double[] transform,
                     String label, String value, String description, long[] children) {
            this.id = id;
            this.role = role;
            this.flags = flags;
            this.actions = actions;
            this.hasBounds = hasBounds;
            this.x0 = x0;
            this.y0 = y0;
            this.x1 = x1;
            this.y1 = y1;
            this.transform = transform;
            this.label = label;
            this.value = value;
            this.description = description;
            this.children = children;
        }

        boolean visible() {
            return (flags & FLAG_HIDDEN) == 0;
        }

        boolean allows(int action) {
            return (flags & (FLAG_HIDDEN | FLAG_DISABLED)) == 0 && (actions & action) != 0;
        }
    }

    private final Object lock = new Object();
    private boolean claimed = false;
    private boolean closed = false;
    private boolean focused = false;
    private boolean deactivated = false;
    private long rootId = 0;
    private long focusId = 0;
    private int accessibilityFocusId = View.NO_ID;
    private final Map<Long, NodeSnapshot> nodes = new HashMap<>();
    private final ArrayDeque<byte[]> events = new ArrayDeque<>();
    // One coalesced lifecycle state after the FIFO, even when all slots are
    // occupied. A later action must first move this state into the FIFO.
    private byte pendingLifecycle;

    public long protocolVersion() {
        return PROTOCOL_VERSION;
    }

    public boolean claim() {
        synchronized (lock) {
            if (claimed || closed) {
                return false;
            }
            claimed = true;
            return true;
        }
    }

    public void close() {
        synchronized (lock) {
            closed = true;
            accessibilityFocusId = View.NO_ID;
            nodes.clear();
            events.clear();
            pendingLifecycle = 0;
        }
    }

    public void setFocus(boolean focused) {
        synchronized (lock) {
            this.focused = focused;
        }
    }

    public void setBounds(double x0, double y0, double x1, double y1) {
        // Bounds are already encoded per-node in physical/safe-area coordinates.
    }

    public void requestInitialTree() {
        synchronized (lock) {
            if (closed) return;
            deactivated = false;
            pendingLifecycle = 1;
        }
    }

    public void deactivate() {
        synchronized (lock) {
            if (closed) return;
            deactivated = true;
            nodes.clear();
            accessibilityFocusId = View.NO_ID;
            pendingLifecycle = 2;
        }
    }

    public byte[] pollEvent() {
        synchronized (lock) {
            if (closed) return null;
            if (!events.isEmpty()) return events.removeFirst();
            if (pendingLifecycle == 0) return null;
            return takeLifecycleLocked();
        }
    }

    private byte[] takeLifecycleLocked() {
        byte state = pendingLifecycle;
        pendingLifecycle = 0;
        return new byte[] { state };
    }

    // Success acknowledges queue admission only. Rust validates the request
    // against the live tree again when it drains the packet.
    boolean enqueueAction(int virtualViewId, int action) {
        final byte kind;
        final int required;
        if (action == AccessibilityNodeInfo.ACTION_CLICK) {
            kind = 1;
            required = ACTION_CLICK;
        } else if (action == AccessibilityNodeInfo.ACTION_FOCUS) {
            kind = 2;
            required = ACTION_FOCUS;
        } else {
            return false;
        }
        synchronized (lock) {
            if (closed || deactivated) return false;
            long target = virtualViewId == View.NO_ID ? rootId : (long) virtualViewId;
            NodeSnapshot node = nodes.get(target);
            if (node == null || !node.allows(required)) return false;
            int needed = pendingLifecycle == 0 ? 1 : 2;
            if (events.size() + needed > MAX_EVENTS) return false;
            if (pendingLifecycle != 0) events.addLast(takeLifecycleLocked());
            events.addLast(encodeAction(kind, target));
            return true;
        }
    }

    public boolean applyUpdate(byte[] packet) {
        if (packet == null || packet.length < 28) {
            return false;
        }
        ByteBuffer buf = ByteBuffer.wrap(packet).order(ByteOrder.BIG_ENDIAN);
        int version = buf.getInt();
        if (version != PROTOCOL_VERSION) {
            return false;
        }
        byte hasTree = buf.get();
        long nextRoot = buf.getLong();
        long nextFocus = buf.getLong();
        int count = buf.getInt();
        buf.position(buf.position() + 3);
        if (count < 0 || count > MAX_NODES) {
            return false;
        }
        NodeSnapshot[] parsed = new NodeSnapshot[count];
        for (int i = 0; i < count; i++) {
            if (buf.remaining() < 18) return false;
            long id = buf.getLong();
            int role = buf.getShort() & 0xffff;
            int flags = buf.getInt();
            int actions = buf.getInt();
            boolean hasBounds = (flags & FLAG_HAS_BOUNDS) != 0;
            double x0 = 0, y0 = 0, x1 = 0, y1 = 0;
            if (hasBounds) {
                if (buf.remaining() < 32) return false;
                x0 = buf.getDouble();
                y0 = buf.getDouble();
                x1 = buf.getDouble();
                y1 = buf.getDouble();
                if (!Double.isFinite(x0) || !Double.isFinite(y0)
                        || !Double.isFinite(x1) || !Double.isFinite(y1)) {
                    return false;
                }
            }
            double[] transform = null;
            if ((flags & FLAG_HAS_TRANSFORM) != 0) {
                if (buf.remaining() < 48) return false;
                transform = new double[6];
                for (int t = 0; t < 6; t++) {
                    double v = buf.getDouble();
                    if (!Double.isFinite(v)) return false;
                    transform[t] = v;
                }
            }
            String label = readString(buf);
            String value = readString(buf);
            String desc = readString(buf);
            if (label == null || value == null || desc == null || buf.remaining() < 4) return false;
            int childCount = buf.getInt();
            if (childCount < 0 || childCount > 2048 || buf.remaining() < childCount * 8) return false;
            long[] children = new long[childCount];
            for (int c = 0; c < childCount; c++) {
                children[c] = buf.getLong();
            }
            parsed[i] = new NodeSnapshot(id, role, flags, actions, hasBounds, x0, y0, x1, y1,
                    transform, label, value, desc, children);
        }
        if (buf.hasRemaining()) {
            return false;
        }
        synchronized (lock) {
            if (closed || deactivated) return false;
            if (hasTree == 1) {
                nodes.clear();
                rootId = nextRoot;
            }
            focusId = nextFocus;
            for (NodeSnapshot node : parsed) {
                nodes.put(node.id, node);
            }
            pruneUnreachableLocked();
            NodeSnapshot target = nodes.get((long) accessibilityFocusId);
            if (target == null || !target.visible()) {
                accessibilityFocusId = View.NO_ID;
            }
            return true;
        }
    }

    private void pruneUnreachableLocked() {
        if (!nodes.containsKey(rootId)) {
            nodes.clear();
            return;
        }
        Set<Long> reachable = new HashSet<>();
        ArrayDeque<Long> stack = new ArrayDeque<>();
        stack.push(rootId);
        while (!stack.isEmpty()) {
            long current = stack.pop();
            if (!reachable.add(current)) {
                continue;
            }
            NodeSnapshot node = nodes.get(current);
            if (node == null) {
                continue;
            }
            for (long child : node.children) {
                if (!reachable.contains(child)) {
                    stack.push(child);
                }
            }
        }
        // Missing child references may make both sets the same size even
        // when a previously reachable action target has been removed.
        nodes.keySet().retainAll(reachable);
    }

    private static String readString(ByteBuffer buf) {
        if (buf.remaining() < 2) return null;
        int len = buf.getShort() & 0xffff;
        if (len > 16 * 1024 || buf.remaining() < len) return null;
        byte[] bytes = new byte[len];
        buf.get(bytes);
        return new String(bytes, StandardCharsets.UTF_8);
    }

    private static byte[] encodeAction(byte kind, long target) {
        ByteBuffer buf = ByteBuffer.allocate(13).order(ByteOrder.BIG_ENDIAN);
        buf.putInt(PROTOCOL_VERSION);
        buf.put(kind);
        buf.putLong(target);
        return buf.array();
    }

    // View.NO_ID identifies the host root. Only null means no focused node.
    Integer focusedVirtualViewId(int focus) {
        synchronized (lock) {
            if (focus == AccessibilityNodeInfo.FOCUS_ACCESSIBILITY) {
                return accessibilityFocusId == View.NO_ID ? null : accessibilityFocusId;
            }
            NodeSnapshot target = nodes.get(focusId);
            if (focus != AccessibilityNodeInfo.FOCUS_INPUT || target == null || !target.visible()) {
                return null;
            }
            if (focusId == rootId) return View.NO_ID;
            if (focusId < 0 || focusId > Integer.MAX_VALUE) return null;
            return (int) focusId;
        }
    }

    // Return the previous virtual ID on success, or null for a rejected request.
    // Visible disabled controls can still be inspected with TalkBack.
    Integer requestAccessibilityFocus(int virtualViewId) {
        synchronized (lock) {
            NodeSnapshot target = nodes.get((long) virtualViewId);
            if (closed || virtualViewId == View.NO_ID || accessibilityFocusId == virtualViewId
                    || target == null || !target.visible()) {
                return null;
            }
            int previous = accessibilityFocusId;
            accessibilityFocusId = virtualViewId;
            return previous;
        }
    }

    private static void sendAccessibilityEvent(View hostView, int virtualViewId, int eventType) {
        ViewParent parent = hostView.getParent();
        if (parent == null) {
            return;
        }
        AccessibilityEvent event = AccessibilityEvent.obtain(eventType);
        event.setPackageName(hostView.getContext().getPackageName());
        event.setClassName(hostView.getClass().getName());
        event.setSource(hostView, virtualViewId);
        parent.requestSendAccessibilityEvent(hostView, event);
    }

    public AccessibilityNodeProvider createProvider(final View hostView) {
        return new AccessibilityNodeProvider() {
            @Override
            public AccessibilityNodeInfo createAccessibilityNodeInfo(int virtualViewId) {
                NodeSnapshot snap;
                double[] rootTransform;
                long currentRoot;
                long currentFocus;
                int currentA11yFocus;
                synchronized (lock) {
                    currentRoot = rootId;
                    long key = virtualViewId == View.NO_ID ? currentRoot : (long) virtualViewId;
                    snap = nodes.get(key);
                    NodeSnapshot root = nodes.get(currentRoot);
                    rootTransform = root != null ? root.transform : null;
                    currentFocus = focusId;
                    currentA11yFocus = accessibilityFocusId;
                }
                if (snap == null) {
                    return null;
                }
                AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(hostView, virtualViewId);
                info.setPackageName(hostView.getContext().getPackageName());
                info.setVisibleToUser(snap.visible());
                info.setEnabled((snap.flags & FLAG_DISABLED) == 0);
                info.setSelected((snap.flags & FLAG_SELECTED) != 0);
                info.setChecked((snap.flags & FLAG_TOGGLED_TRUE) != 0);
                // Keep Rust input focus distinct from Android TalkBack accessibility focus.
                info.setFocused(snap.visible() && snap.id == currentFocus);
                boolean isA11yFocused = virtualViewId != View.NO_ID && virtualViewId == currentA11yFocus;
                info.setAccessibilityFocused(isA11yFocused);
                if (virtualViewId != View.NO_ID && snap.visible()) {
                    if (isA11yFocused) {
                        info.addAction(AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS);
                    } else {
                        info.addAction(AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS);
                    }
                }
                if (!snap.label.isEmpty()) {
                    info.setContentDescription(snap.label);
                }
                if (!snap.value.isEmpty()) {
                    info.setText(snap.value);
                }
                if (snap.hasBounds) {
                    double bx0 = snap.x0, by0 = snap.y0, bx1 = snap.x1, by1 = snap.y1;
                    if (snap.id != currentRoot && rootTransform != null) {
                        double[] c = rootTransform;
                        double p0x = c[0] * bx0 + c[2] * by0 + c[4];
                        double p0y = c[1] * bx0 + c[3] * by0 + c[5];
                        double p1x = c[0] * bx1 + c[2] * by0 + c[4];
                        double p1y = c[1] * bx1 + c[3] * by0 + c[5];
                        double p2x = c[0] * bx0 + c[2] * by1 + c[4];
                        double p2y = c[1] * bx0 + c[3] * by1 + c[5];
                        double p3x = c[0] * bx1 + c[2] * by1 + c[4];
                        double p3y = c[1] * bx1 + c[3] * by1 + c[5];
                        bx0 = Math.min(Math.min(p0x, p1x), Math.min(p2x, p3x));
                        by0 = Math.min(Math.min(p0y, p1y), Math.min(p2y, p3y));
                        bx1 = Math.max(Math.max(p0x, p1x), Math.max(p2x, p3x));
                        by1 = Math.max(Math.max(p0y, p1y), Math.max(p2y, p3y));
                    }
                    Rect bounds = new Rect(
                            (int) Math.round(bx0),
                            (int) Math.round(by0),
                            (int) Math.round(bx1),
                            (int) Math.round(by1));
                    info.setBoundsInParent(bounds);
                    int[] location = new int[2];
                    hostView.getLocationOnScreen(location);
                    Rect screenBounds = new Rect(bounds);
                    screenBounds.offset(location[0], location[1]);
                    info.setBoundsInScreen(screenBounds);
                }
                if (snap.allows(ACTION_CLICK)) {
                    info.setClickable(true);
                    info.addAction(AccessibilityNodeInfo.ACTION_CLICK);
                }
                if (snap.allows(ACTION_FOCUS)) {
                    info.setFocusable(true);
                    info.addAction(AccessibilityNodeInfo.ACTION_FOCUS);
                }
                for (long child : snap.children) {
                    if (child <= Integer.MAX_VALUE) {
                        info.addChild(hostView, (int) child);
                    }
                }
                return info;
            }

            @Override
            public AccessibilityNodeInfo findFocus(int focus) {
                Integer targetId = focusedVirtualViewId(focus);
                return targetId == null ? null : createAccessibilityNodeInfo(targetId);
            }

            @Override
            public boolean performAction(int virtualViewId, int action, Bundle arguments) {
                if (action == AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS) {
                    Integer previous = requestAccessibilityFocus(virtualViewId);
                    if (previous == null) return false;
                    if (previous != View.NO_ID) {
                        sendAccessibilityEvent(hostView, previous,
                                AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
                    }
                    sendAccessibilityEvent(hostView, virtualViewId,
                            AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUSED);
                    return true;
                }
                if (action == AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS) {
                    synchronized (lock) {
                        if (accessibilityFocusId != virtualViewId || virtualViewId == View.NO_ID) {
                            return false;
                        }
                        accessibilityFocusId = View.NO_ID;
                    }
                    sendAccessibilityEvent(hostView, virtualViewId,
                            AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
                    return true;
                }
                return enqueueAction(virtualViewId, action);
            }
        };
    }
}
