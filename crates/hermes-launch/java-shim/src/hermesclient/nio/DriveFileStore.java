package hermesclient.nio;

import java.io.File;
import java.io.IOException;
import java.nio.file.FileStore;
import java.nio.file.attribute.BasicFileAttributeView;
import java.nio.file.attribute.DosFileAttributeView;
import java.nio.file.attribute.FileAttributeView;
import java.nio.file.attribute.FileStoreAttributeView;

/**
 * File store answered without resolving the volume, for folders on the launcher's virtual
 * drive.
 *
 * <p>The platform's {@code getFileStore} resolves the final path of the file
 * ({@code GetFinalPathNameByHandle}), which an AppContainer is denied on a
 * {@code DefineDosDevice} drive ({@code AccessDeniedException}), although the folder itself
 * is readable. Space figures come from {@code GetDiskFreeSpaceEx} on the folder itself
 * ({@link File#getTotalSpace()} and friends), which works there.
 */
final class DriveFileStore extends FileStore {
    private final File dir;
    private final String name;

    DriveFileStore(File dir, String name) {
        this.dir = dir;
        this.name = name;
    }

    @Override
    public String name() {
        return name;
    }

    @Override
    public String type() {
        return "unknown";
    }

    @Override
    public boolean isReadOnly() {
        return false;
    }

    @Override
    public long getTotalSpace() throws IOException {
        return dir.getTotalSpace();
    }

    @Override
    public long getUsableSpace() throws IOException {
        return dir.getUsableSpace();
    }

    @Override
    public long getUnallocatedSpace() throws IOException {
        return dir.getFreeSpace();
    }

    @Override
    public boolean supportsFileAttributeView(Class<? extends FileAttributeView> type) {
        return type == BasicFileAttributeView.class || type == DosFileAttributeView.class;
    }

    @Override
    public boolean supportsFileAttributeView(String viewName) {
        return "basic".equals(viewName) || "dos".equals(viewName);
    }

    @Override
    public <V extends FileStoreAttributeView> V getFileStoreAttributeView(Class<V> type) {
        if (type == null) {
            throw new NullPointerException();
        }
        return null;
    }

    @Override
    public Object getAttribute(String attribute) throws IOException {
        if ("totalSpace".equals(attribute)) {
            return getTotalSpace();
        }
        if ("usableSpace".equals(attribute)) {
            return getUsableSpace();
        }
        if ("unallocatedSpace".equals(attribute)) {
            return getUnallocatedSpace();
        }
        throw new UnsupportedOperationException("'" + attribute + "' not recognized");
    }

    @Override
    public String toString() {
        return name + " (" + dir + ")";
    }
}
