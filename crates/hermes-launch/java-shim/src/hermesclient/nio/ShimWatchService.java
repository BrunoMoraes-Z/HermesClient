package hermesclient.nio;

import java.io.IOException;
import java.nio.file.Path;
import java.nio.file.WatchEvent;
import java.nio.file.WatchKey;
import java.nio.file.WatchService;
import java.nio.file.Watchable;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.TimeUnit;

/**
 * Platform watch service whose keys report {@link ShimPath}s ({@code watchable()} and
 * event contexts), so they compare equal to the paths the caller registered.
 */
final class ShimWatchService implements WatchService {
    private final WritableAccessProvider provider;
    final WatchService delegate;
    private final ConcurrentHashMap<WatchKey, Key> keys = new ConcurrentHashMap<WatchKey, Key>();

    ShimWatchService(WritableAccessProvider provider, WatchService delegate) {
        this.provider = provider;
        this.delegate = delegate;
    }

    Key keyFor(WatchKey k) {
        if (k == null) {
            return null;
        }
        Key existing = keys.get(k);
        if (existing != null) {
            return existing;
        }
        Key created = new Key(k);
        existing = keys.putIfAbsent(k, created);
        return existing != null ? existing : created;
    }

    @Override
    public void close() throws IOException {
        keys.clear();
        delegate.close();
    }

    @Override
    public WatchKey poll() {
        return keyFor(delegate.poll());
    }

    @Override
    public WatchKey poll(long timeout, TimeUnit unit) throws InterruptedException {
        return keyFor(delegate.poll(timeout, unit));
    }

    @Override
    public WatchKey take() throws InterruptedException {
        return keyFor(delegate.take());
    }

    final class Key implements WatchKey {
        private final WatchKey key;

        Key(WatchKey key) {
            this.key = key;
        }

        @Override
        public boolean isValid() {
            return key.isValid();
        }

        @Override
        public List<WatchEvent<?>> pollEvents() {
            List<WatchEvent<?>> events = new ArrayList<WatchEvent<?>>();
            for (WatchEvent<?> e : key.pollEvents()) {
                events.add(e.context() instanceof Path ? new Event<Object>(e) : e);
            }
            return events;
        }

        @Override
        public boolean reset() {
            boolean valid = key.reset();
            if (!valid) {
                keys.remove(key);
            }
            return valid;
        }

        @Override
        public void cancel() {
            key.cancel();
            keys.remove(key);
        }

        @Override
        public Watchable watchable() {
            Watchable w = key.watchable();
            return w instanceof Path ? provider.wrap((Path) w) : w;
        }
    }

    private final class Event<T> implements WatchEvent<T> {
        private final WatchEvent<?> event;

        Event(WatchEvent<?> event) {
            this.event = event;
        }

        @Override
        @SuppressWarnings("unchecked")
        public Kind<T> kind() {
            return (Kind<T>) event.kind();
        }

        @Override
        public int count() {
            return event.count();
        }

        @Override
        @SuppressWarnings("unchecked")
        public T context() {
            return (T) provider.wrap((Path) event.context());
        }
    }
}
