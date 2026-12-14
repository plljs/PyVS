package jensen.poem.core.device.shell

import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

/** Local platform fake; no device, commands, real permissions or keys are used. */
@OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
class AdbUnpairCleanupTest {
    private class Platform : BuiltinShellPlatform {
        val helper = MutableStateFlow<Any?>("fixture-helper")
        var pairedFlag = true
        var usb = false
        var forgetError: Exception? = IOException("fixture key deletion denied")
        var forgets = 0
        var stops = 0
        var launches = 0
        var pairs = 0
        override fun paired() = pairedFlag
        override fun setPaired(paired: Boolean) { pairedFlag = paired }
        override fun wirelessDebugging() = true
        override fun wifiConnected() = true
        override suspend fun findPairingPort(timeoutMs: Long): Int? = null
        override fun pair(port: Int, code: String) { pairs++ }
        override suspend fun launchHelper() { launches++; helper.value = "fixture-restarted" }
        override fun stopHelper() { stops++; helper.value = null }
        override fun forget() { forgets++; forgetError?.let { throw it } }
        override fun usbStarted() = usb
        override fun setUsbStarted(on: Boolean) { usb = on }
    }

    private fun TestScope.engine(platform: Platform) = BuiltinShellEngine(platform, platform.helper,
        backgroundScope, StandardTestDispatcher(testScheduler), graceMs = 1, handoffTimeoutMs = 1)

    @Test fun failedCleanupReportsFailureAndDoesNotRestartTheHelper() = runTest {
        val platform = Platform()
        val engine = engine(platform)
        engine.start()
        runCurrent()
        assertNull(runCatching { engine.unpair() }.exceptionOrNull())
        runCurrent()
        advanceTimeBy(120_000)
        runCurrent()
        engine.need()
        runCurrent()
        assertEquals(BuiltinShellStatus.Failed(BuiltinShellFailure.Unknown), engine.status.value)
        assertNotNull(engine.lastError)
        assertFalse(platform.pairedFlag)
        assertFalse(platform.usb)
        assertEquals(0, platform.launches)
        assertEquals(1, platform.forgets)
    }

    @Test fun retryAfterFailedCleanupRetriesDeletionInsteadOfConnecting() = runTest {
        val platform = Platform()
        val engine = engine(platform)
        runCatching { engine.unpair() }
        platform.forgetError = null
        engine.retry()
        runCurrent()
        assertEquals(2, platform.forgets)
        assertEquals(0, platform.launches)
        assertEquals(BuiltinShellStatus.NotPaired, engine.status.value)
        assertNull(engine.lastError)
    }

    @Test fun aRepeatedCleanupFailureStaysVisibleAfterRetryAndHelperFlowUpdates() = runTest {
        val platform = Platform()
        val engine = engine(platform)
        engine.start()
        runCurrent()
        runCatching { engine.unpair() }
        assertNull(runCatching { engine.retry() }.exceptionOrNull())
        runCurrent()
        advanceTimeBy(120_000)
        runCurrent()
        assertEquals(2, platform.forgets)
        assertEquals(BuiltinShellStatus.Failed(BuiltinShellFailure.Unknown), engine.status.value)
        assertEquals(0, platform.launches)
    }

    @Test fun successfulCleanupStillStopsAndForgetsTheHelper() = runTest {
        val platform = Platform().apply { forgetError = null }
        val engine = engine(platform)
        engine.start()
        runCurrent()
        engine.unpair()
        runCurrent()
        assertFalse(engine.paired)
        assertNull(platform.helper.value)
        assertEquals(1, platform.stops)
        assertEquals(1, platform.forgets)
        assertEquals(0, platform.launches)
        assertEquals(BuiltinShellStatus.NotPaired, engine.status.value)
    }

    @Test fun cancellationDuringCleanupPropagatesAndDoesNotClaimSuccess() = runTest {
        val platform = Platform().apply { forgetError = CancellationException("fixture cancellation") }
        val engine = engine(platform)
        engine.start()
        runCurrent()
        assertTrue(runCatching { engine.unpair() }.exceptionOrNull() is CancellationException)
        runCurrent()
        assertFalse(engine.paired)
        assertNotEquals(BuiltinShellStatus.NotPaired, engine.status.value)
        platform.forgetError = null
        engine.retry()
        assertEquals(2, platform.forgets)
        assertEquals(BuiltinShellStatus.NotPaired, engine.status.value)
    }

    @Test fun pairingCannotBypassAnUnfinishedCleanup() = runTest {
        val platform = Platform()
        val engine = engine(platform)
        engine.unpair()
        engine.startPairing("000000", 37000)
        assertEquals(2, platform.forgets)
        assertEquals(0, platform.pairs)
        assertEquals(0, platform.launches)
        assertEquals(BuiltinShellStatus.Failed(BuiltinShellFailure.Unknown), engine.status.value)
    }

    @Test fun pairingCanContinueNormallyAfterTheCleanupRetrySucceeds() = runTest {
        val platform = Platform()
        val engine = engine(platform)
        engine.unpair()
        platform.forgetError = null
        engine.startPairing("000000", 37000)
        assertEquals(2, platform.forgets)
        assertEquals(1, platform.pairs)
        assertEquals(1, platform.launches)
        assertTrue(engine.paired)
        assertEquals(BuiltinShellStatus.Running, engine.status.value)
    }

    @Test fun aLateHelperEventCannotHideAnUnfinishedCleanup() = runTest {
        val platform = Platform()
        val engine = engine(platform)
        engine.start()
        runCurrent()
        engine.unpair()
        platform.helper.value = "fixture-late-helper"
        runCurrent()
        assertEquals(BuiltinShellStatus.Failed(BuiltinShellFailure.Unknown), engine.status.value)
        assertEquals(HelperRestart.None, engine.restart)
        assertEquals(0, platform.launches)
        platform.forgetError = null
        engine.retry()
        runCurrent()
        assertNull(platform.helper.value)
        assertEquals(BuiltinShellStatus.NotPaired, engine.status.value)
    }
}
