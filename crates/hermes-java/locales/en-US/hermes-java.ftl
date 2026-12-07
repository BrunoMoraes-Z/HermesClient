## hermes-java — en-US

## Errors
java-error-timeout = The Java at { $path } did not respond within { $secs } seconds.
java-error-not-runnable = The Java at { $path } could not be run.
java-error-network = Could not download the Java runtime. Check your connection and try again.
java-error-bad-package = The downloaded Java package is invalid or unsafe and was discarded.
java-error-no-runtime = No Java { $major } runtime is available for this system ({ $platform }).
java-error-cancelled = The Java installation was cancelled.
java-error-io = Could not read or write the Java runtime files.

## Detection sources
java-source-managed = Managed by Hermes
java-source-registry = Windows registry
java-source-java-home = JAVA_HOME
java-source-common = System folder
java-source-user = User folder
java-source-path = PATH

## Compatibility
java-incompatible-arch = This Java is { $java_arch }, which is incompatible with this system ({ $os_arch }).
java-incompatible-major = This instance needs Java { $required }, but the selected Java is { $actual }. The game will not start.
java-legacy-forge-needs-8 = Forge for Minecraft 1.12.2 or older only works with Java 8. The selected Java is { $actual }.
java-newer-than-legacy = This game version was made for Java 8. Java { $actual } may work, but it is not supported.
java-newer-than-required = This instance uses Java { $required }. Java { $actual } usually works, but some mods may fail.
java-emulated-arch = Java { $major } ({ $java_arch }) runs emulated on this system and will be slower.
java-32-bit = Java { $major } is 32-bit: maximum memory is limited to about 1.4 GB.
java-none-compatible = No compatible Java { $required } was found. Download the Hermes-managed Java { $required } with one click.

## Memory
java-memory-max-too-low = Maximum memory must be at least { $min_mb } MB.
java-memory-min-above-max = Minimum memory cannot be greater than maximum memory.
java-memory-above-system-ram = Maximum memory ({ $max_mb } MB) is greater than the system RAM ({ $ram_mb } MB).
java-memory-little-ram-left = Maximum memory ({ $max_mb } MB) leaves little RAM for the system. Recommended: up to { $recommended_mb } MB.
java-memory-32-bit-limit = This Java is 32-bit and cannot use more than about { $limit_mb } MB. Use a 64-bit Java.
java-memory-very-large-heap = More than 12 GB rarely helps; for large heaps, prefer ZGC.

## Garbage collector
java-gc-not-hotspot = This JVM is not HotSpot (e.g. OpenJ9): GC presets do not apply and were ignored.
java-gc-zgc-non-generational = Generational ZGC needs Java 21 or newer; Java { $major } will use non-generational ZGC.
java-gc-zgc-unavailable = Java { $major } has no stable ZGC; using G1 instead.
java-gc-shenandoah-unavailable = Java { $major } has no Shenandoah; using G1 instead.
java-gc-shenandoah-oracle = Oracle JDK does not include Shenandoah; flag validation will confirm support.
java-gc-large-heap-prefer-zgc = With more than 12 GB of heap, generational ZGC usually has shorter pauses than G1.

## JVM flag validation
java-flag-not-an-option = "{ $flag }" is not a JVM option: options must start with "-".
java-flag-unrecognized = This Java does not recognize { $flag }.
java-flag-needs-unlock-experimental = { $flag } is experimental and needs -XX:+UnlockExperimentalVMOptions before it.
java-flag-needs-unlock-diagnostic = { $flag } is a diagnostic option and needs -XX:+UnlockDiagnosticVMOptions before it.
java-flag-invalid-value = Invalid value in { $flag }.
java-flag-invalid-max-heap = Invalid maximum heap size: { $flag }.
java-flag-invalid-initial-heap = Invalid initial heap size: { $flag }.
java-flag-initial-heap-above-max = Initial memory (-Xms) is greater than maximum memory (-Xmx).
java-flag-multiple-collectors = More than one garbage collector selected ({ $flag }).
java-flag-not-supported = This Java build does not support { $flag }.
java-flag-removed = { $flag } was removed in this Java and is ignored; you can delete it.
java-flag-deprecated = { $flag } is deprecated in this Java; it still works but should be removed.
java-flag-jvm-failed = The JVM did not start with these arguments: { $line }

## Sanitized arguments (removed from modpacks)
java-arg-removed-runs-commands = Removed { $arg }: it runs system commands when the JVM fails.
java-arg-removed-loads-agent = Removed { $arg }: it loads an agent that can run arbitrary code.
java-arg-removed-boot-classes = Removed { $arg }: it replaces core Java classes.
java-arg-removed-internal-paths = Removed { $arg }: it changes internal Java paths.
java-arg-removed-flags-file = Removed { $arg }: it reads extra flags from a file, hiding them from validation.
java-arg-removed-hides-errors = Removed { $arg }: it hides invalid flag errors.
java-arg-removed-classpath = Removed { $arg }: the classpath is set by the launcher.
java-arg-removed-native-path = Removed { $arg }: it loads native libraries from outside the instance folder.

## Argument conflicts
java-conflict-memory-flags = Use the Memory field instead of { $args } in the arguments.
java-conflict-multiple-collectors = More than one garbage collector selected: { $args }.
java-conflict-collector-with-preset = The arguments select a garbage collector ({ $args }) and so does the preset. Use the "Custom" preset.

## Import into managed runtimes
java-import-action = Copy into Hermes
java-import-offer = Copy Java { $major } from { $path } into the Hermes data folder (about { $size_mb } MB)? The copy runs inside the sandbox; the original installation is not changed.
java-import-done = Java { $major } was copied into Hermes and can now run inside the sandbox.
java-import-damaged = The copied Java runtime is damaged ({ $count } files missing or modified). Copy it again.
