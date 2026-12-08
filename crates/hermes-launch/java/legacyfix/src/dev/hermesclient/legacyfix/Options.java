package dev.hermesclient.legacyfix;

/** Agent options (see {@link Agent}). Values are restricted to safe characters. */
public final class Options {
    public static volatile String player = "";
    public static volatile String uuid = "";
    public static volatile boolean skins = true;
    public static volatile boolean log = true;

    private Options() {}

    static void parse(String args) {
        if (args == null) {
            return;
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
}
