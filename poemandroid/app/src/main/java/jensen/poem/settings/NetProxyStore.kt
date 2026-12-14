package jensen.poem.settings

import android.content.Context
import jensen.poem.cap.web.WebProxy
import jensen.poem.core.net.NetProxy
import jensen.poem.core.net.ProxyAddress
import jensen.poem.storage.AtomicFiles
import java.io.File

/**
 * 设置 › 网络代理,形如 `http://[用户:密码@]主机:端口`;空串表示不用,直连。
 * 地址里可能带账号密码,所以和服务商的 Key 一样经 [KeyCipher] 加密后单独存一个文件,不进明文的偏好设置,也不写进日志。
 *
 * 谁用它:Poem 自己的连接(调模型、列模型、账号登录换令牌、下更新、内置浏览器)经 [NetProxy],本机和局域网地址直连;
 * 文件与计算环境里的命令在允许联网时经环境变量拿到它(见 `AndroidSandbox`)。
 */
class NetProxyStore(
    private val dir: File,
    private val cipher: KeyCipher,
    /** 存了新值之后调(让已建好的连接按新设置重连)。 */
    private val onChange: () -> Unit = {},
) {
    private val file = File(dir, FILE)
    @Volatile private var cached: String? = null

    /** 存着的代理;没有、或解不开(换过机、密钥没了)时为空串。 */
    @Synchronized fun get(): String {
        cached?.let { return it }
        val stored = runCatching { if (file.isFile) String(cipher.decrypt(file.readBytes()), Charsets.UTF_8) else "" }.getOrDefault("")
        return stored.also { cached = it }
    }

    /** 存下 [proxy](去掉两头空白);空的就删掉文件。调用方先用 [valid] 核对过。 */
    fun set(proxy: String) {
        synchronized(this) {
            val v = proxy.trim()
            require(valid(v)) { "not a proxy address" }
            if (v.isEmpty()) file.delete() else write(v)
            cached = v
        }
        onChange()
    }

    private fun write(v: String) {
        dir.mkdirs()
        AtomicFiles.write(file, cipher.encrypt(v.toByteArray(Charsets.UTF_8)))
    }

    companion object {
        private const val FILE = "net-proxy.bin"
        private const val KEY_ALIAS = "poem-net-proxy"

        /** 空串(不用),或带协议、主机、端口的代理地址(http、https、socks5、socks5h),后面不带路径。 */
        fun valid(proxy: String): Boolean = ProxyAddress.valid(proxy)

        /** 给人看的写法:不带账号密码(那一行在设置页上随时看得到)。 */
        fun display(proxy: String): String = ProxyAddress.parse(proxy)?.display.orEmpty()

        @Volatile private var instance: NetProxyStore? = null

        /** 产品里的那一份;第一次取时把 [NetProxy.shared] 接上它。 */
        fun get(context: Context): NetProxyStore = instance ?: synchronized(this) {
            instance ?: NetProxyStore(
                File(context.applicationContext.filesDir, "settings"), KeystoreKeyCipher(KEY_ALIAS),
                onChange = { NetProxy.shared.changed(); WebProxy.apply(context.applicationContext) },
            ).also { store ->
                instance = store
                NetProxy.sharedSource = store::get
            }
        }
    }
}
