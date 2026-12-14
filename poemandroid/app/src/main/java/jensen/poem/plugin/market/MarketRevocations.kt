package jensen.poem.plugin.market

import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption

/**
 * 本地吊销缓存:已见过的最大 serial 与吊销集合。
 * [keys] 是被吊销的 keyId;[packages] 是被吊销的包 sha256;[versions] 是 `<id>@<version>`;[sources] 是市场地址。
 */
@Serializable
data class RevocationState(
    val schema: Int = SCHEMA,
    val serial: Long = 0,
    val keys: Set<String> = emptySet(),
    val packages: Set<String> = emptySet(),
    val versions: Set<String> = emptySet(),
    val sources: Set<String> = emptySet(),
) {
    /**
     * 合并一次增量拉取的结果。`version` 目标格式为 `<插件id>@<版本>`,`source` 为市场地址(规范化后的 origin)。
     * 未知的 type 忽略;serial 只增不减。
     */
    fun merge(data: MarketRevocationsData): RevocationState {
        val byType = data.items.groupBy { it.type }
        fun targets(type: String) = byType[type].orEmpty().map { it.target }.filter { it.isNotEmpty() }
        return copy(
            serial = maxOf(serial, data.serial),
            keys = keys + targets("key"),
            packages = packages + targets("package"),
            versions = versions + targets("version"),
            sources = sources + targets("source"),
        )
    }

    companion object {
        const val SCHEMA = 1
        const val FILE_NAME = ".market-revocations.json"
    }
}

/** 吊销缓存的读写。写入是原子的(先写临时文件再替换)。文件损坏时按空状态处理。 */
class MarketRevocationStore(private val file: File) {
    private val json = Json { ignoreUnknownKeys = true; prettyPrint = true }

    @Synchronized
    fun load(): RevocationState {
        if (!file.isFile) return RevocationState()
        return runCatching { json.decodeFromString<RevocationState>(file.readText()) }
            .getOrDefault(RevocationState())
    }

    @Synchronized
    fun save(state: RevocationState) {
        file.parentFile?.mkdirs()
        val tmp = File(file.parentFile, "${file.name}.tmp")
        tmp.writeText(json.encodeToString(state))
        Files.move(tmp.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE)
    }
}
