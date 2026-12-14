package jensen.poem.computer

import android.content.SharedPreferences
import jensen.poem.happy.link.ComputerModelPick
import jensen.poem.happy.link.SyncPayload
import jensen.poem.happy.link.SyncProfile
import jensen.poem.happy.link.supportsApiSync
import jensen.poem.settings.ApiKeyRule
import jensen.poem.settings.KeyCipher
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import java.util.Base64

/** 上一次从电脑拉取的结果,界面据此显示"未同步/同步失败/密钥不匹配"。 */
enum class ModelSyncStatus { Idle, Syncing, Synced, NotSynced, Failed, KeyMismatch, NoAccount }

/**
 * "电脑"对话的模型设置(与手机本地的 ProviderStore 完全独立)。
 * [synced] 是电脑最近一次同步来的原样内容(只读缓存);[profiles] 是"电脑模式"自己的一份可编辑设置,
 * 明确导入缓存或在同步时指定导入才更新它(第一次拉到数据时自动种一次);
 * [selections] 按账号记住选了哪个 profileId+model(没选 = 用电脑当前激活的配置)。
 */
data class ComputerModelsState(
    val status: ModelSyncStatus = ModelSyncStatus.Idle,
    val synced: SyncPayload? = null,
    val syncedAt: Long = 0,
    val profiles: List<SyncProfile> = emptyList(),
    val initialised: Boolean = false,
    val selections: Map<String, ComputerModelPick> = emptyMap(),
) {
    fun selectionFor(accountKey: String?): ComputerModelPick? =
        accountKey?.let { selections[it] }?.takeIf { pick -> profiles.any { it.id == pick.profileId } }

    /** 电脑上当前激活的供应商(没选时"电脑"对话实际用的)。 */
    val computerActive: SyncProfile? get() = synced?.let { s -> s.profiles.firstOrNull { it.id == s.activeProfileId } ?: s.profiles.firstOrNull() }
}

@Serializable
private data class Persisted(
    val synced: SyncPayload? = null,
    val syncedAt: Long = 0,
    val profiles: List<SyncProfile> = emptyList(),
    val initialised: Boolean = false,
    val selections: Map<String, ComputerModelPick> = emptyMap(),
)

/**
 * 手机本地的"电脑供应商"表。整份 JSON(含 API Key)用 [KeyCipher] 加密后才落盘;读不出来(密钥库被清)就当没有。
 * [load]/[save] 读写那一段密文文本,便于单测。
 */
class ComputerModelsStore(private val load: () -> String?, private val save: (String) -> Unit, private val cipher: KeyCipher) {
    private val json = Json { ignoreUnknownKeys = true }
    private val flow = MutableStateFlow(read())
    val state: StateFlow<ComputerModelsState> = flow.asStateFlow()

    private fun read(): ComputerModelsState {
        val sealed = load() ?: return ComputerModelsState()
        return runCatching {
            val p = json.decodeFromString(Persisted.serializer(), cipher.decrypt(Base64.getDecoder().decode(sealed)).toString(Charsets.UTF_8))
            ComputerModelsState(ModelSyncStatus.Idle, p.synced?.apiOnly(), p.syncedAt, p.profiles.filter { it.supportsApiSync }, p.initialised, p.selections)
        }.getOrDefault(ComputerModelsState())
    }

    @Synchronized
    private fun update(change: (ComputerModelsState) -> ComputerModelsState) {
        val next = change(flow.value)
        val text = json.encodeToString(Persisted.serializer(), Persisted(next.synced, next.syncedAt, next.profiles, next.initialised, next.selections))
        save(Base64.getEncoder().encodeToString(cipher.encrypt(text.toByteArray(Charsets.UTF_8))))
        // A failed encryption/save must leave the published model table unchanged.
        flow.value = next
    }

    @Synchronized
    fun setStatus(status: ModelSyncStatus) {
        flow.value = flow.value.copy(status = status)
    }

    /** 更新缓存;初次同步种入模型,明确 [importProfiles] 时合并导入,其他同步保留手机编辑。 */
    fun onSynced(incoming: SyncPayload, now: Long, importProfiles: Boolean = false) = update { s ->
        val payload = incoming.apiOnly()
        val seeded = !s.initialised
        s.copy(
            status = ModelSyncStatus.Synced, synced = payload, syncedAt = now,
            profiles = when {
                importProfiles -> importedProfiles(payload, s.profiles)
                seeded -> payload.profiles
                else -> s.profiles
            },
            initialised = true,
        )
    }

    /** 用户点"从电脑同步":把缓存里的电脑供应商按 id 导入"电脑模式"这份(同 id 的更新,手机上自己加的留着)。返回导入几个。 */
    @Synchronized
    fun importFromSynced(): Int {
        val synced = flow.value.synced ?: return 0
        update { s ->
            s.copy(profiles = importedProfiles(synced, s.profiles), initialised = true)
        }
        return synced.profiles.size
    }

    private fun importedProfiles(payload: SyncPayload, current: List<SyncProfile>): List<SyncProfile> {
        val ids = payload.profiles.map { it.id }.toSet()
        return payload.profiles + current.filter { it.id !in ids }
    }

    /** 新增或按 id 替换一个供应商;apiKey 为空表示沿用旧的 Key。电脑不认识的 extra 原样保留。 */
    fun saveProfile(profile: SyncProfile) = update { s ->
        require(profile.supportsApiSync) { "Only API profiles can be used on desktop" }
        val old = s.profiles.firstOrNull { it.id == profile.id }
        // KEY_RULE: an invalid key is a hard reject; the profile keeps its previous key and nothing invalid is saved.
        val keyOk = profile.apiKey.isEmpty() || ApiKeyRule.isValidField(profile.apiKey)
        val safe = if (keyOk) profile else profile.copy(apiKey = "")
        val merged = safe.copy(
            apiKey = safe.apiKey.ifEmpty { old?.apiKey.orEmpty() },
            extra = profile.extra ?: old?.extra,
        )
        s.copy(profiles = if (old == null) s.profiles + merged else s.profiles.map { if (it.id == merged.id) merged else it }, initialised = true)
    }

    fun removeProfile(id: String) = update { s ->
        s.copy(profiles = s.profiles.filterNot { it.id == id }, selections = s.selections.filterValues { it.profileId != id }, initialised = true)
    }

    /** 记下这个账号选的 [pick];null 回到"电脑当前激活的配置"。 */
    fun select(accountKey: String, pick: ComputerModelPick?) = update { s ->
        s.copy(selections = if (pick == null) s.selections - accountKey else s.selections + (accountKey to pick))
    }

    private fun SyncPayload.apiOnly(): SyncPayload {
        // KEY_RULE: a synced key that is not valid is dropped (blank), never cached or sent.
        val allowed = profiles.filter { it.supportsApiSync }.map { p ->
            if (p.apiKey.isEmpty() || ApiKeyRule.isValidField(p.apiKey)) p else p.copy(apiKey = "")
        }
        return copy(profiles = allowed, activeProfileId = activeProfileId?.takeIf { id -> allowed.any { it.id == id } })
    }

    companion object {
        fun of(prefs: SharedPreferences, cipher: KeyCipher) =
            ComputerModelsStore({ prefs.getString("state", null) }, { prefs.edit().putString("state", it).apply() }, cipher)

        fun inMemory() = ComputerModelsStore({ null }, {}, object : KeyCipher {
            override fun encrypt(plain: ByteArray) = plain
            override fun decrypt(data: ByteArray) = data
        })
    }
}
