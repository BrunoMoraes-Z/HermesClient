package dev.hermesclient.legacyfix;

import java.lang.instrument.Instrumentation;

/**
 * Hermes legacy fixes: a Java agent added by the launcher only for Minecraft versions that use the
 * pre-1.6 resource layout (alpha, beta, 1.0 - 1.5.2).
 *
 * <p>Those versions hard-code URLs of services that no longer exist (the {@code MinecraftSkins},
 * {@code MinecraftCloaks} and {@code MinecraftResources} S3 buckets, {@code skins.minecraft.net},
 * {@code snoop.minecraft.net}, the old {@code joinserver.jsp}). The agent rewrites those string
 * constants in the game's classes to a private {@code hermeslegacy:} URL scheme served by
 * {@link dev.hermesclient.legacyfix.protocol.hermeslegacy.Handler}, which answers them with the
 * current Mojang APIs (or fails fast, for the resource index, so the game loads the sounds the
 * launcher already placed in {@code resources/}).
 *
 * <p>Options ({@code -javaagent:hermes-legacyfix.jar=key=value,key=value}): {@code player} (name of
 * the launching account), {@code uuid} (its profile id when it is a real Microsoft account),
 * {@code skins} ({@code 0} disables skins and capes), {@code log} ({@code 0} silences the agent),
 * {@code textures} (always last: folder with the player's own skin/cape fetched by the launcher, for
 * sandbox profiles where the game has no internet access).
 */
public final class Agent {
    private Agent() {}

    public static void premain(String args, Instrumentation inst) {
        Options.parse(args);
        // The JDK looks up "<pkg>.<protocol>.Handler" in the packages of this property.
        String pkgs = System.getProperty("java.protocol.handler.pkgs");
        String ours = "dev.hermesclient.legacyfix.protocol";
        System.setProperty("java.protocol.handler.pkgs", pkgs == null || pkgs.isEmpty() ? ours : pkgs + "|" + ours);
        inst.addTransformer(new UrlRewriter(), false);
        Log.info("legacy fixes active (skins " + (Options.skins ? "on" : "off")
                + (Options.textures.isEmpty() ? "" : ", local textures") + ")");
    }

    public static void agentmain(String args, Instrumentation inst) {
        premain(args, inst);
    }
}
