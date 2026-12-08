package dev.hermesclient.legacyfix;

import java.applet.Applet;
import java.applet.AppletContext;
import java.applet.AppletStub;
import java.awt.BorderLayout;
import java.awt.Color;
import java.awt.Dimension;
import java.awt.Frame;
import java.awt.Image;
import java.awt.event.WindowAdapter;
import java.awt.event.WindowEvent;
import java.io.File;
import java.lang.reflect.Field;
import java.lang.reflect.Modifier;
import java.net.MalformedURLException;
import java.net.URL;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import javax.imageio.ImageIO;

/**
 * Applet-style launch of pre-1.6 clients, used by the launcher instead of LaunchWrapper when the
 * client jar carries ModLoader: LaunchWrapper's class loader gives each class a {@code jar:}
 * code source, which ModLoader cannot turn into a file ("URI is not hierarchical"). Here the game
 * runs from the system class loader, inside a frame hosting {@code MinecraftApplet}, the way the
 * original launcher ran it.
 *
 * <p>Arguments (Mojang's legacy argument string plus the launcher's window options):
 * {@code <player> <session> --gameDir <dir> --assetsDir <dir> [--width W --height H]
 * [--fullscreen] [--server host --port port]}.
 */
public final class LegacyLaunch {
    private LegacyLaunch() {}

    public static void main(String[] args) throws Exception {
        List<String> positional = new ArrayList<>();
        Map<String, String> opts = new HashMap<>();
        for (int i = 0; i < args.length; i++) {
            String a = args[i];
            if ("--fullscreen".equals(a) || "--demo".equals(a)) {
                opts.put(a.substring(2), "true");
            } else if (a.startsWith("--") && i + 1 < args.length) {
                opts.put(a.substring(2), args[++i]);
            } else {
                positional.add(a);
            }
        }
        String player = positional.size() > 0 ? positional.get(0) : "Player";
        String session = positional.size() > 1 ? positional.get(1) : "-";
        File gameDir = new File(opts.containsKey("gameDir") ? opts.get("gameDir") : ".").getAbsoluteFile();
        int width = parse(opts.get("width"), 854);
        int height = parse(opts.get("height"), 480);
        gameDir.mkdirs();

        setMinecraftDir(gameDir);

        final Frame frame = new Frame("Minecraft");
        frame.setBackground(Color.BLACK);
        frame.setLayout(new BorderLayout());
        List<Image> icons = new ArrayList<>();
        String assets = opts.get("assetsDir");
        for (String size : new String[] {"16x16", "32x32"}) {
            File f = new File(assets == null ? new File(gameDir, "resources") : new File(assets), "icons/icon_" + size + ".png");
            if (f.isFile()) {
                try {
                    icons.add(ImageIO.read(f));
                } catch (Exception e) {
                    Log.info("could not read " + f + ": " + e);
                }
            }
        }
        if (!icons.isEmpty()) {
            frame.setIconImages(icons);
        }

        Class<?> appletClass = Class.forName("net.minecraft.client.MinecraftApplet");
        final Applet applet = (Applet) appletClass.getDeclaredConstructor().newInstance();
        Map<String, String> params = new HashMap<>();
        params.put("username", player);
        params.put("sessionid", session);
        params.put("stand-alone", "true");
        if ("true".equals(opts.get("fullscreen"))) {
            params.put("fullscreen", "true");
        }
        if ("true".equals(opts.get("demo"))) {
            params.put("demo", "true");
        }
        if (opts.containsKey("server")) {
            params.put("server", opts.get("server"));
            params.put("port", opts.containsKey("port") ? opts.get("port") : "25565");
        }
        applet.setStub(new Stub(applet, params));
        applet.setPreferredSize(new Dimension(width, height));
        frame.add(applet, BorderLayout.CENTER);
        frame.pack();
        frame.setLocationRelativeTo(null);
        frame.addWindowListener(new WindowAdapter() {
            @Override
            public void windowClosing(WindowEvent e) {
                Thread guard = new Thread("Hermes shutdown guard") {
                    @Override
                    public void run() {
                        try {
                            Thread.sleep(30_000);
                        } catch (InterruptedException ignored) {
                            // exit anyway
                        }
                        System.exit(0);
                    }
                };
                guard.setDaemon(true);
                guard.start();
                applet.stop();
                applet.destroy();
                System.exit(0);
            }
        });
        frame.setVisible(true);
        Log.info("applet launch: " + player + " in " + gameDir);
        applet.init();
        applet.start();
    }

    private static int parse(String v, int fallback) {
        try {
            return v == null ? fallback : Math.max(100, Integer.parseInt(v));
        } catch (NumberFormatException e) {
            return fallback;
        }
    }

    /**
     * Old clients resolve their folder as {@code %APPDATA%/.minecraft} (or {@code ~/.minecraft})
     * and cache it in a static {@code File} field of {@code Minecraft}; setting that field first
     * makes the game use the instance's game directory.
     */
    static void setMinecraftDir(File dir) {
        try {
            Class<?> mc = Class.forName("net.minecraft.client.Minecraft", false, LegacyLaunch.class.getClassLoader());
            for (Field f : mc.getDeclaredFields()) {
                if (Modifier.isStatic(f.getModifiers()) && f.getType() == File.class) {
                    f.setAccessible(true);
                    f.set(null, dir);
                    Log.info("game directory set to " + dir);
                    return;
                }
            }
            Log.info("no game directory field found; using the default");
        } catch (ReflectiveOperationException | RuntimeException e) {
            Log.info("could not set the game directory: " + e);
        }
    }

    static final class Stub implements AppletStub {
        private final Applet applet;
        private final Map<String, String> params;

        Stub(Applet applet, Map<String, String> params) {
            this.applet = applet;
            this.params = params;
        }

        @Override
        public boolean isActive() {
            return true;
        }

        @Override
        public URL getDocumentBase() {
            try {
                return new URL("http://www.minecraft.net/game/");
            } catch (MalformedURLException e) {
                return null;
            }
        }

        @Override
        public URL getCodeBase() {
            return getDocumentBase();
        }

        @Override
        public String getParameter(String name) {
            return params.get(name);
        }

        @Override
        public AppletContext getAppletContext() {
            return null;
        }

        @Override
        public void appletResize(int width, int height) {
            applet.setSize(width, height);
        }
    }
}
