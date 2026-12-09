package hermesclient.nio;

import java.io.File;
import java.io.IOException;
import java.net.URI;
import java.nio.file.FileSystem;
import java.nio.file.FileSystemException;
import java.nio.file.LinkOption;
import java.nio.file.NoSuchFileException;
import java.nio.file.Path;
import java.nio.file.WatchEvent;
import java.nio.file.WatchKey;
import java.nio.file.WatchService;
import java.util.Iterator;

/** A platform path seen through {@link ShimFileSystem}. */
final class ShimPath implements Path {
    final ShimFileSystem fs;
    final Path delegate;

    ShimPath(ShimFileSystem fs, Path delegate) {
        this.fs = fs;
        this.delegate = delegate;
    }

    private Path wrap(Path p) {
        return fs.provider.wrap(p);
    }

    private Path unwrap(Path p) {
        return fs.provider.unwrap(p);
    }

    @Override
    public FileSystem getFileSystem() {
        return fs;
    }

    @Override
    public boolean isAbsolute() {
        return delegate.isAbsolute();
    }

    @Override
    public Path getRoot() {
        return wrap(delegate.getRoot());
    }

    @Override
    public Path getFileName() {
        return wrap(delegate.getFileName());
    }

    @Override
    public Path getParent() {
        return wrap(delegate.getParent());
    }

    @Override
    public int getNameCount() {
        return delegate.getNameCount();
    }

    @Override
    public Path getName(int index) {
        return wrap(delegate.getName(index));
    }

    @Override
    public Path subpath(int beginIndex, int endIndex) {
        return wrap(delegate.subpath(beginIndex, endIndex));
    }

    @Override
    public boolean startsWith(Path other) {
        return delegate.startsWith(unwrap(other));
    }

    @Override
    public boolean startsWith(String other) {
        return delegate.startsWith(other);
    }

    @Override
    public boolean endsWith(Path other) {
        return delegate.endsWith(unwrap(other));
    }

    @Override
    public boolean endsWith(String other) {
        return delegate.endsWith(other);
    }

    @Override
    public Path normalize() {
        return wrap(delegate.normalize());
    }

    @Override
    public Path resolve(Path other) {
        return wrap(delegate.resolve(unwrap(other)));
    }

    @Override
    public Path resolve(String other) {
        return wrap(delegate.resolve(other));
    }

    @Override
    public Path resolveSibling(Path other) {
        return wrap(delegate.resolveSibling(unwrap(other)));
    }

    @Override
    public Path resolveSibling(String other) {
        return wrap(delegate.resolveSibling(other));
    }

    @Override
    public Path relativize(Path other) {
        return wrap(delegate.relativize(unwrap(other)));
    }

    @Override
    public URI toUri() {
        return delegate.toUri();
    }

    @Override
    public Path toAbsolutePath() {
        return wrap(delegate.toAbsolutePath());
    }

    /**
     * The platform's real path, kept on the launcher's virtual drive (see {@link DriveMap}).
     *
     * <ul>
     *   <li>A host path inside a drive's folder is resolved through the drive: on the host path
     *       the JDK lists every ancestor ({@code C:\Users\<user>}), which the AppContainer may
     *       not do ({@code AccessDeniedException}).
     *   <li>A host result (the JDK returns the final path when a component is a reparse point)
     *       is translated back to the drive.
     *   <li>When following links fails on the drive (the final path of a reparse point is
     *       denied to the AppContainer), the path is resolved without following them: still
     *       canonical (real case, no {@code .}/{@code ..}), and on the drive.
     * </ul>
     */
    @Override
    public Path toRealPath(LinkOption... options) throws IOException {
        DriveMap drives = fs.provider.drives;
        if (drives.isEmpty()) {
            return wrap(delegate.toRealPath(options));
        }
        Path abs = delegate.toAbsolutePath();
        Path onDrive = drives.toDrive(abs, delegate.getFileSystem());
        Path target = onDrive != null ? onDrive : abs;
        Path real;
        try {
            real = target.toRealPath(options);
        } catch (NoSuchFileException missing) {
            throw missing;
        } catch (FileSystemException failed) {
            if (!drives.onDrive(target) || !followsLinks(options)) {
                throw failed;
            }
            try {
                real = target.toRealPath(LinkOption.NOFOLLOW_LINKS);
            } catch (IOException ignored) {
                throw failed;
            }
            if (WritableAccessProvider.DEBUG) {
                System.err.println("[hermesclient.nio] real path of " + target + " resolved without links: " + failed);
            }
        }
        Path back = drives.toDrive(real, delegate.getFileSystem());
        return wrap(back != null ? back : real);
    }

    private static boolean followsLinks(LinkOption... options) {
        for (LinkOption o : options) {
            if (o == LinkOption.NOFOLLOW_LINKS) {
                return false;
            }
        }
        return true;
    }

    @Override
    public File toFile() {
        // Not `delegate.toFile()`: on JDK 11+ that default method refuses paths whose
        // file system is not `FileSystems.getDefault()` (which is now ours).
        return new File(delegate.toString());
    }

    @Override
    public WatchKey register(WatchService watcher, WatchEvent.Kind<?>[] events, WatchEvent.Modifier... modifiers)
            throws IOException {
        if (watcher instanceof ShimWatchService) {
            ShimWatchService w = (ShimWatchService) watcher;
            return w.keyFor(delegate.register(w.delegate, events, modifiers));
        }
        return delegate.register(watcher, events, modifiers);
    }

    @Override
    public WatchKey register(WatchService watcher, WatchEvent.Kind<?>... events) throws IOException {
        return register(watcher, events, new WatchEvent.Modifier[0]);
    }

    @Override
    public Iterator<Path> iterator() {
        final Iterator<Path> it = delegate.iterator();
        return new Iterator<Path>() {
            @Override
            public boolean hasNext() {
                return it.hasNext();
            }

            @Override
            public Path next() {
                return wrap(it.next());
            }

            @Override
            public void remove() {
                throw new UnsupportedOperationException();
            }
        };
    }

    @Override
    public int compareTo(Path other) {
        return delegate.compareTo(unwrap(other));
    }

    @Override
    public boolean equals(Object other) {
        return other instanceof ShimPath && delegate.equals(((ShimPath) other).delegate);
    }

    @Override
    public int hashCode() {
        return delegate.hashCode();
    }

    @Override
    public String toString() {
        return delegate.toString();
    }
}
