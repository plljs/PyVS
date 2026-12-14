package jensen.poem.cap.phone.shell

import java.lang.reflect.InvocationTargetException
import org.junit.Assert.*
import org.junit.Test

class ProviderCallAbiTest {
    class Extras(val nonce: String)
    class Caller(val uid: Int, val packageName: String)
    data class Recorded(val packageName: String?, val tag: String?, val caller: Caller?,
        val authority: String, val method: String, val arg: String?, val extras: Extras)

    class Provider29 {
        var received: Recorded? = null
        fun call(pkg: String, authority: String, method: String, arg: String?, extras: Extras): Any {
            received = Recorded(pkg, null, null, authority, method, arg, extras)
            return extras
        }
    }
    class Provider30 {
        var received: Recorded? = null
        fun call(pkg: String, tag: String?, authority: String, method: String, arg: String?, extras: Extras): Any {
            received = Recorded(pkg, tag, null, authority, method, arg, extras)
            return extras
        }
    }
    class Provider31 {
        var received: Recorded? = null
        fun call(caller: Caller, authority: String, method: String, arg: String?, extras: Extras): Any {
            received = Recorded(null, null, caller, authority, method, arg, extras)
            return extras
        }
    }
    class WrongOverload {
        var calls = 0
        fun call(authority: String, method: String, extras: Extras): Any {
            calls++
            return extras
        }
    }
    class RejectingProvider {
        var modernCalls = 0
        var legacyCalls = 0
        fun call(caller: Caller, authority: String, method: String, arg: String?, extras: Extras): Any {
            modernCalls++
            throw SecurityException("Rejected synthetic caller")
        }
        fun call(pkg: String, authority: String, method: String, arg: String?, extras: Extras): Any {
            legacyCalls++
            return extras
        }
    }
    private val extras = Extras("synthetic-test-nonce")
    private val caller = Caller(2000, "com.android.shell")
    private var factories = 0
    private fun invoke(provider: Any, sdk: Int): Any? =
        ProviderCallAbi.call(provider, sdk, caller.packageName, "jensen.poem.helper", "attach", extras) {
            factories++
            caller
        }

    @Test fun android10UsesCallingPackageAndFiveArguments() {
        val provider = Provider29()
        assertSame(extras, invoke(provider, 29))
        assertEquals(Recorded(caller.packageName, null, null, "jensen.poem.helper", "attach", null, extras), provider.received)
        assertEquals(0, factories)
    }
    @Test fun android11InsertsAnEmptyAttributionTagBeforeAuthority() {
        val provider = Provider30()
        assertSame(extras, invoke(provider, 30))
        assertEquals(Recorded(caller.packageName, null, null, "jensen.poem.helper", "attach", null, extras), provider.received)
        assertEquals(0, factories)
    }
    @Test fun android12PassesTheConstructedAttributionWithoutChangingPayload() {
        val provider = Provider31()
        assertSame(extras, invoke(provider, 31))
        assertEquals(Recorded(null, null, caller, "jensen.poem.helper", "attach", null, extras), provider.received)
        assertEquals(1, factories)
    }
    @Test fun laterSystemsRetainTheAttributionSignature() {
        val provider = Provider31()
        invoke(provider, 36)
        assertSame(caller, provider.received?.caller)
        assertEquals(1, factories)
    }
    @Test fun anUnknownOverloadIsNeverUsedAsFallback() {
        val provider = WrongOverload()
        assertThrows(NoSuchMethodException::class.java) { invoke(provider, 29) }
        assertEquals(0, provider.calls)
        assertEquals(0, factories)
    }
    @Test fun aRejectedModernCallNeverRetriesAnOlderCallerIdentity() {
        val provider = RejectingProvider()
        val failure = assertThrows(InvocationTargetException::class.java) { invoke(provider, 31) }
        assertTrue(failure.targetException is SecurityException)
        assertEquals(1, provider.modernCalls)
        assertEquals(0, provider.legacyCalls)
    }
    @Test fun attributionConstructionFailureDoesNotInvokeTheProvider() {
        val provider = Provider31()
        val original = IllegalStateException("Synthetic attribution failure")
        val failure = assertThrows(IllegalStateException::class.java) {
            ProviderCallAbi.call(provider, 31, caller.packageName, "jensen.poem.helper", "attach", extras) {
                throw original
            }
        }
        assertSame(original, failure)
        assertNull(provider.received)
    }
    @Test fun aPlatformSignatureMismatchDoesNotTryAnotherVersion() {
        val provider = Provider29()
        assertThrows(NoSuchMethodException::class.java) { invoke(provider, 30) }
        assertNull(provider.received)
        assertEquals(0, factories)
    }
}
