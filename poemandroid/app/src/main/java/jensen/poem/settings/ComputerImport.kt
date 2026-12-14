package jensen.poem.settings

import jensen.poem.core.model.ListedModel
import jensen.poem.core.model.ModelRole
import jensen.poem.happy.link.SyncProfile
import jensen.poem.happy.link.supportsApiSync

/** 把电脑同步来的供应商导入成手机本地(ProviderStore)的独立拷贝。 */
object ComputerImport {
    data class Result(val added: Int, val updated: Int, val skipped: Int, val rejectedKeys: Int = 0) {
        val total: Int get() = added + updated
    }

    /** 协议里的 kind 到接口类型;拿不准按 OpenAI 兼容。 */
    fun kindOf(kind: String): ProviderConfig.Kind = when (kind.trim().lowercase()) {
        "anthropic" -> ProviderConfig.Kind.Anthropic
        "gemini" -> ProviderConfig.Kind.Gemini
        "openai-responses" -> ProviderConfig.Kind.OpenAiResponses
        else -> ProviderConfig.Kind.OpenAiCompat
    }

    /**
     * 按 name+baseUrl 去重:本地已有同名同地址的(自己填 Key 的那种)就更新它的 Key 和模型列表,否则新增。
     * 缺地址的跳过;电脑那边 Key 为空时不动本地已有的 Key。主模型还没选时,用电脑激活的那个供应商的模型当主模型。
     */
    fun import(store: ProviderStore, profiles: List<SyncProfile>, activeId: String? = null): Result {
        var added = 0
        var updated = 0
        var skipped = 0
        var rejected = 0
        var activeTarget: Pair<Provider, String>? = null
        for (profile in profiles) {
            if (!profile.supportsApiSync) { skipped++; continue }
            val url = profile.baseUrl.trim()
            if (url.isEmpty()) { skipped++; continue }
            val name = profile.name.trim().ifEmpty { ProviderConnection.nameForUrl(url) }
            val existing = store.providers.value.firstOrNull {
                it.signIn == null && it.kind != ProviderConfig.Kind.ChatGpt && it.kind != ProviderConfig.Kind.Xai &&
                    it.name.trim() == name && ProviderConnection.normalizeUrl(it.baseUrl) == ProviderConnection.normalizeUrl(url)
            }
            val kind = existing?.kind ?: kindOf(profile.kind)
            val ids = (profile.models + profile.model).filter { it.isNotBlank() }.distinct()
            val old = existing?.models.orEmpty().associateBy { it.id }
            val models = ids.map { old[it] ?: ListedModel(it) }
            // KEY_RULE: a synced key that is not valid is never written to disk; the provider imports without it.
            val key = profile.apiKey.takeIf { it.isNotEmpty() }
            val rejectedKey = key != null && !ApiKeyRule.isValidField(key)
            if (rejectedKey) rejected++
            val p = store.connect(name, kind, url, key?.takeIf { ApiKeyRule.isValidField(it) }, models)
            if (existing == null) added++ else updated++
            if (profile.id == activeId && profile.model.isNotBlank()) activeTarget = p to profile.model
        }
        if (store.roles.value.main == null) activeTarget?.let { (p, model) ->
            store.use(ModelRole.Main, p.id, model, ModelOptions.ofProvider(p, store.list()).firstOrNull { it.id == model }?.capabilities ?: ModelOptions.baseOf(p))
        }
        return Result(added, updated, skipped, rejected)
    }
}
