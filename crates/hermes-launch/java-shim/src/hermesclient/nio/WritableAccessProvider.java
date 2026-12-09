package hermesclient.nio;

import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.URI;
import java.nio.channels.AsynchronousFileChannel;
import java.nio.channels.FileChannel;
import java.nio.channels.SeekableByteChannel;
import java.nio.file.AccessDeniedException;
import java.nio.file.AccessMode;
import java.nio.file.CopyOption;
import java.nio.file.DirectoryStream;
import java.nio.file.FileAlreadyExistsException;
import java.nio.file.FileStore;
import java.nio.file.FileSystemException;
import java.nio.file.FileSystem;
import java.nio.file.LinkOption;
import java.nio.file.NoSuchFileException;
import java.nio.file.OpenOption;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.nio.file.attribute.BasicFileAttributes;
import java.nio.file.attribute.FileAttribute;
import java.nio.file.attribute.FileAttributeView;
import java.nio.file.spi.FileSystemProvider;
import java.util.ArrayList;
import java.util.EnumSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Default file system provider installed by Hermes Client for sandboxed games
 * ({@code -Djava.nio.file.spi.DefaultFileSystemProvider=hermesclient.nio.WritableAccessProvider},
 * jar on {@code -Xbootclasspath/a}).
 *
 * <p>Inside a Windows AppContainer the JDK's {@code checkAccess(WRITE)} runs
 * {@code AccessCheck} on a security descriptor read without its integrity label, so
 * Windows assumes the default Medium label and the Low-integrity AppContainer token
 * fails the no-write-up rule: {@code Files.isWritable()} returns {@code false} for
 * folders and files the game can actually write. {@code jdk.zipfs} then opens new jars
 * read-only, which breaks Fabric/Quilt game-jar remapping.
 *
 * <p>This provider delegates everything to the platform provider. Only when the
 * platform denies {@code WRITE} does it test the real thing: it opens an existing file
 * for writing (no truncation, nothing written) or creates and deletes a probe file in a
 * directory. Every other answer, and every other operation, is the platform's.
 *
 * <p>Old Java 8 builds (8u51, Mojang's runtime for 1.16 and older) cannot evaluate the
 * check at all on the launcher's virtual drive ({@code FileSystemException: The directory
 * is not a subdirectory of the root directory}); then {@code READ} and {@code WRITE} are
 * both answered by real opens, and {@code EXECUTE} stays denied.
 *
 * <p>The JDK requires the default provider to hand out its own {@link FileSystem} and
 * {@link Path} objects, so both are thin wrappers around the platform ones.
 */
public final class WritableAccessProvider extends FileSystemProvider {
    private static final AtomicLong PROBE_COUNTER = new AtomicLong();
    /** {@code -Dhermesclient.nio.debug=true}: report write probes on stderr. */
    static final boolean DEBUG = Boolean.getBoolean("hermesclient.nio.debug");

    final FileSystemProvider delegate;
    final ShimFileSystem fileSystem;
    /** {@code -Dhermesclient.nio.drives}: the launcher's virtual drives (see {@link DriveMap}). */
    final DriveMap drives = new DriveMap(System.getProperty("hermesclient.nio.drives"));

    /** Called by {@code java.nio.file.FileSystems} with the platform provider. */
    public WritableAccessProvider(FileSystemProvider delegate) {
        if (delegate == null) {
            throw new NullPointerException("delegate");
        }
        this.delegate = delegate;
        this.fileSystem = new ShimFileSystem(this, delegate.getFileSystem(URI.create("file:///")));
    }

    // ---- path wrapping

    Path unwrap(Path p) {
        if (p instanceof ShimPath) {
            return ((ShimPath) p).delegate;
        }
        if (p == null) {
            throw new NullPointerException();
        }
        return p;
    }

    Path wrap(Path p) {
        if (p == null || p instanceof ShimPath || p.getFileSystem() != fileSystem.delegate) {
            return p;
        }
        return new ShimPath(fileSystem, p);
    }

    // ---- the fix

