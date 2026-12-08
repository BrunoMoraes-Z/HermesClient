package dev.hermesclient.legacyfix;

import java.awt.image.BufferedImage;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import javax.imageio.ImageIO;

/**
 * The current Mojang services behind the legacy URLs: profile lookup by name, the session server's
 * textures property, the texture CDN and the session join endpoint. Every answer is untrusted:
 * sizes are bounded, ids validated and texture URLs restricted to {@code textures.minecraft.net}.
 *
 * <p>When the launcher passed {@link Options#textures} (sandbox profiles without internet access
 * for the game), the launching player's own skin and cape are read from that folder instead and
 * no request is made for them.
 */
public final class Services {
    static final String PROFILE_BY_NAME = "https://api.mojang.com/users/profiles/minecraft/";
    static final String SESSION_PROFILE = "https://sessionserver.mojang.com/session/minecraft/profile/";
    static final String SESSION_JOIN = "https://sessionserver.mojang.com/session/minecraft/join";
    private static final int MAX_JSON = 64 * 1024;
    private static final int MAX_IMAGE = 1024 * 1024;
    private static final Pattern ID = Pattern.compile("\"id\"\\s*:\\s*\"([0-9a-fA-F-]{32,36})\"");
    private static final Pattern VALUE = Pattern.compile("\"value\"\\s*:\\s*\"([A-Za-z0-9+/=]+)\"");
    private static final Pattern TEXTURE_URL = Pattern.compile("^https?://textures\\.minecraft\\.net/texture/[0-9a-fA-F]{1,128}$");

    /** Textures of one profile (either may be {@code null}). */
    public static final class Textures {
        public final String skin;
        public final boolean slim;
        public final String cape;

        Textures(String skin, boolean slim, String cape) {
            this.skin = skin;
            this.slim = slim;
            this.cape = cape;
        }
    }

    private static final Textures NONE = new Textures(null, false, null);
    private static final Map<String, Textures> CACHE = new ConcurrentHashMap<>();

    private Services() {}

    /** Textures of the player called {@code name}; never {@code null}. */
    public static Textures texturesOf(String name) {
        String key = name.toLowerCase(Locale.ROOT);
        Textures cached = CACHE.get(key);
        if (cached != null) {
            return cached;
        }
        Textures t = NONE;
        try {
            String id = profileId(name);
            if (id != null) {
                t = texturesOfProfile(id);
            }
        } catch (IOException | RuntimeException e) {
            Log.info("texture lookup for " + name + " failed: " + e.getMessage());
            return NONE; // not cached: try again on the next request
        }
        CACHE.put(key, t);
        return t;
    }

    static String profileId(String name) throws IOException {
        if (!Options.uuid.isEmpty() && name.equalsIgnoreCase(Options.player)) {
            return Options.uuid;
        }
        Response r = get(PROFILE_BY_NAME + name, MAX_JSON);
        if (r.status != 200) {
            return null;
        }
        Matcher m = ID.matcher(r.text());
        if (!m.find() || !Names.isUuid(m.group(1))) {
            return null;
        }
        return m.group(1).replace("-", "").toLowerCase(Locale.ROOT);
    }

    static Textures texturesOfProfile(String id) throws IOException {
        Response r = get(SESSION_PROFILE + id, MAX_JSON);
        if (r.status != 200) {
            return NONE;
        }
        Matcher m = VALUE.matcher(r.text());
        if (!m.find()) {
            return NONE;
        }
        String json = new String(base64(m.group(1)), StandardCharsets.UTF_8);
        return parseTextures(json);
    }

