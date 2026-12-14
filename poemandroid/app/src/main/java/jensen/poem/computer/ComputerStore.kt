package jensen.poem.computer

import android.content.SharedPreferences
import jensen.poem.happy.link.AgentConnectionCredentials
import jensen.poem.settings.KeyCipher
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.Json
import java.util.Base64

/** 一台已配对的电脑(Happy Agent)。名字和添加时间可以明文列出;凭据是密文,单独存放。 */
@Serializable
data class Computer(val id: String, val name: String, val addedAt: Long, val revoked: Boolean = false)

/**
 * 已配对电脑的本地存储:列表(不含密钥)和每台电脑的凭据(地址、设备令牌)分开放,
 * 凭据用 [cipher](Android 密钥库的 AES-GCM)加密后才写进 [prefs],明文令牌从不落盘。
 * 同一时刻打开的电脑是 [openId];没有配对过任何电脑时为 null。
 */
class ComputerStore(private val prefs: SharedPreferences, private val cipher: KeyCipher, private val cacheRoot: java.io.File? = null) {
    private fun cacheIdentity(account: jensen.poem.happy.link.RelayAccount) = account.server.trimEnd('/') + "\n" + account.secret
    internal fun cache(account: jensen.poem.happy.link.RelayAccount): jensen.poem.happy.link.RelayCache? {
        val root = cacheRoot ?: return null
        val lifetime = relayLifetime
        return EncryptedRelayCache(root, cipher, cacheIdentity(account)) { relayLifetime === lifetime }
    }
    private val json = Json { ignoreUnknownKeys = true }

    private var relayRevision = Any()
    @Volatile private var relayLifetime = Any()

    internal class RelaySnapshot internal constructor(
        val account: jensen.poem.happy.link.RelayAccount,
        internal val revision: Any,
        internal val lifetime: Any,
    )

    /** A login starts before an account exists; explicit saves/clears invalidate that attempt. */
    internal class RelayLoginSnapshot internal constructor(internal val lifetime: Any)

    @Synchronized
    internal fun captureRelayLogin(): RelayLoginSnapshot = RelayLoginSnapshot(relayLifetime)

    @Synchronized
    internal fun ownsRelayLogin(snapshot: RelayLoginSnapshot): Boolean = relayLifetime === snapshot.lifetime

    @Synchronized
    internal fun saveRelayAccountIfCurrentLogin(snapshot: RelayLoginSnapshot, account: jensen.poem.happy.link.RelayAccount): Boolean {
        if (!ownsRelayLogin(snapshot)) return false
        saveRelayAccount(account)
        return true
    }

    fun list(): List<Computer> = prefs.getString(LIST, null)
        ?.let { runCatching { json.decodeFromString(LIST_SER, it) }.getOrNull() }
        .orEmpty()

    val openId: String? get() = prefs.getString(OPEN, null)?.takeIf { id -> list().any { it.id == id } }

    fun open(id: String?) = prefs.edit().apply { if (id == null) remove(OPEN) else putString(OPEN, id) }.apply()

    /** 保存一台新配对的电脑并把它设为打开的那台;返回它。 */
    fun add(name: String, credentials: AgentConnectionCredentials, id: String, now: Long = System.currentTimeMillis()): Computer {
        val computer = Computer(id, name.ifBlank { "Computer" }, now)
        val sealed = cipher.encrypt(json.encodeToString(AgentConnectionCredentials.serializer(), credentials).toByteArray(Charsets.UTF_8))
        prefs.edit()
            .putString(LIST, json.encodeToString(LIST_SER, list().filterNot { it.id == id } + computer))
            .putString(CRED + id, Base64.getEncoder().encodeToString(sealed))
            .putString(OPEN, id)
            .apply()
        return computer
    }

    /** 这台电脑的凭据;没有、或密钥库里的钥匙已失效(换机恢复)时为 null,由界面请人重新配对。 */
    fun credentials(id: String): AgentConnectionCredentials? {
        val sealed = prefs.getString(CRED + id, null) ?: return null
        return runCatching {
            val plain = cipher.decrypt(Base64.getDecoder().decode(sealed))
            json.decodeFromString(AgentConnectionCredentials.serializer(), plain.toString(Charsets.UTF_8))
        }.getOrNull()
    }

    /** 电脑那边撤销了这台手机(401/403):留着名字,标成需要重新配对。 */
    fun markRevoked(id: String) {
        prefs.edit().putString(LIST, json.encodeToString(LIST_SER, list().map { if (it.id == id) it.copy(revoked = true) else it })).apply()
    }

    fun remove(id: String) {
        val rest = list().filterNot { it.id == id }
        val edit = prefs.edit().putString(LIST, json.encodeToString(LIST_SER, rest)).remove(CRED + id)
        // 删的是打开着的那台:换成剩下的第一台,一台不剩就没有打开的
        if (prefs.getString(OPEN, null) == id) {
            val next = rest.firstOrNull()?.id
            if (next == null) edit.remove(OPEN) else edit.putString(OPEN, next)
        }
        edit.apply()
    }

    /** 中继账号(手机在自建服务器上的身份):令牌和主密钥,和 V2 凭据一样用密钥库加密后才落盘。 */
    @Synchronized
    fun relayAccount(): jensen.poem.happy.link.RelayAccount? {
        val sealed = prefs.getString(RELAY, null) ?: return null
        return runCatching {
            val plain = cipher.decrypt(Base64.getDecoder().decode(sealed))
            json.decodeFromString(jensen.poem.happy.link.RelayAccount.serializer(), plain.toString(Charsets.UTF_8))
        }.getOrNull()?.let { it.copy(server = canonicalRelayServer(it.server)) }
    }