    @Override
    public void checkAccess(Path path, AccessMode... modes) throws IOException {
        Path p = unwrap(path);
        try {
            delegate.checkAccess(p, modes);
        } catch (AccessDeniedException denied) {
            boolean write = false;
            List<AccessMode> others = new ArrayList<AccessMode>();
            for (AccessMode m : modes) {
                if (m == AccessMode.WRITE) {
                    write = true;
                } else {
                    others.add(m);
                }
            }
            if (!write) {
                throw denied;
            }
            // READ/EXECUTE keep the platform's answer.
            delegate.checkAccess(p, others.toArray(new AccessMode[0]));
            if (!canReallyWrite(p)) {
                throw denied;
            }
        } catch (NoSuchFileException missing) {
            throw missing;
        } catch (FileSystemException failed) {
            // The platform could not run its check (Java 8u51 on a DefineDosDevice drive).
            if (DEBUG) {
                System.err.println("[hermesclient.nio] platform access check failed for " + p + ": " + failed);
            }
            if (modes.length == 0) {
                throw failed;
            }
            for (AccessMode m : modes) {
                boolean ok = m == AccessMode.READ ? canReallyRead(p) : m == AccessMode.WRITE && canReallyWrite(p);
                if (!ok) {
                    AccessDeniedException denied = new AccessDeniedException(p.toString());
                    denied.initCause(failed);
                    throw denied;
                }
            }
        }
    }

    private boolean canReallyRead(Path p) {
        try {
            BasicFileAttributes attrs = delegate.readAttributes(p, BasicFileAttributes.class);
            if (attrs.isDirectory()) {
                delegate.newDirectoryStream(p, new DirectoryStream.Filter<Path>() {
                    @Override
                    public boolean accept(Path entry) {
                        return false;
                    }
                }).close();
            } else {
                delegate.newByteChannel(p, EnumSet.of(StandardOpenOption.READ)).close();
            }
            return true;
        } catch (IOException e) {
            return false;
        }
    }

    private boolean canReallyWrite(Path p) {
        BasicFileAttributes attrs;
        try {
            attrs = delegate.readAttributes(p, BasicFileAttributes.class);
        } catch (IOException e) {
            return debug(p, false, e);
        }
        if (!attrs.isDirectory()) {
            // Opening for WRITE neither truncates nor changes the file.
            try {
                delegate.newByteChannel(p, EnumSet.of(StandardOpenOption.WRITE)).close();
                return debug(p, true, null);
            } catch (IOException e) {
                return debug(p, false, e);
            }
        }
        for (int attempt = 0; attempt < 4; attempt++) {
            String name = ".hermes-write-probe-" + Long.toHexString(System.nanoTime()) + "-"
                    + PROBE_COUNTER.incrementAndGet() + ".tmp";
            Path probe = p.resolve(name);
            try {
                delegate.newByteChannel(probe, EnumSet.of(StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE)).close();
            } catch (FileAlreadyExistsException e) {
                continue;
            } catch (IOException e) {
                return debug(p, false, e);
            }
            try {
                delegate.delete(probe);
            } catch (IOException ignored) {
                // Best effort: the folder is writable either way.
            }
            return debug(p, true, null);
        }
        return debug(p, false, null);
    }

    private static boolean debug(Path p, boolean writable, IOException cause) {
        if (DEBUG) {
            System.err.println("[hermesclient.nio] write probe " + p + " -> " + writable
                    + (cause != null ? " (" + cause + ")" : ""));
        }
        return writable;
    }

    // ---- plain delegation

    @Override
    public String getScheme() {
        return delegate.getScheme();
    }

    @Override
    public FileSystem newFileSystem(URI uri, Map<String, ?> env) throws IOException {
        return delegate.newFileSystem(uri, env);
    }

    @Override
    public FileSystem getFileSystem(URI uri) {
        FileSystem fs = delegate.getFileSystem(uri);
        return fs == fileSystem.delegate ? fileSystem : fs;
    }

    @Override
    public Path getPath(URI uri) {
        return wrap(delegate.getPath(uri));
    }

    @Override
    public FileSystem newFileSystem(Path path, Map<String, ?> env) throws IOException {
        return delegate.newFileSystem(unwrap(path), env);
    }

    @Override
    public InputStream newInputStream(Path path, OpenOption... options) throws IOException {
        return delegate.newInputStream(unwrap(path), options);
    }

    @Override
    public OutputStream newOutputStream(Path path, OpenOption... options) throws IOException {
        return delegate.newOutputStream(unwrap(path), options);
    }

    @Override
    public FileChannel newFileChannel(Path path, Set<? extends OpenOption> options, FileAttribute<?>... attrs)
            throws IOException {
        return delegate.newFileChannel(unwrap(path), options, attrs);
    }

