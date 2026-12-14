package jensen.poem.plugin.market

import jensen.poem.happy.crypto.Sodium
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.io.RandomAccessFile
import java.security.MessageDigest
import java.util.Base64

class PluginVerifierTest {
    @get:Rule val tmp = TemporaryFolder()

    // 测试密钥由固定种子现场生成,不写进仓库任何私钥文件
    private val keys = Sodium.signSeedKeypair(ByteArray(32) { (it * 3 + 1).toByte() })
    private val publicHex = keys.publicKey.toHex()
    private val keyId = sha256(keys.publicKey).toHex()
    private val trusted = mapOf(keyId to publicHex)
    private val payload = "pretend this is a zip".toByteArray()

    private fun write(bytes: ByteArray = payload): File = File(tmp.root, "pkg-${System.nanoTime()}.zip").apply { writeBytes(bytes) }

    private fun sign(bytes: ByteArray = payload): String =
        Base64.getEncoder().encodeToString(Sodium.signDetached(bytes, keys.secretKey))

    private fun sha(bytes: ByteArray = payload): String = sha256(bytes).toHex()

    private fun verify(
        file: File = write(),
        expectedSha: String = sha(),
        signature: String = sign(),
        keyIdValue: String = keyId,
        algorithm: String = "ed25519",
        trustedKeys: Map<String, String> = trusted,
        revokedKeys: Set<String> = emptySet(),
        revokedHashes: Set<String> = emptySet(),
    ) = PluginVerifier.verify(
        file, expectedSha, signature, keyIdValue, algorithm, trustedKeys, revokedKeys, revokedHashes,
    )

    private fun assertFailure(expected: VerifyFailure, result: Result<Unit>) {
        val e = result.exceptionOrNull() as? PluginVerificationException
        assertTrue("expected failure $expected, got ${result}", e != null)
        assertEquals(expected, e!!.failure)
    }

    @Test fun validSignatureVerifies() {
        assertTrue(verify().isSuccess)
    }

    @Test fun tamperedBytesFailHash() {
        val file = write(payload + byteArrayOf(0))
        assertFailure(VerifyFailure.HASH_MISMATCH, verify(file = file))
    }

    @Test fun wrongSha256Fails() {
        assertFailure(VerifyFailure.HASH_MISMATCH, verify(expectedSha = "0".repeat(64)))
    }

    @Test fun tamperedSignatureFails() {
        val sig = Base64.getDecoder().decode(sign())
        sig[0] = (sig[0].toInt() xor 1).toByte()
        assertFailure(VerifyFailure.BAD_SIGNATURE, verify(signature = Base64.getEncoder().encodeToString(sig)))
    }

    @Test fun signatureOverDifferentBytesFails() {
        assertFailure(VerifyFailure.BAD_SIGNATURE, verify(signature = sign("other".toByteArray())))
    }

    @Test fun unknownKeyIdFails() {
        assertFailure(VerifyFailure.UNKNOWN_KEY, verify(keyIdValue = "f".repeat(64)))
    }

    @Test fun noFallbackWhenKeyIsNotTrusted() {
        assertFailure(VerifyFailure.UNKNOWN_KEY, verify(trustedKeys = emptyMap()))
    }

    @Test fun trustedKeyWhoseHashDoesNotMatchKeyIdFails() {
        // 信任表里 keyId 指向了另一把公钥:指纹不符,必须拒绝
        val other = Sodium.signSeedKeypair(ByteArray(32) { 9 }).publicKey.toHex()
        assertFailure(VerifyFailure.KEY_MISMATCH, verify(trustedKeys = mapOf(keyId to other)))
    }

    @Test fun revokedKeyIdFails() {
        assertFailure(VerifyFailure.REVOKED, verify(revokedKeys = setOf(keyId)))
    }

    @Test fun revokedPackageHashFails() {
        assertFailure(VerifyFailure.REVOKED, verify(revokedHashes = setOf(sha())))
    }

    @Test fun revocationIsCheckedBeforeContent() {
        // 文件已被篡改,但吊销优先返回 REVOKED
        assertFailure(VerifyFailure.REVOKED, verify(file = write(byteArrayOf(1)), revokedKeys = setOf(keyId)))
    }

    @Test fun shortSignatureFails() {
        val short = Base64.getEncoder().encodeToString(Sodium.signDetached(payload, keys.secretKey).copyOf(63))
        assertFailure(VerifyFailure.BAD_SIGNATURE_FORMAT, verify(signature = short))
    }

    @Test fun nonBase64SignatureFails() {
        assertFailure(VerifyFailure.BAD_SIGNATURE_FORMAT, verify(signature = "!!!not-base64!!!"))
    }

    @Test fun algorithmMustBeEd25519() {
        assertFailure(VerifyFailure.BAD_ALGORITHM, verify(algorithm = "rsa"))
    }

    @Test fun emptyFileFails() {
        assertFailure(VerifyFailure.EMPTY, verify(file = write(ByteArray(0)), expectedSha = sha(ByteArray(0))))
    }

    @Test fun oversizedFileFailsWithoutReadingIt() {
        val big = File(tmp.root, "big.zip")
        RandomAccessFile(big, "rw").use { it.setLength(PluginVerifier.MAX_PACKAGE_BYTES + 1) }
        assertFailure(VerifyFailure.TOO_LARGE, verify(file = big))
    }

    private fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it.toInt() and 0xff) }

    private fun sha256(bytes: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").digest(bytes)
}
