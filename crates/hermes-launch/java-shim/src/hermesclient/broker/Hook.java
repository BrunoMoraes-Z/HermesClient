package hermesclient.broker;

import java.io.File;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.Locale;

/**
 * Entry points called from the prologues {@link Patcher} adds to the JDK (and LWJGL 2).
 *
 * <p>The sandbox blocks child processes, so the game cannot start a browser or Explorer.
 * When the game asks to open a link or a folder, the request is written to the launcher
 * as one line on the process's real standard error and the call reports success. The
 * launcher validates the request and asks the user; nothing here is trusted by it.
 *
 * <p>Every method returns "not handled" on any doubt, so the original JDK code runs (and
 * the sandbox blocks it as before). None of them may throw.
 */
public final class Hook {
    /** Must match {@code hermes_launch::broker::PREFIX}. */
    static final String PREFIX = "##hermes-broker/1 open ";
    /** Longest target sent to the launcher (it accepts at most this much too). */
    static final int MAX_TARGET = 4096;

    private static final Object LOCK = new Object();
    private static OutputStream out;

    private Hook() {}

    /** {@code ProcessBuilder.start()}: a finished process when the command opens a target. */
    public static Process start(ProcessBuilder builder) {
        try {
            String target = targetOf(builder.command());
            if (target != null && send(normalize(target))) {
                return new FinishedProcess();
            }
        } catch (Throwable ignored) {
            // Fall through to the JDK.
        }
        return null;
    }

    /** {@code java.awt.Desktop.browse(URI)}. */
    public static boolean browse(URI uri) {
        try {
            return uri != null && uri.isAbsolute() && send(uri.toASCIIString());
        } catch (Throwable ignored) {
            return false;
        }
    }

    /** {@code java.awt.Desktop.open(File)}. */
    public static boolean open(File file) {
        try {
            return file != null && send(file.getAbsoluteFile().toURI().toASCIIString());
        } catch (Throwable ignored) {
            return false;
        }
    }

    /** {@code org.lwjgl.Sys.openURL(String)} (LWJGL 2). */
    public static boolean openUrl(String url) {
        try {
            return url != null && send(normalize(url));
        } catch (Throwable ignored) {
            return false;
        }
    }

    /**
     * The target of a command that only opens something: {@code rundll32
     * url.dll,FileProtocolHandler <target>} (Minecraft 1.13+), {@code cmd /c start ["title"]
     * <target>} (older resource pack buttons, often split by {@code Runtime.exec(String)}),
     * {@code explorer [/select,]<target>}, {@code xdg-open}/{@code open <target>}.
     */
    static String targetOf(List<String> cmd) {
        if (cmd == null || cmd.isEmpty()) {
            return null;
        }
        int n = cmd.size();
        String exe = baseName(cmd.get(0));
        if (exe.equals("rundll32")) {
            if (n == 3 && cmd.get(1).replace(" ", "").equalsIgnoreCase("url.dll,FileProtocolHandler")) {
                return cmd.get(2);
            }
            return null;
        }
        if (exe.equals("explorer")) {
            if (n != 2) {
                return null;
            }
            String arg = cmd.get(1);
            return arg.regionMatches(true, 0, "/select,", 0, 8) ? arg.substring(8) : arg;
        }
        if (exe.equals("cmd")) {
            if (n < 4 || !cmd.get(1).equalsIgnoreCase("/c") || !cmd.get(2).equalsIgnoreCase("start")) {
                return null;
            }
            StringBuilder rest = new StringBuilder();
            for (int i = 3; i < n; i++) {
                if (i > 3) {
                    rest.append(' ');
                }
                rest.append(cmd.get(i));
            }
            return lastArgument(rest.toString().trim());
        }
        if (exe.equals("xdg-open") || exe.equals("open")) {
            return n == 2 ? cmd.get(1) : null;
        }
        return null;
    }

    /** The last argument of a {@code start} command line: the last quoted part, else the last word. */
    static String lastArgument(String line) {
        if (line.isEmpty()) {
            return null;
        }
        if (line.endsWith("\"")) {
            int open = line.lastIndexOf('"', line.length() - 2);
            return open < 0 ? null : line.substring(open + 1, line.length() - 1);
        }
        int space = line.lastIndexOf(' ');
        return space < 0 ? line : line.substring(space + 1);
    }

    private static String baseName(String path) {
        int cut = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
        String name = path.substring(cut + 1).toLowerCase(Locale.ROOT);
        return name.endsWith(".exe") ? name.substring(0, name.length() - 4) : name;
    }

    /** An absolute ASCII URI for a URL or a local path, or {@code null}. */
    static String normalize(String target) {
        String t = target.trim();
        if (t.isEmpty() || t.length() > MAX_TARGET) {
            return null;
        }
        if (isWindowsPath(t)) {
            return new File(t).toURI().toASCIIString();
        }
        try {
            URI uri = new URI(t);
            if (uri.isAbsolute()) {
                return uri.toASCIIString();
            }
        } catch (Exception ignored) {
            // Not a URI: maybe "file://C:\some folder" from LWJGL 2 callers.
        }
        if (t.regionMatches(true, 0, "file:", 0, 5)) {
            String path = t.substring(5);
            while (path.startsWith("/")) {
                path = path.substring(1);
            }
            if (isWindowsPath(path)) {
                return new File(path).toURI().toASCIIString();
            }
        }
        return null;
    }

    private static boolean isWindowsPath(String s) {
        return s.length() >= 3
                && Character.isLetter(s.charAt(0))
                && s.charAt(1) == ':'
                && (s.charAt(2) == '\\' || s.charAt(2) == '/');
    }

    /** Writes the request as one line; {@code false} when it cannot be sent as such. */
    static boolean send(String uri) {
        if (uri == null || uri.isEmpty() || uri.length() > MAX_TARGET) {
            return false;
        }
        for (int i = 0; i < uri.length(); i++) {
            char c = uri.charAt(i);
            if (c <= ' ' || c >= 0x7f) {
                return false;
            }
        }
        byte[] line = (PREFIX + uri + "\n").getBytes(StandardCharsets.US_ASCII);
        synchronized (LOCK) {
            try {
                if (out == null) {
                    // The real standard error: Minecraft and Forge replace System.err.
                    out = new FileOutputStream(FileDescriptor.err);
                }
                out.write(line);
                out.flush();
                return true;
            } catch (IOException e) {
                return false;
            }
        }
    }

    /** A diagnostic line for the launcher log. */
    static void warn(String message) {
        byte[] line = ("[hermes-broker] " + message + "\n").getBytes(StandardCharsets.UTF_8);
        synchronized (LOCK) {
            try {
                if (out == null) {
                    out = new FileOutputStream(FileDescriptor.err);
                }
                out.write(line);
                out.flush();
            } catch (IOException ignored) {
                // Nothing else to report to.
            }
        }
    }
}
