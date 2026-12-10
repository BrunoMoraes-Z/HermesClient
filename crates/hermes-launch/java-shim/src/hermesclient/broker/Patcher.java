package hermesclient.broker;

import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.lang.instrument.ClassFileTransformer;
import java.nio.charset.StandardCharsets;
import java.security.ProtectionDomain;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * Adds a prologue that calls {@link Hook} to the few methods that open links and folders.
 *
 * <p>The prologue is, for a method whose hook returns {@code R}:
 *
 * <pre>
 *  0: nop, nop               (keeps tableswitch/lookupswitch padding: 12 bytes in total)
 *  2: aload_N                (the argument the hook needs)
 *  3: invokestatic Hook.x
 *  6: dup
 *  7: ifnull/ifeq +4         (not handled: continue at 11)
 * 10: areturn/ireturn/return (handled: return the hook's result)
 * 11: pop                    (frame: same locals, one stack item of type R)
 * 12: original code
 * </pre>
 *
 * Branch offsets in the original code are relative and do not change; exception ranges
 * move by 12; the new frame goes first in the StackMapTable and, because it sits one byte
 * before the original code, the original first frame keeps its offset delta. Debug
 * attributes of the patched method (line and local variable tables) are dropped.
 *
 * <p>Java 8 hands CDS-archived classes to retransformation without their StackMapTable; the
 * result then has only the new frame. Boot classes are not verified by default, so it runs;
 * with {@code -XX:+BytecodeVerificationLocal} the JVM refuses it and the class stays unpatched.
 */
final class Patcher implements ClassFileTransformer {
    private static final int NOP = 0x00;
    private static final int ALOAD_0 = 0x2a;
    private static final int ALOAD_1 = 0x2b;
    private static final int INVOKESTATIC = 0xb8;
    private static final int DUP = 0x59;
    private static final int POP = 0x57;
    private static final int IFEQ = 0x99;
    private static final int IFNULL = 0xc6;
    private static final int IRETURN = 0xac;
    private static final int ARETURN = 0xb0;
    private static final int RETURN = 0xb1;
    private static final int PROLOGUE = 12;
    private static final int FRAME_AT = 11;
    private static final String HOOK = "hermesclient/broker/Hook";

    static final class Target {
        final String owner;
        final String name;
        final String desc;
        final int load;
        final String hook;
        final String hookDesc;
        /** Internal name of an object result, {@code null} for {@code boolean}. */
        final String result;
        final int ret;

        Target(String owner, String name, String desc, int load, String hook, String hookDesc, String result, int ret) {
            this.owner = owner;
            this.name = name;
            this.desc = desc;
            this.load = load;
            this.hook = hook;
            this.hookDesc = hookDesc;
            this.result = result;
            this.ret = ret;
        }
    }

    static final Target[] TARGETS = {
        new Target("java/lang/ProcessBuilder", "start", "()Ljava/lang/Process;", ALOAD_0,
                "start", "(Ljava/lang/ProcessBuilder;)Ljava/lang/Process;", "java/lang/Process", ARETURN),
        new Target("java/awt/Desktop", "browse", "(Ljava/net/URI;)V", ALOAD_1,
                "browse", "(Ljava/net/URI;)Z", null, RETURN),
        new Target("java/awt/Desktop", "open", "(Ljava/io/File;)V", ALOAD_1,
                "open", "(Ljava/io/File;)Z", null, RETURN),
        new Target("org/lwjgl/Sys", "openURL", "(Ljava/lang/String;)Z", ALOAD_0,
                "openUrl", "(Ljava/lang/String;)Z", null, IRETURN),
    };

    /** Whether {@code className} (binary name, dots) has methods to patch. */
    static boolean isTarget(String className) {
        String internal = className.replace('.', '/');
        for (Target t : TARGETS) {
            if (t.owner.equals(internal)) {
                return true;
            }
        }
        return false;
    }

    @Override
    public byte[] transform(ClassLoader loader, String className, Class<?> redefined, ProtectionDomain domain,
            byte[] bytes) {
        if (className == null || !isTarget(className)) {
            return null;
        }
        try {
            return patch(bytes, className);
        } catch (Throwable e) {
            Hook.warn("could not patch " + className + ": " + e);
            return null;
        }
    }

    /** The class with every matching method patched, or {@code null} when none matched. */
    static byte[] patch(byte[] b, String owner) throws IOException {
        Reader r = new Reader(b);
        if (r.u4(0) != 0xCAFEBABEL) {
            throw new IOException("not a class file");
        }
        int major = r.u2(6);
        int cpCount = r.u2(8);
        String[] utf8 = new String[cpCount];
        int p = 10;
        for (int i = 1; i < cpCount; i++) {
            int tag = b[p] & 0xff;
            switch (tag) {
                case 1:
                    int len = r.u2(p + 1);
                    utf8[i] = new String(b, p + 3, len, StandardCharsets.UTF_8);
                    p += 3 + len;
                    break;
                case 3: case 4:
                    p += 5;
                    break;
                case 5: case 6:
                    p += 9;
                    i++;
                    break;
                case 7: case 8: case 16: case 19: case 20:
                    p += 3;
                    break;
                case 9: case 10: case 11: case 12: case 17: case 18:
                    p += 5;
                    break;
                case 15:
                    p += 4;
                    break;
                default:
                    throw new IOException("constant pool tag " + tag);
            }
        }
        int cpEnd = p;
        p += 6;
        p += 2 + 2 * r.u2(p);
        p = skipMembers(r, p);

        Pool pool = new Pool(cpCount, utf8);
        int codeName = pool.find("Code");
        List<int[]> spans = new ArrayList<>();
        List<byte[]> codes = new ArrayList<>();
        int methods = r.u2(p);
        p += 2;
        for (int m = 0; m < methods; m++) {
            int access = r.u2(p);
            String name = utf8[r.u2(p + 2)];
            String desc = utf8[r.u2(p + 4)];
            int attrs = r.u2(p + 6);
            p += 8;
            Target target = null;
            for (Target t : TARGETS) {
                if (t.owner.equals(owner) && t.name.equals(name) && t.desc.equals(desc)) {
                    target = t;
                }
            }
            for (int a = 0; a < attrs; a++) {
                int len = (int) r.u4(p + 2);
                if (target != null && codeName > 0 && r.u2(p) == codeName && (access & 0x0400) == 0) {
                    codes.add(rewriteCode(r, p, len, target, major, pool));
                    spans.add(new int[] {p, p + 6 + len});
                }
                p += 6 + len;
            }
        }
        if (codes.isEmpty()) {
            return null;
        }

        ByteArrayOutputStream bytes = new ByteArrayOutputStream(b.length + 256);
        DataOutputStream out = new DataOutputStream(bytes);
        out.write(b, 0, 8);
        out.writeShort(pool.count());
        out.write(b, 10, cpEnd - 10);
        out.write(pool.bytes());
        int from = cpEnd;
        for (int i = 0; i < codes.size(); i++) {
            int[] span = spans.get(i);
            out.write(b, from, span[0] - from);
            out.write(codes.get(i));
            from = span[1];
        }
        out.write(b, from, b.length - from);
        out.flush();
        return bytes.toByteArray();
    }

    private static int skipMembers(Reader r, int p) {
        int count = r.u2(p);
        p += 2;
        for (int i = 0; i < count; i++) {
            int attrs = r.u2(p + 6);
            p += 8;
            for (int a = 0; a < attrs; a++) {
                p += 6 + (int) r.u4(p + 2);
            }
        }
        return p;
    }

    /** The whole new Code attribute (name and length included). */
    private static byte[] rewriteCode(Reader r, int at, int len, Target t, int major, Pool pool) throws IOException {
        int end = at + 6 + len;
        int maxStack = r.u2(at + 6);
        int maxLocals = r.u2(at + 8);
        int codeLength = (int) r.u4(at + 10);
        int code = at + 14;
        if (codeLength + PROLOGUE > 65535) {
            throw new IOException("method too long");
        }
        int exc = code + codeLength;
        int excCount = r.u2(exc);
        int attrs = exc + 2 + 8 * excCount;
        int attrCount = r.u2(attrs);

        int method = pool.methodref(HOOK, t.hook, t.hookDesc);
        int resultClass = t.result == null ? 0 : pool.classRef(t.result);
        // The frame at the `pop`: same locals as on entry, the hook's result on the stack.
        ByteArrayOutputStream frame = new ByteArrayOutputStream();
        frame.write(64 + FRAME_AT);
        if (t.result == null) {
            frame.write(1);
        } else {
            frame.write(7);
            frame.write(resultClass >> 8);
            frame.write(resultClass);
        }

        ByteArrayOutputStream body = new ByteArrayOutputStream(len + 64);
        DataOutputStream out = new DataOutputStream(body);
        out.writeShort(Math.max(maxStack, 2));
        out.writeShort(maxLocals);
        out.writeInt(codeLength + PROLOGUE);
        out.write(NOP);
        out.write(NOP);
        out.write(t.load);
        out.write(INVOKESTATIC);
        out.writeShort(method);
        out.write(DUP);
        out.write(t.result == null ? IFEQ : IFNULL);
        out.writeShort(FRAME_AT - 7);
        out.write(t.ret);
        out.write(POP);
        out.write(r.b, code, codeLength);
        out.writeShort(excCount);
        for (int i = 0; i < excCount; i++) {
            int e = exc + 2 + 8 * i;
            out.writeShort(r.u2(e) + PROLOGUE);
            out.writeShort(r.u2(e + 2) + PROLOGUE);
            out.writeShort(r.u2(e + 4) + PROLOGUE);
            out.writeShort(r.u2(e + 6));
        }
        boolean frames = major >= 50;
        int stackMapName = frames ? pool.utf8("StackMapTable") : 0;
        byte[] stackMap = null;
        int p = attrs + 2;
        for (int a = 0; a < attrCount; a++) {
            int name = r.u2(p);
            int alen = (int) r.u4(p + 2);
            if (frames && name == stackMapName) {
                ByteArrayOutputStream map = new ByteArrayOutputStream(alen + 8);
                DataOutputStream m = new DataOutputStream(map);
                m.writeShort(r.u2(p + 6) + 1);
                m.write(frame.toByteArray());
                m.write(r.b, p + 8, alen - 2);
                stackMap = map.toByteArray();
            }
            p += 6 + alen;
        }
        if (p != end) {
            throw new IOException("malformed Code attribute");
        }
        if (frames && stackMap == null) {
            ByteArrayOutputStream map = new ByteArrayOutputStream();
            map.write(0);
            map.write(1);
            map.write(frame.toByteArray());
            stackMap = map.toByteArray();
        }
        if (stackMap == null) {
            out.writeShort(0);
        } else {
            out.writeShort(1);
            out.writeShort(stackMapName);
            out.writeInt(stackMap.length);
            out.write(stackMap);
        }
        out.flush();

        ByteArrayOutputStream whole = new ByteArrayOutputStream(body.size() + 6);
        DataOutputStream w = new DataOutputStream(whole);
        w.writeShort(r.u2(at));
        w.writeInt(body.size());
        w.write(body.toByteArray());
        w.flush();
        return whole.toByteArray();
    }

    private static final class Reader {
        final byte[] b;

        Reader(byte[] b) {
            this.b = b;
        }

        int u2(int p) {
            return ((b[p] & 0xff) << 8) | (b[p + 1] & 0xff);
        }

        long u4(int p) {
            return ((long) u2(p) << 16) | u2(p + 2);
        }
    }

    /** Constant pool entries appended to the class. */
    private static final class Pool {
        private final String[] existing;
        private final ByteArrayOutputStream added = new ByteArrayOutputStream();
        private final DataOutputStream out = new DataOutputStream(added);
        private final Map<String, Integer> keys = new HashMap<>();
        private int next;

        Pool(int count, String[] utf8) {
            this.existing = utf8;
            this.next = count;
        }

        int count() {
            return next;
        }

        byte[] bytes() throws IOException {
            out.flush();
            return added.toByteArray();
        }

        /** Index of an existing Utf8 entry, or 0. */
        int find(String s) {
            for (int i = 1; i < existing.length; i++) {
                if (s.equals(existing[i])) {
                    return i;
                }
            }
            return 0;
        }

        int utf8(String s) throws IOException {
            int found = find(s);
            if (found > 0) {
                return found;
            }
            Integer known = keys.get("U" + s);
            if (known != null) {
                return known;
            }
            byte[] data = s.getBytes(StandardCharsets.UTF_8);
            out.write(1);
            out.writeShort(data.length);
            out.write(data);
            return add("U" + s);
        }

        int classRef(String internalName) throws IOException {
            Integer known = keys.get("C" + internalName);
            if (known != null) {
                return known;
            }
            int name = utf8(internalName);
            out.write(7);
            out.writeShort(name);
            return add("C" + internalName);
        }

        int methodref(String owner, String name, String desc) throws IOException {
            int cls = classRef(owner);
            int n = utf8(name);
            int d = utf8(desc);
            out.write(12);
            out.writeShort(n);
            out.writeShort(d);
            int nat = add("N" + name + desc);
            out.write(10);
            out.writeShort(cls);
            out.writeShort(nat);
            return add("M" + owner + name + desc);
        }

        private int add(String key) throws IOException {
            if (next >= 0xffff) {
                throw new IOException("constant pool full");
            }
            int index = next++;
            keys.put(key, index);
            return index;
        }
    }
}
