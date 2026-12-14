package jensen.poem.happy.link

/** Official account credentials are local to the phone until desktop login is supported. */
val SyncProfile.supportsApiSync: Boolean
    get() = kind.trim().lowercase() in setOf("openai-compat", "openai", "anthropic", "gemini", "openai-responses") &&
        listOf("signIn", "sign_in", "authMode", "auth_mode", "authType", "auth_type").none { key ->
            val mode = (extra?.get(key) as? kotlinx.serialization.json.JsonPrimitive)?.content?.lowercase()
            mode != null && mode !in setOf("", "null", "api", "api_key", "apikey")
        }
