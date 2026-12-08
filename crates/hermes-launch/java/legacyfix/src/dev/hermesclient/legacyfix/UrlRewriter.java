package dev.hermesclient.legacyfix;

import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.lang.instrument.ClassFileTransformer;
import java.nio.charset.StandardCharsets;
import java.security.ProtectionDomain;

/**
 * Rewrites the string constants that start with a dead legacy service URL to the
 * {@code hermeslegacy:} scheme. Only {@code CONSTANT_Utf8} entries of the constant pool change; the
 * rest of the class file is copied byte for byte (nothing in a class file holds absolute offsets
 * into the constant pool, so entries may change length).
 */
public final class UrlRewriter implements ClassFileTransformer {
    /** {prefix, replacement}. The replacement keeps whatever followed the prefix. */
    static final String[][] REWRITES = {
        {"http://s3.amazonaws.com/MinecraftSkins/", "hermeslegacy://skin/"},
        {"http://skins.minecraft.net/MinecraftSkins/", "hermeslegacy://skin/"},
        {"http://www.minecraft.net/skin/", "hermeslegacy://skin/"},
        {"http://s3.amazonaws.com/MinecraftCloaks/", "hermeslegacy://cape/"},
        {"http://skins.minecraft.net/MinecraftCloaks/", "hermeslegacy://cape/"},
        {"http://www.minecraft.net/cloak/get.jsp?user=", "hermeslegacy://cape/"},
        {"http://s3.amazonaws.com/MinecraftResources/", "hermeslegacy://resources/"},
        {"http://session.minecraft.net/game/joinserver.jsp", "hermeslegacy://join/joinserver.jsp"},
        {"http://www.minecraft.net/game/joinserver.jsp", "hermeslegacy://join/joinserver.jsp"},
        {"http://snoop.minecraft.net/", "hermeslegacy://dead/snoop/"},
        {"http://assets.minecraft.net/", "hermeslegacy://dead/assets/"},
    };

    private static final byte[][] NEEDLES = {
        "amazonaws.com/Minecraft".getBytes(StandardCharsets.US_ASCII),
        "minecraft.net/".getBytes(StandardCharsets.US_ASCII),
    };

    @Override
    public byte[] transform(ClassLoader loader, String name, Class<?> redefined, ProtectionDomain domain, byte[] bytes) {
        if (bytes == null || (name != null && (name.startsWith("java/") || name.startsWith("sun/")
                || name.startsWith("jdk/") || name.startsWith("dev/hermesclient/")))) {
            return null;
        }
        if (!mentionsLegacyHost(bytes)) {
            return null;
        }
        try {
            byte[] out = rewrite(bytes, name);
            return out;
        } catch (RuntimeException | IOException e) {
            Log.info("could not inspect class " + name + ": " + e);
            return null;
        }
    }

    static boolean mentionsLegacyHost(byte[] b) {
        for (byte[] needle : NEEDLES) {
            outer:
            for (int i = 0; i + needle.length <= b.length; i++) {
                for (int j = 0; j < needle.length; j++) {
                    if (b[i + j] != needle[j]) {
                        continue outer;
                    }
                }
                return true;
            }
        }
        return false;
    }

    /** The replacement for one constant, or {@code null} to keep it. */
    static String replacement(String value) {
        for (String[] r : REWRITES) {
            if (value.startsWith(r[0])) {
                String target = r[1];
                if (!Options.skins && (target.startsWith("hermeslegacy://skin/") || target.startsWith("hermeslegacy://cape/"))) {
                    target = "hermeslegacy://dead/" + target.substring("hermeslegacy://".length());
                }
                return target + value.substring(r[0].length());
            }
        }
        return null;
    }

    /** Returns the rewritten class, or {@code null} when nothing changed. */
    static byte[] rewrite(byte[] b, String className) throws IOException {
        if (b.length < 10 || u4(b, 0) != 0xCAFEBABEL) {
            return null;
        }
        int count = u2(b, 8);
        int pos = 10;
        ByteArrayOutputStream pool = new ByteArrayOutputStream(b.length + 64);
        DataOutputStream out = new DataOutputStream(pool);
        boolean changed = false;
        for (int i = 1; i < count; i++) {
            int tag = b[pos] & 0xFF;
            int start = pos;
            switch (tag) {
                case 1: {
                    int len = u2(b, pos + 1);
                    int end = pos + 3 + len;
                    if (end > b.length) {
                        throw new IOException("truncated constant pool");
                    }
                    String value = len > 0 && len < 512 ? ascii(b, pos + 3, len) : null;
                    String repl = value == null ? null : replacement(value);
                    if (repl != null) {
                        byte[] enc = repl.getBytes(StandardCharsets.US_ASCII);
                        out.writeByte(1);
                        out.writeShort(enc.length);
                        out.write(enc);
                        changed = true;
                        Log.info("redirected " + value + " -> " + repl + " in " + className);
                    } else {
                        out.write(b, start, end - start);
                    }
                    pos = end;
                    continue;
                }
                case 3: case 4: pos += 5; break;
                case 5: case 6: pos += 9; i++; break;
                case 7: case 8: case 16: case 19: case 20: pos += 3; break;
                case 9: case 10: case 11: case 12: case 17: case 18: pos += 5; break;
                case 15: pos += 4; break;
                default: throw new IOException("unknown constant tag " + tag);
            }
            if (pos > b.length) {
                throw new IOException("truncated constant pool");
            }
            out.write(b, start, pos - start);
        }
        if (!changed) {
            return null;
        }
        out.flush();
        byte[] cp = pool.toByteArray();
        byte[] result = new byte[10 + cp.length + (b.length - pos)];
        System.arraycopy(b, 0, result, 0, 10);
        System.arraycopy(cp, 0, result, 10, cp.length);
        System.arraycopy(b, pos, result, 10 + cp.length, b.length - pos);
        return result;
    }

    /** ASCII-only view of a modified-UTF-8 constant ({@code null} when it has other bytes). */
    private static String ascii(byte[] b, int off, int len) {
        char[] c = new char[len];
        for (int i = 0; i < len; i++) {
            int v = b[off + i] & 0xFF;
            if (v == 0 || v > 0x7F) {
                return null;
            }
            c[i] = (char) v;
        }
        return new String(c);
    }

    private static int u2(byte[] b, int off) {
        return ((b[off] & 0xFF) << 8) | (b[off + 1] & 0xFF);
    }

    private static long u4(byte[] b, int off) {
        return ((long) u2(b, off) << 16) | u2(b, off + 2);
    }
}