    @Override
    public AsynchronousFileChannel newAsynchronousFileChannel(Path path, Set<? extends OpenOption> options,
            ExecutorService executor, FileAttribute<?>... attrs) throws IOException {
        return delegate.newAsynchronousFileChannel(unwrap(path), options, executor, attrs);
    }

    @Override
    public SeekableByteChannel newByteChannel(Path path, Set<? extends OpenOption> options, FileAttribute<?>... attrs)
            throws IOException {
        return delegate.newByteChannel(unwrap(path), options, attrs);
    }

    @Override
    public DirectoryStream<Path> newDirectoryStream(Path dir, final DirectoryStream.Filter<? super Path> filter)
            throws IOException {
        DirectoryStream.Filter<Path> unwrapped = new DirectoryStream.Filter<Path>() {
            @Override
            public boolean accept(Path entry) throws IOException {
                return filter.accept(wrap(entry));
            }
        };
        return new ShimDirectoryStream(this, delegate.newDirectoryStream(unwrap(dir), unwrapped));
    }

    @Override
    public void createDirectory(Path dir, FileAttribute<?>... attrs) throws IOException {
        delegate.createDirectory(unwrap(dir), attrs);
    }

    @Override
    public void createSymbolicLink(Path link, Path target, FileAttribute<?>... attrs) throws IOException {
        delegate.createSymbolicLink(unwrap(link), unwrap(target), attrs);
    }

    @Override
    public void createLink(Path link, Path existing) throws IOException {
        delegate.createLink(unwrap(link), unwrap(existing));
    }

    @Override
    public void delete(Path path) throws IOException {
        delegate.delete(unwrap(path));
    }

    @Override
    public boolean deleteIfExists(Path path) throws IOException {
        return delegate.deleteIfExists(unwrap(path));
    }

    @Override
    public Path readSymbolicLink(Path link) throws IOException {
        return wrap(delegate.readSymbolicLink(unwrap(link)));
    }

    @Override
    public void copy(Path source, Path target, CopyOption... options) throws IOException {
        delegate.copy(unwrap(source), unwrap(target), options);
    }

    @Override
    public void move(Path source, Path target, CopyOption... options) throws IOException {
        delegate.move(unwrap(source), unwrap(target), options);
    }

    @Override
    public boolean isSameFile(Path path, Path path2) throws IOException {
        return delegate.isSameFile(unwrap(path), unwrap(path2));
    }

    @Override
    public boolean isHidden(Path path) throws IOException {
        return delegate.isHidden(unwrap(path));
    }

    @Override
    public FileStore getFileStore(Path path) throws IOException {
        Path p = unwrap(path);
        try {
            return delegate.getFileStore(p);
        } catch (NoSuchFileException missing) {
            throw missing;
        } catch (FileSystemException denied) {
            // The platform resolves the final path (GetFinalPathNameByHandle), which an
            // AppContainer is denied on the virtual drive (AccessDeniedException; Java 8u51:
            // "not a subdirectory of the root directory"); the folder itself is readable.
            BasicFileAttributes attrs;
            try {
                attrs = delegate.readAttributes(p, BasicFileAttributes.class);
            } catch (IOException e) {
                throw denied;
            }
            Path abs = p.toAbsolutePath();
            Path dir = attrs.isDirectory() ? abs : abs.getParent();
            Path root = abs.getRoot();
            if (dir == null || root == null) {
                throw denied;
            }
            if (DEBUG) {
                System.err.println("[hermesclient.nio] file store of " + p + " answered from " + dir + ": " + denied);
            }
            // Not `dir.toFile()`: `dir` is a platform path and this provider is the default.
            return new DriveFileStore(new File(dir.toString()), root.toString());
        }
    }

    @Override
    public <V extends FileAttributeView> V getFileAttributeView(Path path, Class<V> type, LinkOption... options) {
        return delegate.getFileAttributeView(unwrap(path), type, options);
    }

    @Override
    public <A extends BasicFileAttributes> A readAttributes(Path path, Class<A> type, LinkOption... options)
            throws IOException {
        return delegate.readAttributes(unwrap(path), type, options);
    }

    @Override
    public Map<String, Object> readAttributes(Path path, String attributes, LinkOption... options)
            throws IOException {
        return delegate.readAttributes(unwrap(path), attributes, options);
    }

    @Override
    public void setAttribute(Path path, String attribute, Object value, LinkOption... options) throws IOException {
        delegate.setAttribute(unwrap(path), attribute, value, options);
    }
}