    @Synchronized
    fun saveRelayAccount(account: jensen.poem.happy.link.RelayAccount) {
        val oldAccount = relayAccount()
        relayLifetime = Any()
        oldAccount?.takeIf { it.server != account.server || it.secret != account.secret }?.let { old ->
            cacheRoot?.let { EncryptedRelayCache.clear(it, cacheIdentity(old)) }
        }
        relayLifetime = Any()
        writeRelayAccount(account)
    }

    // Caller holds this store's monitor. Renewal changes credentials, not the login lifetime.
    private fun writeRelayAccount(account: jensen.poem.happy.link.RelayAccount) {
        relayRevision = Any()
        val sealed = cipher.encrypt(json.encodeToString(jensen.poem.happy.link.RelayAccount.serializer(), account).toByteArray(Charsets.UTF_8))
        prefs.edit().putString(RELAY, Base64.getEncoder().encodeToString(sealed)).apply()
    }

    /** 服务器不认令牌了(被清、重置):忘掉账号,下次配对重新建。 */
    @Synchronized
    fun clearRelayAccount() {
        val previous = relayAccount()
        relayLifetime = Any()
        previous?.let { a -> cacheRoot?.let { EncryptedRelayCache.clear(it, cacheIdentity(a)) } }
        relayRevision = Any()
        prefs.edit().remove(RELAY).apply()
    }

    @Synchronized
    internal fun captureRelayAccount(): RelaySnapshot? = relayAccount()?.let { RelaySnapshot(it, relayRevision, relayLifetime) }

    /** Ordinary renewal may finish during an account request; a new login may not inherit it. */
    @Synchronized
    internal fun ownsRelayAccount(snapshot: RelaySnapshot): Boolean =
        relayLifetime === snapshot.lifetime && relayAccount()?.let {
            it.server == snapshot.account.server && it.secret == snapshot.account.secret
        } == true

    /** A rejection for older credentials must not remove a renewed or newly logged-in account. */
    @Synchronized
    internal fun clearRelayAccountIfCurrent(snapshot: RelaySnapshot): Boolean {
        if (relayRevision !== snapshot.revision || relayAccount() != snapshot.account) return false
        clearRelayAccount()
        return true
    }

    /** Password completion ends the previous credential lifetime, including pending renewals. */
    @Synchronized
    internal fun completeRelayPasswordChange(snapshot: RelaySnapshot, token: String): Boolean {
        if (!ownsRelayAccount(snapshot)) return false
        val current = relayAccount() ?: return false
        saveRelayAccount(current.copy(token = token))
        return true
    }

    /** Only the request's unchanged account lifetime may publish a renewed token. */
    @Synchronized
    internal fun renewRelayToken(snapshot: RelaySnapshot, token: String): Boolean {
        if (relayRevision !== snapshot.revision || relayAccount() != snapshot.account) return false
        writeRelayAccount(snapshot.account.copy(token = token))
        return true
    }

    /** 本机上次配对过的服务器,配对页预填;码里带了服务器时以码为准。 */
    var relayServer: String?
        get() = prefs.getString(RELAY_SERVER, null)?.let { stored ->
            canonicalRelayServer(stored).also { canonical ->
                // 旧版本存的是 IP 地址:读到时顺手改写成域名,不再留旧值
                if (canonical != stored) prefs.edit().putString(RELAY_SERVER, canonical).apply()
            }
        }
        set(value) = prefs.edit().apply { if (value == null) remove(RELAY_SERVER) else putString(RELAY_SERVER, value) }.apply()

    /** 这台手机在账号服务器上的设备标识(首次用时随机生成,之后一直不变)。 */
    val deviceIdStore = object : jensen.poem.happy.link.DeviceIdStore {
        override var deviceId: String?
            get() = prefs.getString(DEVICE_ID, null)
            set(value) = prefs.edit().apply { if (value == null) remove(DEVICE_ID) else putString(DEVICE_ID, value) }.apply()
    }

    /** 电脑模式下选中的电脑(中继账号下多台电脑之一的 computerKey);null = 自动选最近在线的。 */
    var selectedComputer: String?
        get() = prefs.getString(SELECTED_COMPUTER, null)
        set(value) = prefs.edit().apply { if (value == null) remove(SELECTED_COMPUTER) else putString(SELECTED_COMPUTER, value) }.apply()

    /** 新建对话用过的工作目录,最近的在前,最多 8 个。 */
    fun recentDirs(): List<String> = prefs.getString("recent.dirs", null)?.split(SEP)?.filter { it.isNotBlank() }.orEmpty()

    fun rememberDir(dir: String) {
        val next = (listOf(dir) + recentDirs().filter { it != dir }).take(8)
        prefs.edit().putString("recent.dirs", next.joinToString(SEP.toString())).apply()
    }

    private companion object {
        const val SEP = '\n'
        const val DEVICE_ID = "device.id"
        const val RELAY = "relay"
        const val RELAY_SERVER = "relay.server"
        const val SELECTED_COMPUTER = "relay.selectedComputer"
        val LIST_SER = ListSerializer(Computer.serializer())
        const val LIST = "computers"
        const val OPEN = "open"
        const val CRED = "cred."
    }
}

/** 早期版本把服务器 IP 当默认地址存了下来;同一台服务器,令牌照常有效,统一换成官方域名。其他(自建)地址原样保留。 */
internal fun canonicalRelayServer(server: String): String {
    val trimmed = server.trim().trimEnd('/')
    return if (LEGACY_RELAY_SERVERS.any { it.equals(trimmed, ignoreCase = true) }) OFFICIAL_RELAY_SERVER else server
}

internal const val OFFICIAL_RELAY_SERVER = "https://www.poemai.top:27197"
private val LEGACY_RELAY_SERVERS = listOf("http://43.226.62.254:27197")
