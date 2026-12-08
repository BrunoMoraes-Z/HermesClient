package dev.hermesclient.legacyfix;

/** Agent options (see {@link Agent}). Values are restricted to safe characters. */
public final class Options {
    public static volatile String player = "";
    public static volatile String uuid = "";
    public static volatile boolean skins = true;
    public static volatile boolean log = true;
    /**
     * Folder with the launching player's own textures, fetched by the launcher outside the
     * sandbox ({@code skin.png} or {@code skin-slim.png}, {@code cape.png}); empty when none.
     */
    public static volatile String textures = "";

    private Options() {}

    static void parse(String args) {
        if (args == null) {
            return;
        }
        // "textures" is always last and takes the rest of the string: a path may contain commas.
        int at = args.startsWith("textures=") ? 0 : args.indexOf(",textures=");
        if (at >= 0) {
            String dir = args.substring(args.indexOf("textures=", at) + "textures=".length()).trim();
            if (isSafePath(dir)) {
                textures = dir;
            }
            args = args.substring(0, at);
        }
        for (String part : args.split(",")) {
            int eq = part.indexOf('=');
            if (eq <= 0) {
                continue;
            }
            String key = part.substring(0, eq).trim();
            String value = part.substring(eq + 1).trim();
            if ("player".equals(key) && Names.isValidName(value)) {
                player = value;
            } else if ("uuid".equals(key) && Names.isUuid(value)) {
                uuid = value.replace("-", "").toLowerCase(java.util.Locale.ROOT);
            } else if ("skins".equals(key)) {
                skins = !"0".equals(value);
            } else if ("log".equals(key)) {
                log = !"0".equals(value);
            }
        }
    }

    private static boolean isSafePath(String s) {
        if (s.isEmpty() || s.length() > 1024) {
            return false;
        }
        for (int i = 0; i < s.length(); i++) {
            if (s.charAt(i) < 0x20) {
                return false;
            }
        }
        return true;
    }
}
