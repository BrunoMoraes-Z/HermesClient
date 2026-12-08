package dev.hermesclient.legacyfix;

import java.awt.image.BufferedImage;
import java.io.FileNotFoundException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.Enumeration;
import java.util.zip.ZipEntry;
import java.util.zip.ZipFile;
import javax.imageio.ImageIO;

/**
 * Checks used by the launcher's end-to-end tests:
 * {@code java -cp hermes-legacyfix.jar dev.hermesclient.legacyfix.SelfTest <client.jar> <player>...}
 * rewrites the client jar's classes in memory (printing every redirected constant), then resolves
 * the skin and cape of each player through the {@code hermeslegacy:} handler. Prints
 * {@code SELFTEST OK} when the jar had redirected constants and the resource index fails fast.
 * The system property {@code hermes.legacyfix.options} sets the agent options.
 */
public final class SelfTest {
    private SelfTest() {}

    public static void main(String[] args) throws Exception {
        // Agent options to test with (e.g. "player=Steve,textures=<dir>" for launcher-provided textures).
        Options.parse(System.getProperty("hermes.legacyfix.options", "log=1"));
        System.setProperty("java.protocol.handler.pkgs", "dev.hermesclient.legacyfix.protocol");
        int rewritten = 0;
        try (ZipFile jar = new ZipFile(args[0])) {
            Enumeration<? extends ZipEntry> entries = jar.entries();
            while (entries.hasMoreElements()) {
                ZipEntry e = entries.nextElement();
                if (!e.getName().endsWith(".class")) {
                    continue;
                }
                byte[] bytes;
                try (InputStream in = jar.getInputStream(e)) {
                    bytes = Services.readBounded(in, 16 * 1024 * 1024);
                }
                if (UrlRewriter.mentionsLegacyHost(bytes) && UrlRewriter.rewrite(bytes, e.getName()) != null) {
                    rewritten++;
                }
            }
        }
        System.out.println("classes rewritten: " + rewritten);
        boolean resourcesFail = false;
        try {
            new URL("hermeslegacy://resources/").openStream().close();
        } catch (FileNotFoundException expected) {
            resourcesFail = true;
        }
        System.out.println("resource index fails fast: " + resourcesFail);
        for (int i = 1; i < args.length; i++) {
            for (String kind : new String[] {"skin", "cape"}) {
                HttpURLConnection c = (HttpURLConnection) new URL("hermeslegacy://" + kind + "/" + args[i] + ".png").openConnection();
                int status = c.getResponseCode();
                String info = "status " + status;
                if (status == 200) {
                    try (InputStream in = c.getInputStream()) {
                        BufferedImage img = ImageIO.read(in);
                        info += ", image " + img.getWidth() + "x" + img.getHeight();
                    }
                }
                System.out.println(kind + " " + args[i] + ": " + info);
            }
        }
        System.out.println(rewritten > 0 && resourcesFail ? "SELFTEST OK" : "SELFTEST FAILED");
    }
}
