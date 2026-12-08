package hermesclient.nio;

import java.io.IOException;
import java.nio.file.DirectoryStream;
import java.nio.file.Path;
import java.util.Iterator;

/** Directory listing whose entries are {@link ShimPath}s. */
final class ShimDirectoryStream implements DirectoryStream<Path> {
    private final WritableAccessProvider provider;
    private final DirectoryStream<Path> delegate;

    ShimDirectoryStream(WritableAccessProvider provider, DirectoryStream<Path> delegate) {
        this.provider = provider;
        this.delegate = delegate;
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
                return provider.wrap(it.next());
            }

            @Override
            public void remove() {
                it.remove();
            }
        };
    }

    @Override
    public void close() throws IOException {
        delegate.close();
    }
}
