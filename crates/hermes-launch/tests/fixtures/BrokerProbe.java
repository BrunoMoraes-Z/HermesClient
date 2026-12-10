import java.io.File;
import java.net.URI;

/** Asks to open a link and a folder the ways Minecraft does (link_broker.rs). */
public class BrokerProbe {
    public static void main(String[] args) {
        System.out.println("java=" + System.getProperty("java.specification.version"));
        // Minecraft 1.13+ (`Util.OS.openUri`).
        System.out.println("rundll32.url=" + run(new String[] {
            "rundll32", "url.dll,FileProtocolHandler", "https://example.com/from-the-game?a=1"}));
        System.out.println("rundll32.folder=" + run(new String[] {
            "rundll32", "url.dll,FileProtocolHandler", new File(args[0]).toURI().toString()}));
        // Minecraft 1.8-1.12 chat links.
        try {
            java.awt.Desktop.getDesktop().browse(new URI("https://example.org/desktop"));
            System.out.println("desktop.browse=ok");
        } catch (Throwable e) {
            System.out.println("desktop.browse=" + e);
        }
        // Anything else still meets the sandbox.
        System.out.println("other=" + run(new String[] {"cmd", "/c", "echo", "hi"}));
    }

    private static String run(String[] cmd) {
        try {
            Process p = Runtime.getRuntime().exec(cmd);
            p.getInputStream().close();
            return "exit " + p.waitFor();
        } catch (Exception e) {
            return "blocked (" + e.getClass().getSimpleName() + ")";
        }
    }
}
