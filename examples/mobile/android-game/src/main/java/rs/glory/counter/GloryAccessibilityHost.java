package rs.glory.counter;

import android.graphics.Rect;
import android.os.Bundle;
import android.view.View;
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
    }

    private final Object lock = new Object();
    private boolean claimed = false;
    private boolean closed = false;
    private boolean focused = false;
    private long rootId = 0;
    private long focusId = 0;
    private final Map<Long, NodeSnapshot> nodes = new HashMap<>();
    private final ArrayDeque<byte[]> events = new ArrayDeque<>();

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
            nodes.clear();
            events.clear();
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
        enqueue(new byte[] { 1 });
    }

    public void deactivate() {
        enqueue(new byte[] { 2 });
    }

    public byte[] pollEvent() {
        synchronized (lock) {
            if (closed) {
                return null;
            }
            return events.pollFirst();
        }
    }

    private void enqueue(byte[] packet) {
        synchronized (lock) {
            if (!closed && events.size() < MAX_EVENTS) {
                events.addLast(packet);
            }
        }
    }

    public void applyUpdate(byte[] packet) {
        if (packet == null || packet.length < 28) {
            return;
        }
        ByteBuffer buf = ByteBuffer.wrap(packet).order(ByteOrder.BIG_ENDIAN);
        int version = buf.getInt();
        if (version != PROTOCOL_VERSION) {
            return;
        }
        byte hasTree = buf.get();
        long nextRoot = buf.getLong();
        long nextFocus = buf.getLong();
        int count = buf.getInt();
        buf.position(buf.position() + 3);
        if (count < 0 || count > MAX_NODES) {
            return;
        }
        NodeSnapshot[] parsed = new NodeSnapshot[count];
        for (int i = 0; i < count; i++) {
            if (buf.remaining() < 18) return;
            long id = buf.getLong();
            int role = buf.getShort() & 0xffff;
            int flags = buf.getInt();
            int actions = buf.getInt();
            boolean hasBounds = (flags & FLAG_HAS_BOUNDS) != 0;
            double x0 = 0, y0 = 0, x1 = 0, y1 = 0;
            if (hasBounds) {
                if (buf.remaining() < 32) return;
                x0 = buf.getDouble();
                y0 = buf.getDouble();
                x1 = buf.getDouble();
                y1 = buf.getDouble();
                if (!Double.isFinite(x0) || !Double.isFinite(y0)
                        || !Double.isFinite(x1) || !Double.isFinite(y1)) {
                    return;
                }
            }
            double[] transform = null;
            if ((flags & FLAG_HAS_TRANSFORM) != 0) {
                if (buf.remaining() < 48) return;
                transform = new double[6];
                for (int t = 0; t < 6; t++) {
                    double v = buf.getDouble();
                    if (!Double.isFinite(v)) return;
                    transform[t] = v;
                }
            }
            String label = readString(buf);
            String value = readString(buf);
            String desc = readString(buf);
            if (label == null || value == null || desc == null || buf.remaining() < 4) return;
            int childCount = buf.getInt();
            if (childCount < 0 || childCount > 2048 || buf.remaining() < childCount * 8) return;
            long[] children = new long[childCount];
            for (int c = 0; c < childCount; c++) {
                children[c] = buf.getLong();
            }
            parsed[i] = new NodeSnapshot(id, role, flags, actions, hasBounds, x0, y0, x1, y1,
                    transform, label, value, desc, children);
        }
        if (buf.hasRemaining()) {
            return;
        }
        synchronized (lock) {
            if (closed) return;
            if (hasTree == 1) {
                nodes.clear();
                rootId = nextRoot;
            }
            focusId = nextFocus;
            for (NodeSnapshot node : parsed) {
                nodes.put(node.id, node);
            }
            pruneUnreachableLocked();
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
        if (reachable.size() < nodes.size()) {
            nodes.keySet().retainAll(reachable);
        }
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

    public AccessibilityNodeProvider createProvider(final View hostView) {
        return new AccessibilityNodeProvider() {
            @Override
            public AccessibilityNodeInfo createAccessibilityNodeInfo(int virtualViewId) {
                NodeSnapshot snap;
                double[] rootTransform;
                long currentRoot;
                long currentFocus;
                synchronized (lock) {
                    currentRoot = rootId;
                    long key = virtualViewId == View.NO_ID ? currentRoot : (long) virtualViewId;
                    snap = nodes.get(key);
                    NodeSnapshot root = nodes.get(currentRoot);
                    rootTransform = root != null ? root.transform : null;
                    currentFocus = focusId;
                }
                if (snap == null) {
                    return null;
                }
                AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(hostView, virtualViewId);
                info.setPackageName(hostView.getContext().getPackageName());
                info.setVisibleToUser((snap.flags & FLAG_HIDDEN) == 0);
                info.setEnabled((snap.flags & FLAG_DISABLED) == 0);
                info.setSelected((snap.flags & FLAG_SELECTED) != 0);
                info.setChecked((snap.flags & FLAG_TOGGLED_TRUE) != 0);
                info.setFocused(snap.id == currentFocus);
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
                    info.setBoundsInParent(new Rect(
                            (int) Math.round(bx0),
                            (int) Math.round(by0),
                            (int) Math.round(bx1),
                            (int) Math.round(by1)));
                }
                if ((snap.actions & ACTION_CLICK) != 0) {
                    info.setClickable(true);
                    info.addAction(AccessibilityNodeInfo.ACTION_CLICK);
                }
                if ((snap.actions & ACTION_FOCUS) != 0) {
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
            public boolean performAction(int virtualViewId, int action, Bundle arguments) {
                long target = virtualViewId == View.NO_ID ? rootId : (long) virtualViewId;
                if (action == AccessibilityNodeInfo.ACTION_CLICK) {
                    enqueue(encodeAction((byte) 1, target));
                    return true;
                }
                if (action == AccessibilityNodeInfo.ACTION_FOCUS) {
                    enqueue(encodeAction((byte) 2, target));
                    return true;
                }
                return false;
            }
        };
    }
}
