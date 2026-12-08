package dev.hermesclient.legacyfix;

/** One-line log messages on the game's standard output (picked up by the launcher's log view). */
public final class Log {
    private Log() {}

    public static void info(String message) {
        if (Options.log) {
            System.out.println("[hermes-legacyfix] " + message);
        }
    }
}
