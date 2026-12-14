package jensen.poem.happy.link

import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.*
import org.junit.Test

class ApiSyncPolicyTest {
    @Test fun onlyApiProfilesAreEligible() {
        for (kind in listOf("openai-compat", "anthropic", "gemini", "openai-responses")) {
            assertTrue(SyncProfile("p", kind = kind).supportsApiSync)
        }
        for (kind in listOf("chatgpt", "xai", "oauth", "unknown")) {
            assertFalse(SyncProfile("p", kind = kind, apiKey = "fake-token").supportsApiSync)
        }
    }

    @Test fun accountModeCannotMasqueradeAsAnApiKey() {
        for (field in listOf("authMode", "auth_mode", "signIn", "authType", "auth_type", "sign_in")) {
            val extra = buildJsonObject { put(field, "oauth") }
            assertFalse(SyncProfile("p", extra = extra).supportsApiSync)
        }
        assertTrue(SyncProfile("p", extra = buildJsonObject { put("authMode", "api_key") }).supportsApiSync)
    }
}
