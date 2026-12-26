package rs.glory.counter;

import android.view.View;
import android.view.accessibility.AccessibilityNodeInfo;
import java.nio.ByteBuffer;
import java.util.Arrays;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.atomic.AtomicInteger;

/** Run on a plain JVM with android.jar. No Android runtime or View is constructed. */
public final class AccessibilityHostTest {
    private static final int CLICK = AccessibilityNodeInfo.ACTION_CLICK;
    private static final int FOCUS = AccessibilityNodeInfo.ACTION_FOCUS;
    private static final long ROOT = 9000000000L;

    private static void check(boolean condition) {
        if (!condition) throw new AssertionError();
    }

    private static void node(ByteBuffer buf, long id, int flags, int actions, long... children) {
        buf.putLong(id).putShort((short) 0).putInt(flags).putInt(actions);
        buf.put(new byte[6]).putInt(children.length);
        for (long child : children) buf.putLong(child);
    }

    private static byte[] tree(boolean full) {
        ByteBuffer buf = ByteBuffer.allocate(256);
        buf.putInt(1).put((byte) (full ? 1 : 0)).putLong(full ? ROOT : 0).putLong(ROOT);
        buf.putInt(full ? 4 : 1).put(new byte[3]);
        if (full) {
            node(buf, ROOT, 0, 2, 1, 2, 3);
            node(buf, 1, 0, 1); // click only
            node(buf, 2, 1, 3); // hidden
            node(buf, 3, 2, 3); // disabled
        } else {
            // A missing reference must not keep the detached node 1 alive.
            node(buf, ROOT, 0, 2, 4, 2, 3);
        }
        return Arrays.copyOf(buf.array(), buf.position());
    }

    private static GloryAccessibilityHost host() {
        GloryAccessibilityHost host = new GloryAccessibilityHost();
        check(host.claim());
        check(host.applyUpdate(tree(true)));
        return host;
    }

    private static void action(GloryAccessibilityHost host, int kind, long target) {
        byte[] expected = ByteBuffer.allocate(13).putInt(1).put((byte) kind).putLong(target).array();
        check(Arrays.equals(host.pollEvent(), expected));
    }

    private static void lifecycle(GloryAccessibilityHost host, int kind) {
        check(Arrays.equals(host.pollEvent(), new byte[] { (byte) kind }));
    }

    private static void validateTargets() {
        GloryAccessibilityHost host = host();
        check(!host.enqueueAction(1, FOCUS));
        check(!host.enqueueAction(View.NO_ID, CLICK));
        check(!host.enqueueAction(1, AccessibilityNodeInfo.ACTION_LONG_CLICK));
        for (int id : new int[] { 2, 3, 99 }) {
            check(!host.enqueueAction(id, CLICK));
            check(!host.enqueueAction(id, FOCUS));
        }
        check(host.enqueueAction(View.NO_ID, FOCUS));
        action(host, 2, ROOT);
        check(host.applyUpdate(tree(false)));
        check(!host.enqueueAction(1, CLICK));
        check(host.pollEvent() == null);
    }

    private static void focusTargets() {
        GloryAccessibilityHost host = host();
        int input = AccessibilityNodeInfo.FOCUS_INPUT;
        int accessibility = AccessibilityNodeInfo.FOCUS_ACCESSIBILITY;
        check(host.focusedVirtualViewId(input) == View.NO_ID); // 64-bit root
        check(host.focusedVirtualViewId(accessibility) == null);
        check(host.requestAccessibilityFocus(1) == View.NO_ID);
        check(host.requestAccessibilityFocus(1) == null);
        check(host.requestAccessibilityFocus(2) == null); // hidden
        check(host.focusedVirtualViewId(accessibility) == 1);

        // Hide the focused child without detaching it.
        ByteBuffer buf = ByteBuffer.allocate(128);
        buf.putInt(1).put((byte) 0).putLong(0).putLong(1).putInt(1).put(new byte[3]);
        node(buf, 1, 1, 1);
        check(host.applyUpdate(Arrays.copyOf(buf.array(), buf.position())));
        check(host.focusedVirtualViewId(accessibility) == null);
        check(host.focusedVirtualViewId(input) == null);
        check(host.requestAccessibilityFocus(3) == View.NO_ID); // disabled but visible
        check(host.focusedVirtualViewId(accessibility) == 3);
        check(host.pollEvent() == null);
        host.close();
        check(host.focusedVirtualViewId(accessibility) == null);
        check(host.requestAccessibilityFocus(3) == null);
    }

    private static void saturation() {
        GloryAccessibilityHost host = host();
        for (int i = 0; i < 32; i++) {
            check(host.enqueueAction(1, CLICK));
            check(host.enqueueAction(View.NO_ID, FOCUS));
        }
        check(!host.enqueueAction(1, CLICK));
        check(!host.enqueueAction(View.NO_ID, FOCUS));
        host.requestInitialTree();
        host.requestInitialTree();
        host.deactivate();
        for (int batch = 0; batch < 2; batch++) {
            for (int i = 0; i < 16; i++) {
                action(host, 1, 1);
                action(host, 2, ROOT);
            }
        }
        lifecycle(host, 2);
        check(!host.applyUpdate(tree(true)));
        check(!host.enqueueAction(1, CLICK));
        host.requestInitialTree();
        check(!host.enqueueAction(1, CLICK));
        lifecycle(host, 1);
        check(host.applyUpdate(tree(true)));
        check(host.enqueueAction(1, CLICK));
        action(host, 1, 1);
        check(host.pollEvent() == null);
    }

    private static void pendingStatePrecedesNewAction() {
        GloryAccessibilityHost host = host();
        for (int i = 0; i < 64; i++) check(host.enqueueAction(1, CLICK));
        host.requestInitialTree();
        action(host, 1, 1);
        check(!host.enqueueAction(View.NO_ID, FOCUS));
        action(host, 1, 1);
        check(host.enqueueAction(View.NO_ID, FOCUS));
        host.deactivate();
        for (int i = 0; i < 62; i++) action(host, 1, 1);
        lifecycle(host, 1);
        action(host, 2, ROOT);
        lifecycle(host, 2);
        check(host.pollEvent() == null);
    }

    private static void concurrentAdmission() throws InterruptedException {
        GloryAccessibilityHost host = host();
        CountDownLatch start = new CountDownLatch(1);
        AtomicInteger accepted = new AtomicInteger();
        Runnable submit = () -> {
            try {
                start.await();
            } catch (InterruptedException e) {
                throw new AssertionError(e);
            }
            for (int i = 0; i < 64; i++) {
                if (host.enqueueAction(1, CLICK)) accepted.incrementAndGet();
            }
        };
        Thread a = new Thread(submit);
        Thread b = new Thread(submit);
        a.start();
        b.start();
        start.countDown();
        a.join();
        b.join();
        check(accepted.get() == 64);
        for (int i = 0; i < 64; i++) action(host, 1, 1);
        check(host.pollEvent() == null);

        Thread racing = new Thread(submit);
        racing.start();
        host.requestInitialTree();
        host.close();
        racing.join();
        host.requestInitialTree();
        host.deactivate();
        check(!host.enqueueAction(1, CLICK));
        check(!host.applyUpdate(tree(true)));
        check(host.pollEvent() == null);
    }

    public static void main(String[] args) throws InterruptedException {
        validateTargets();
        focusTargets();
        saturation();
        pendingStatePrecedesNewAction();
        concurrentAdmission();
        System.out.println("Android accessibility queue checks passed");
    }
}
