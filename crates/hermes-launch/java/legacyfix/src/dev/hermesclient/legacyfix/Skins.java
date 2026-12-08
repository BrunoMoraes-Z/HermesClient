package dev.hermesclient.legacyfix;

import java.awt.AlphaComposite;
import java.awt.Graphics2D;
import java.awt.image.BufferedImage;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import javax.imageio.ImageIO;

/**
 * Converts current skins (64x64, optional 3-pixel "slim" arms, second layer) to the 64x32 layout
 * the pre-1.8 clients understand: the second-layer pieces of the body, right arm and right leg are
 * drawn over their base, slim arms are widened to 4 pixels, and the bottom half is dropped.
 */
public final class Skins {
    private Skins() {}

    public static byte[] toLegacy(byte[] png, boolean slim) throws IOException {
        BufferedImage src = ImageIO.read(new ByteArrayInputStream(png));
        if (src == null || src.getWidth() != 64 || (src.getHeight() != 64 && src.getHeight() != 32)) {
            return null;
        }
        BufferedImage out = new BufferedImage(64, 32, BufferedImage.TYPE_INT_ARGB);
        Graphics2D g = out.createGraphics();
        try {
            g.drawImage(src.getSubimage(0, 0, 64, 32), 0, 0, null);
            if (src.getHeight() == 64) {
                g.setComposite(AlphaComposite.SrcOver);
                // Second layer: right leg, body, right arm (the left limbs mirror the right ones).
                g.drawImage(src.getSubimage(0, 32, 16, 16), 0, 16, null);
                g.drawImage(src.getSubimage(16, 32, 24, 16), 16, 16, null);
                g.drawImage(src.getSubimage(40, 32, 16, 16), 40, 16, null);
            }
        } finally {
            g.dispose();
        }
        if (slim) {
            widenSlimArm(out);
        }
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        ImageIO.write(out, "png", bytes);
        return bytes.toByteArray();
    }

    /** {src x, src w, dst x, dst w, y, h} of each face of the right arm. */
    private static final int[][] SLIM_FACES = {
        {44, 3, 44, 4, 16, 4}, // top
        {47, 3, 48, 4, 16, 4}, // bottom
        {40, 4, 40, 4, 20, 12}, // right
        {44, 3, 44, 4, 20, 12}, // front
        {47, 4, 48, 4, 20, 12}, // left
        {51, 3, 52, 4, 20, 12}, // back
    };

    static void widenSlimArm(BufferedImage img) {
        BufferedImage copy = new BufferedImage(64, 32, BufferedImage.TYPE_INT_ARGB);
        Graphics2D g = copy.createGraphics();
        g.drawImage(img, 0, 0, null);
        g.dispose();
        for (int[] f : SLIM_FACES) {
            for (int y = f[4]; y < f[4] + f[5]; y++) {
                for (int dx = 0; dx < f[3]; dx++) {
                    int sx = f[0] + Math.min(dx * f[1] / f[3], f[1] - 1);
                    img.setRGB(f[2] + dx, y, copy.getRGB(sx, y));
                }
            }
        }
    }
}
