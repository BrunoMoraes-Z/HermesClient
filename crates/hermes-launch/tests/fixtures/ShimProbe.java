import java.io.File;
import java.io.OutputStream;
import java.net.URI;
import java.nio.file.DirectoryStream;
import java.nio.file.FileSystem;
import java.nio.file.FileSystems;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.nio.file.StandardWatchEventKinds;
import java.nio.file.WatchEvent;
import java.nio.file.WatchKey;
import java.nio.file.WatchService;
import java.util.HashMap;
import java.util.Map;
import java.util.concurrent.TimeUnit;

/**
 * Probe for the Hermes writability shim (Java 8 source level). Usage:
 * {@code java ShimProbe <writable dir> <read-only file>}. Prints {@code key=value} lines.
 */
public class ShimProbe {
    public static void main(String[] args) throws Exception {
        Path dir = Paths.get(args[0]);
        Path readOnly = Paths.get(args[1]);
        System.out.println("java=" + System.getProperty("java.version"));
        System.out.println("provider=" + FileSystems.getDefault().provider().getClass().getName());
        Path file = dir.resolve("probe-file.txt");
        Files.write(file, "x".getBytes("UTF-8"));
        System.out.println("isWritable.dir=" + Files.isWritable(dir));
        System.out.println("isWritable.file=" + Files.isWritable(file));
        System.out.println("isWritable.readOnly=" + Files.isWritable(readOnly));
        System.out.println("isReadable.readOnly=" + Files.isReadable(readOnly));
        System.out.println("isReadable.dir=" + Files.isReadable(dir));
        System.out.println("canWrite.dir=" + dir.toFile().canWrite());
        System.out.println("canWrite.file=" + file.toFile().canWrite());
        System.out.println("canWrite.readOnly=" + readOnly.toFile().canWrite());
        System.out.println("toFile.roundtrip=" + file.toFile().toPath().equals(file));
        System.out.println("sameFs=" + (dir.getFileSystem() == FileSystems.getDefault()));
        String leftovers = "";
        DirectoryStream<Path> ds = Files.newDirectoryStream(dir, ".hermes-write-probe-*");
        try {
            for (Path p : ds) {
                leftovers += p.getFileName() + " ";
            }
        } finally {
            ds.close();
        }
        System.out.println("probeLeftovers=" + leftovers.trim().isEmpty());

        // What Fabric's remapper does: a new jar through jdk.zipfs.
        Path jar = dir.resolve("out.jar.tmp");
        Files.deleteIfExists(jar);
        Map<String, String> env = new HashMap<String, String>();
        env.put("create", "true");
        FileSystem zip = FileSystems.newFileSystem(URI.create("jar:" + jar.toUri()), env);
        try {
            System.out.println("zipfs.readOnly=" + zip.isReadOnly());
            OutputStream os = Files.newOutputStream(zip.getPath("/a.txt"));
            os.write(1);
            os.close();
        } finally {
            zip.close();
        }
        Files.move(jar, dir.resolve("out.jar"), java.nio.file.StandardCopyOption.REPLACE_EXISTING);
        System.out.println("zipfs.written=" + (Files.size(dir.resolve("out.jar")) > 0));

        Path real = dir.toRealPath();
        System.out.println("toRealPath=" + real);
        // Extra arguments: files whose real path is resolved, twice (what Fabric's
        // `LoaderUtil.normalizeExistingPath` does with already normalized code sources).
        for (int i = 2; i < args.length; i++) {
            try {
                Path once = Paths.get(args[i]).toRealPath();
                System.out.println("toRealPath." + i + "=" + once);
                System.out.println("toRealPathTwice." + i + "=" + once.toRealPath());
            } catch (Exception e) {
                System.out.println("toRealPath." + i + "=FAILED " + e);
            }
        }
        System.out.println("tempFile=" + Files.deleteIfExists(Files.createTempFile("probe", ".tmp")));
        // java.io (JNA's native extraction): needs GetVolumeInformationW on the drive root on
        // JDK 21.0.2+ (`WinNTFileSystem.getNameMax`).
        try {
            System.out.println("ioTempFile=" + File.createTempFile("probe", ".tmp", dir.toFile()).delete());
        } catch (Exception e) {
            System.out.println("ioTempFile=FAILED " + e);
        }
        try {
            System.out.println("fileStore=" + (Files.getFileStore(dir).getUsableSpace() > 0));
        } catch (Exception e) {
            System.out.println("fileStore=FAILED " + e);
        }
        System.out.println("walk=" + countEntries(dir));

        WatchService ws = FileSystems.getDefault().newWatchService();
        WatchKey key = dir.register(ws, StandardWatchEventKinds.ENTRY_CREATE);
        Files.write(dir.resolve("watched.txt"), new byte[] {1});
        WatchKey got = ws.poll(5, TimeUnit.SECONDS);
        boolean watchOk = got == key && dir.equals(got.watchable());
        if (got != null) {
            for (WatchEvent<?> e : got.pollEvents()) {
                Path child = dir.resolve((Path) e.context());
                watchOk &= child.getFileSystem() == FileSystems.getDefault();
            }
        }
        ws.close();
        System.out.println("watch=" + watchOk);
        System.out.println("done=true");
    }

    private static int countEntries(Path dir) throws Exception {
        final int[] n = {0};
        Files.walkFileTree(dir, new java.nio.file.SimpleFileVisitor<Path>() {
            @Override
            public java.nio.file.FileVisitResult visitFile(Path f, java.nio.file.attribute.BasicFileAttributes a) {
                n[0]++;
                return java.nio.file.FileVisitResult.CONTINUE;
            }
        });
        return n[0];
    }
}
