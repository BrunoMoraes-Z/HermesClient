package hermesclient.broker;

import java.io.ByteArrayInputStream;
import java.io.InputStream;
import java.io.OutputStream;

/** What {@link Hook#start} returns for a request the launcher took over: already exited with 0. */
final class FinishedProcess extends Process {
    @Override
    public OutputStream getOutputStream() {
        return new OutputStream() {
            @Override
            public void write(int b) {
                // Discarded.
            }
        };
    }

    @Override
    public InputStream getInputStream() {
        return new ByteArrayInputStream(new byte[0]);
    }

    @Override
    public InputStream getErrorStream() {
        return new ByteArrayInputStream(new byte[0]);
    }

    @Override
    public int waitFor() {
        return 0;
    }

    @Override
    public int exitValue() {
        return 0;
    }

    @Override
    public void destroy() {
        // Nothing runs.
    }
}
