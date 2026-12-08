package dev.hermesclient.legacyfix;

/** Validation of player names and profile ids taken from URLs, options and API answers. */
public final class Names {
    private Names() {}

    /** Minecraft names: 1-16 characters of {@code [A-Za-z0-9_]} (legacy names may be up to 16). */
    public static boolean isValidName(String s) {
        if (s == null || s.isEmpty() || s.length() > 16) {
            return false;
        }
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            boolean ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '_';
            if (!ok) {
                return false;
            }
        }
        return true;
    }

    /** 32 hex digits, with or without the four dashes. */
    public static boolean isUuid(String s) {
        if (s == null) {
            return false;
        }
        String hex = s.replace("-", "");
        if (hex.length() != 32) {
            return false;
        }
        for (int i = 0; i < hex.length(); i++) {
            if (Character.digit(hex.charAt(i), 16) < 0) {
                return false;
            }
        }
        return true;
    }
}
