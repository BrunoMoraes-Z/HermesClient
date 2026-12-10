package hermesclient.broker;

import java.lang.instrument.Instrumentation;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Java agent ({@code -javaagent}) that lets the sandboxed game ask the launcher to open
 * links and folders (docs/02-sandbox.md §5.2). The jar must also be on the boot class path
 * ({@code -Xbootclasspath/a}): the patched JDK classes call {@link Hook}, which the boot
 * class loader has to find.
 */
public final class Agent {
    private Agent() {}

    public static void premain(String args, Instrumentation inst) {
        try {
            install(inst);
        } catch (Throwable e) {
            Hook.warn("link broker disabled: " + e);
        }
    }

    private static void install(Instrumentation inst) throws Exception {
        if (Hook.class.getClassLoader() != null) {
            Hook.warn("link broker disabled: the agent jar is not on the boot class path");
            return;
        }
        if (!inst.isRetransformClassesSupported()) {
            Hook.warn("link broker disabled: class retransformation is not supported");
            return;
        }
        Class<?> desktop = null;
        try {
            desktop = Class.forName("java.awt.Desktop", false, null);
        } catch (Throwable ignored) {
            // No java.desktop module in this runtime.
        }
        // Java 9+: named modules must read the boot loader's unnamed module (where Hook
        // lives) before their patched code runs. If that fails nothing is patched.
        addReads(inst, ProcessBuilder.class);
        if (desktop != null) {
            addReads(inst, desktop);
        }
        inst.addTransformer(new Patcher(), true);
        List<Class<?>> loaded = new ArrayList<>();
        for (Class<?> c : inst.getAllLoadedClasses()) {
            if (Patcher.isTarget(c.getName()) && inst.isModifiableClass(c)) {
                loaded.add(c);
            }
        }
        // One at a time: a class the JVM refuses keeps its original code, the others are patched.
        for (Class<?> c : loaded) {
            try {
                inst.retransformClasses(c);
            } catch (Throwable e) {
                Hook.warn("could not patch " + c.getName() + ": " + e);
            }
        }
    }

    private static void addReads(Instrumentation inst, Class<?> patched) throws Exception {
        Method getModule;
        try {
            getModule = Class.class.getMethod("getModule");
        } catch (NoSuchMethodException java8) {
            return;
        }
        Object target = getModule.invoke(patched);
        Object hook = getModule.invoke(Hook.class);
        Class<?> module = Class.forName("java.lang.Module");
        Method redefine = Instrumentation.class.getMethod(
                "redefineModule", module, Set.class, Map.class, Map.class, Set.class, Map.class);
        redefine.invoke(inst, target, Collections.singleton(hook), Collections.emptyMap(), Collections.emptyMap(),
                Collections.emptySet(), Collections.emptyMap());
    }
}
