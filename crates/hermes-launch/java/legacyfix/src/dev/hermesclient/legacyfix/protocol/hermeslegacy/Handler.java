package dev.hermesclient.legacyfix.protocol.hermeslegacy;

import java.io.ByteArrayInputStream;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.net.URLConnection;
import java.net.URLDecoder;
import java.net.URLStreamHandler;
import java.nio.charset.StandardCharsets;

import dev.hermesclient.legacyfix.Log;
import dev.hermesclient.legacyfix.Names;
import dev.hermesclient.legacyfix.Services;

/**
 * {@code hermeslegacy:} URLs produced by {@link dev.hermesclient.legacyfix.UrlRewriter}:
 * <ul>
 *   <li>{@code //skin/<name>.png}, {@code //cape/<name>.png}: textures from the current services;</li>
 *   <li>{@code //resources/}: always fails, so the game installs the files of {@code resources/};</li>
 *   <li>{@code //join/joinserver.jsp?user=&sessionId=&serverId=}: legacy online-mode join;</li>
 *   <li>{@code //dead/...}: retired services (telemetry, release flags): 404 without any traffic.</li>
 * </ul>
 * The connection is an {@link HttpURLConnection} because the old clients cast to it.
 */
public final class Handler extends URLStreamHandler {
    @Override
    protected URLConnection openConnection(URL url) {
        return new Connection(url);
    }

    static final class Connection extends HttpURLConnection {
        private byte[] body;
        private String contentType = "application/octet-stream";

        Connection(URL url) {
            super(url);
        }

        @Override
        public void connect() throws IOException {
            if (connected) {
                return;
            }
            connected = true;
            String kind = url.getHost();
            String path = url.getPath() == null ? "" : url.getPath();
            try {
                if ("skin".equals(kind) || "cape".equals(kind)) {
                    String name = nameOf(path);
                    if (name == null) {
                        responseCode = HTTP_NOT_FOUND;
                        return;
                    }
                    body = "skin".equals(kind) ? Services.legacySkin(name) : Services.cape(name);
                    responseCode = body == null ? HTTP_NOT_FOUND : HTTP_OK;
                    contentType = "image/png";
                    Log.info(kind + " for " + name + (body == null ? ": none" : ": served"));
                } else if ("join".equals(kind)) {
                    String answer = Services.join(param("sessionId"), param("serverId"));
                    body = answer.getBytes(StandardCharsets.UTF_8);
                    responseCode = HTTP_OK;
                    contentType = "text/plain";
                } else {
                    responseCode = HTTP_NOT_FOUND;
                }
            } catch (IOException | RuntimeException e) {
                Log.info(kind + " request failed: " + e.getMessage());
                responseCode = HTTP_UNAVAILABLE;
            }
        }

        private static String nameOf(String path) {
            String name = path.startsWith("/") ? path.substring(1) : path;
            if (name.endsWith(".png")) {
                name = name.substring(0, name.length() - 4);
            }
            return Names.isValidName(name) ? name : null;
        }

        private String param(String key) {
            String q = url.getQuery();
            if (q == null) {
                return null;
            }
            for (String part : q.split("&")) {
                int eq = part.indexOf('=');
                if (eq > 0 && part.substring(0, eq).equals(key)) {
                    try {
                        return URLDecoder.decode(part.substring(eq + 1), "UTF-8");
                    } catch (IOException | IllegalArgumentException e) {
                        return null;
                    }
                }
            }
            return null;
        }

        @Override
        public int getResponseCode() throws IOException {
            connect();
            return responseCode;
        }

        @Override
        public InputStream getInputStream() throws IOException {
            connect();
            if (responseCode != HTTP_OK || body == null) {
                throw new FileNotFoundException(url.toString());
            }
            return new ByteArrayInputStream(body);
        }

        @Override
        public String getContentType() {
            return contentType;
        }

        @Override
        public int getContentLength() {
            return body == null ? -1 : body.length;
        }

        @Override
        public void disconnect() {}

        @Override
        public boolean usingProxy() {
            return false;
        }
    }
}
