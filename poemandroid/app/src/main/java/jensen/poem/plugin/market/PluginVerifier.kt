package jensen.poem.plugin.market

import jensen.poem.happy.crypto.Sodium
import java.io.File
import java.io.IOException
import java.security.MessageDigest
import java.util.Base64

/** 校验失败的原因。界面据此显示对应文案。 */
enum class VerifyFailure {
    REVOKED,
    EMPTY,
    TOO_LARGE,
    HASH_MISMATCH,
    BAD_ALGORITHM,
    BAD_SIGNATURE_FORMAT,
    UNKNOWN_KEY,
    KEY_MISMATCH,
    BAD_SIGNATURE,
    IO,
}

class PluginVerificationException(
    val failure: VerifyFailure,
    message: String = failure.name,
) : Exception(message)

/**
 * 市场插件包的签名校验。顺序固定:吊销 -> 大小 -> SHA-256 -> 算法与签名长度 -> 密钥可信 -> 密钥指纹 -> Ed25519。
 * 没有任何回退:未知密钥直接拒绝。
 */
object PluginVerifier {
    const val MAX_PACKAGE_BYTES = 128L * 1024 * 1024
    const val ALGORITHM = "ed25519"
    private const val SIGNATURE_BYTES = 64
    private const val CHUNK = 64 * 1024
    private val HEX64 = Regex("^[0-9a-f]{64}$")

    /**
     * 校验 [file]。成功返回 `Result.success(Unit)`;失败的 exception 是 [PluginVerificationException]。
     * [trustedKeys] 为 keyId -> 公钥 hex;[revokedKeyIds] 与 [revokedSha256] 为已吊销的密钥与包哈希。
     */
    fun verify(
        file: File,
        expectedSha256: String,
        signatureBase64: String,
        signingKeyId: String,
        signatureAlgorithm: String,
        trustedKeys: Map<String, String>,
        revokedKeyIds: Set<String>,
        revokedSha256: Set<String>,
    ): Result<Unit> = try {
        verifyOrThrow(
            file, expectedSha256, signatureBase64, signingKeyId, signatureAlgorithm,
            trustedKeys, revokedKeyIds, revokedSha256,
        )
        Result.success(Unit)
    } catch (e: PluginVerificationException) {
        Result.failure(e)
    }

    private fun verifyOrThrow(
        file: File,
        expectedSha256: String,
        signatureBase64: String,
        signingKeyId: String,
        signatureAlgorithm: String,
        trustedKeys: Map<String, String>,
        revokedKeyIds: Set<String>,
        revokedSha256: Set<String>,
    ) {
        if (signingKeyId in revokedKeyIds) fail(VerifyFailure.REVOKED, "signing key is revoked")
        if (expectedSha256 in revokedSha256) fail(VerifyFailure.REVOKED, "package hash is revoked")

        if (!file.isFile) fail(VerifyFailure.IO, "package file is missing")
        val size = file.length()
        if (size <= 0) fail(VerifyFailure.EMPTY, "package is empty")
        if (size > MAX_PACKAGE_BYTES) fail(VerifyFailure.TOO_LARGE, "package is larger than 128 MiB")

        if (!HEX64.matches(expectedSha256)) fail(VerifyFailure.HASH_MISMATCH, "expected sha256 is malformed")
        val (bytes, actualSha256) = readAndHash(file, size)
        if (actualSha256 != expectedSha256) fail(VerifyFailure.HASH_MISMATCH, "sha256 does not match")

        if (signatureAlgorithm != ALGORITHM) fail(VerifyFailure.BAD_ALGORITHM, "unsupported signature algorithm")
        val signature = try {
            Base64.getDecoder().decode(signatureBase64)
        } catch (e: IllegalArgumentException) {
            fail(VerifyFailure.BAD_SIGNATURE_FORMAT, "signature is not base64")
        }
        if (signature.size != SIGNATURE_BYTES) fail(VerifyFailure.BAD_SIGNATURE_FORMAT, "signature must be 64 bytes")

        val publicKeyHex = trustedKeys[signingKeyId] ?: fail(VerifyFailure.UNKNOWN_KEY, "signing key is not trusted")
        if (!HEX64.matches(publicKeyHex)) fail(VerifyFailure.KEY_MISMATCH, "trusted key is malformed")
        val publicKey = hexToBytes(publicKeyHex)
        if (keyIdOf(publicKey) != signingKeyId) fail(VerifyFailure.KEY_MISMATCH, "key id does not match the public key")

        if (!Sodium.signVerifyDetached(signature, bytes, publicKey)) {
            fail(VerifyFailure.BAD_SIGNATURE, "signature does not verify")
        }
    }

    /** 一次读入整包(大小已在上面限制在 128 MiB 以内),边读边算 SHA-256。 */
    private fun readAndHash(file: File, size: Long): Pair<ByteArray, String> {
        val bytes = ByteArray(size.toInt())
        val digest = MessageDigest.getInstance("SHA-256")
        try {
            file.inputStream().use { input ->
                var off = 0
                while (off < bytes.size) {
                    val n = input.read(bytes, off, minOf(CHUNK, bytes.size - off))
                    if (n < 0) fail(VerifyFailure.IO, "package was truncated while reading")
                    digest.update(bytes, off, n)
                    off += n
                }
                if (input.read() != -1) fail(VerifyFailure.IO, "package changed while reading")
            }
        } catch (e: IOException) {
            fail(VerifyFailure.IO, "cannot read package: ${e.message}")
        }
        return bytes to digest.digest().toHex()
    }

    private fun fail(failure: VerifyFailure, message: String): Nothing =
        throw PluginVerificationException(failure, message)

    /** keyId = SHA-256(公钥原始 32 字节) 的小写 hex。 */
    internal fun keyIdOf(publicKey: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(publicKey).toHex()

    internal fun hexToBytes(hex: String): ByteArray =
        ByteArray(hex.length / 2) { hex.substring(it * 2, it * 2 + 2).toInt(16).toByte() }

    private fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it.toInt() and 0xff) }
}
