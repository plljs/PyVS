package jensen.poem.core.model

import org.junit.Assert.*
import org.junit.Test

class SseFramerTest {
    @Test fun multilineEventsIgnoreCommentsAndFlushAtEof() {
        val framer = SseFramer()
        assertNull(framer.feed(": keepalive"))
        assertNull(framer.feed("event: message"))
        assertNull(framer.feed("data: first"))
        assertNull(framer.feed("data:  second"))
        assertEquals("first\n second", framer.feed(""))
        assertNull(framer.feed(""))
        framer.feed("data: last")
        assertEquals("last", framer.flush())
        assertNull(framer.flush())
    }

    @Test fun emptyDataFieldIsAnEvent() {
        val framer = SseFramer()
        framer.feed("data")
        assertEquals("", framer.feed(""))
        assertFalse(SseFramer.isData("database: value"))
    }

    @Test fun keepaliveHasFinitePatienceAndDataResetsIt() {
        var time = 0L
        val watch = SseStallWatch(1000) { time }
        time = 1999
        assertNull(watch.stalled())
        watch.onData()
        time = 3998
        assertNull(watch.stalled())
        time = 3999
        assertNotNull(watch.stalled())
        val unlimited = SseStallWatch(0) { time }
        time = Long.MAX_VALUE / 2
        assertNull(unlimited.stalled())
    }
}