    /** Standard base64 (the class files target Java 7, which has no {@code java.util.Base64}). */
    static byte[] base64(String s) {
        String alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        ByteArrayOutputStream out = new ByteArrayOutputStream(s.length() * 3 / 4);
        int buffer = 0;
        int bits = 0;
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c == '=') {
                break;
            }
            int v = alphabet.indexOf(c);
            if (v < 0) {
                throw new IllegalArgumentException("invalid base64");
            }
            buffer = (buffer << 6) | v;
            bits += 6;
            if (bits >= 8) {
                bits -= 8;
                out.write((buffer >> bits) & 0xFF);
            }
        }
        return out.toByteArray();
    }

    /** Parses the decoded {@code textures} property. */
    static Textures parseTextures(String json) {
        String skin = textureUrl(json, "SKIN");
        String cape = textureUrl(json, "CAPE");
        boolean slim = false;
        int at = json.indexOf("\"SKIN\"");
        if (at >= 0) {
            int capeAt = json.indexOf("\"CAPE\"", at);
            String skinPart = capeAt > at ? json.substring(at, capeAt) : json.substring(at);
            slim = skinPart.contains("\"slim\"");
        }
        return new Textures(skin, slim, cape);
    }

    private static String textureUrl(String json, String kind) {
        Matcher m = Pattern.compile("\"" + kind + "\"\\s*:\\s*\\{[^}]*?\"url\"\\s*:\\s*\"([^\"]+)\"").matcher(json);
        if (!m.find()) {
            return null;
        }
        String url = m.group(1);
        if (!TEXTURE_URL.matcher(url).matches()) {
            return null;
        }
        return url.startsWith("http://") ? "https://" + url.substring("http://".length()) : url;
    }

    /** The launcher-provided folder of {@code name}'s textures, or {@code null}. */
    static File localTextures(String name) {
        String dir = Options.textures;
        if (dir.isEmpty() || Options.player.isEmpty() || !name.equalsIgnoreCase(Options.player)) {
            return null;
        }
        return new File(dir);
    }

    private static byte[] readLocal(File file) throws IOException {
        if (!file.isFile()) {
            return null;
        }
        try (InputStream in = new FileInputStream(file)) {
            return readBounded(in, MAX_IMAGE);
        }
    }

    /** The skin of {@code name} as a 64x32 PNG (legacy layout), or {@code null}. */
    public static byte[] legacySkin(String name) throws IOException {
        File local = localTextures(name);
        if (local != null) {
            byte[] slim = readLocal(new File(local, "skin-slim.png"));
            if (slim != null) {
                return Skins.toLegacy(slim, true);
            }
            byte[] classic = readLocal(new File(local, "skin.png"));
            return classic == null ? null : Skins.toLegacy(classic, false);
        }
        Textures t = texturesOf(name);
        if (t.skin == null) {
            return null;
        }
        Response r = get(t.skin, MAX_IMAGE);
        if (r.status != 200) {
            return null;
        }
        return Skins.toLegacy(r.body, t.slim);
    }

    /** The cape of {@code name} as a PNG, or {@code null}. */
    public static byte[] cape(String name) throws IOException {
        byte[] png;
        File local = localTextures(name);
        if (local != null) {
            png = readLocal(new File(local, "cape.png"));
        } else {
            Textures t = texturesOf(name);
            if (t.cape == null) {
                return null;
            }
            Response r = get(t.cape, MAX_IMAGE);
            if (r.status != 200) {
                return null;
            }
            png = r.body;
        }
        if (png == null) {
            return null;
        }
        BufferedImage img = ImageIO.read(new ByteArrayInputStream(png));
        if (img == null) {
            return null;
        }
        return png;
    }

    /** {@code joinserver.jsp} on top of the current session server. Answers "OK" or "Bad login". */
    public static String join(String sessionId, String serverId) throws IOException {
        // Hermes passes "token:<access token>:<profile id>" for Microsoft accounts.
        if (sessionId == null || !sessionId.startsWith("token:")) {
            return "Bad login";
        }
        String rest = sessionId.substring("token:".length());
        int colon = rest.lastIndexOf(':');
        if (colon <= 0) {
            return "Bad login";
        }
        String token = rest.substring(0, colon);
        String profile = rest.substring(colon + 1);
        if (!Names.isUuid(profile) || !token.matches("[A-Za-z0-9._\\-]{1,4096}") || serverId == null
                || !serverId.matches("-?[0-9a-fA-F]{1,64}")) {
            return "Bad login";
        }
        String body = "{\"accessToken\":\"" + token + "\",\"selectedProfile\":\"" + profile.replace("-", "")
                + "\",\"serverId\":\"" + serverId + "\"}";
        HttpURLConnection c = open(SESSION_JOIN);
        c.setRequestMethod("POST");
        c.setDoOutput(true);
        c.setRequestProperty("Content-Type", "application/json");
        try (OutputStream out = c.getOutputStream()) {
            out.write(body.getBytes(StandardCharsets.UTF_8));
        }
        int status = c.getResponseCode();
        c.disconnect();
        Log.info("session join answered " + status);
        return status == 204 || status == 200 ? "OK" : "Bad login";
    }

    static final class Response {
        final int status;
        final byte[] body;

        Response(int status, byte[] body) {
            this.status = status;
            this.body = body;
        }

        String text() {
            return new String(body, StandardCharsets.UTF_8);
        }
    }

    private static HttpURLConnection open(String url) throws IOException {
        HttpURLConnection c = (HttpURLConnection) new URL(url).openConnection();
        c.setConnectTimeout(10_000);
        c.setReadTimeout(15_000);
        c.setInstanceFollowRedirects(false);
        c.setRequestProperty("User-Agent", "hermes-legacyfix");
        return c;
    }

    static Response get(String url, int limit) throws IOException {
        HttpURLConnection c = open(url);
        int status = c.getResponseCode();
        if (status != 200) {
            c.disconnect();
            return new Response(status, new byte[0]);
        }
        try (InputStream in = c.getInputStream()) {
            return new Response(status, readBounded(in, limit));
        } finally {
            c.disconnect();
        }
    }

    static byte[] readBounded(InputStream in, int limit) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buf = new byte[8192];
        int n;
        while ((n = in.read(buf)) > 0) {
            if (out.size() + n > limit) {
                throw new IOException("response larger than " + limit + " bytes");
            }
            out.write(buf, 0, n);
        }
        return out.toByteArray();
    }
}
