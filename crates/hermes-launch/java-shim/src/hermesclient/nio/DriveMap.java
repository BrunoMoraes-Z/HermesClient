package hermesclient.nio;

import java.nio.file.FileSystem;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

/**
 * The launcher's virtual drives ({@code -Dhermesclient.nio.drives=Z=C:\Users\me\Hermes\data|...}):
 * which host folder each drive letter exposes.
 *
 * <p>The AppContainer cannot list the ancestors of the data root ({@code C:\Users\<user>}), so
 * {@code toRealPath()} only works on drive paths. A host path can still reach the game: the JDK's
 * {@code toRealPath} returns the final path ({@code GetFinalPathNameByHandle}, or the link target)
 * as soon as a path component is a reparse point (a junction, a cloud-synced placeholder), and the
 * application class loader resolves every class path entry that way at startup, so Fabric then
 * sees a host path as its own code source. Translating such paths back to the drive keeps them
 * resolvable. The mapping is no secret to the game: it may already query the drive's link target.
 */
final class DriveMap {
    private static final class Entry {
        final char letter;
        /** Host folder, no trailing separator, upper-case for comparisons. */
        final String hostKey;

        Entry(char letter, String hostKey) {
            this.letter = letter;
            this.hostKey = hostKey;
        }
    }

    private final List<Entry> entries = new ArrayList<Entry>();

    /** Parses {@code L=host[|L=host...]}; malformed entries are ignored. */
    DriveMap(String spec) {
        if (spec == null) {
            return;
        }
        for (String part : spec.split("\\|")) {
            int eq = part.indexOf('=');
            if (eq != 1 || !Character.isLetter(part.charAt(0))) {
                continue;
            }
            String host = trimSeparators(part.substring(2).replace('/', '\\'));
            if (host.length() < 2) {
                continue;
            }
            entries.add(new Entry(Character.toUpperCase(part.charAt(0)), host.toUpperCase(Locale.ROOT)));
        }
    }

    boolean isEmpty() {
        return entries.isEmpty();
    }

    private static String trimSeparators(String s) {
        int end = s.length();
        while (end > 0 && s.charAt(end - 1) == '\\') {
            end--;
        }
        return s.substring(0, end);
    }

    /**
     * {@code p} (absolute, platform path) expressed on the drive whose host folder contains it,
     * or {@code null} when no drive does. The longest host folder wins.
     */
    Path toDrive(Path p, FileSystem fs) {
        String s = p.toString();
        if (s.startsWith("\\\\?\\")) {
            s = s.substring(4);
        }
        String key = s.replace('/', '\\').toUpperCase(Locale.ROOT);
        Entry best = null;
        for (Entry e : entries) {
            boolean inside = key.startsWith(e.hostKey)
                    && (key.length() == e.hostKey.length() || key.charAt(e.hostKey.length()) == '\\');
            if (inside && (best == null || e.hostKey.length() > best.hostKey.length())) {
                best = e;
            }
        }
        if (best == null) {
            return null;
        }
        String rest = s.substring(best.hostKey.length()).replace('/', '\\');
        while (rest.startsWith("\\")) {
            rest = rest.substring(1);
        }
        return fs.getPath(best.letter + ":\\" + rest);
    }

    /** Whether {@code p} (absolute) is on one of the drives. */
    boolean onDrive(Path p) {
        Path root = p.getRoot();
        if (root == null) {
            return false;
        }
        String r = root.toString();
        if (r.length() < 2 || r.charAt(1) != ':') {
            return false;
        }
        char letter = Character.toUpperCase(r.charAt(0));
        for (Entry e : entries) {
            if (e.letter == letter) {
                return true;
            }
        }
        return false;
    }
}
