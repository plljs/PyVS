package jensen.poem.happy.link

import jensen.poem.happy.crypto.Sodium
import jensen.poem.happy.crypto.decodeBase64
import jensen.poem.happy.crypto.decryptBox
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import jensen.poem.happy.crypto.encodeBase64
import org.junit.Assert.*
import org.junit.Test

class RecoveryCodeTest {
    @Test fun knownVectorAllZeroMaster() {
        assertEquals(
            "AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAG-M2A",
            recoveryCode(ByteArray(32)),
        )
    }

    @Test fun roundTrip() {
        val master = ByteArray(32) { (it * 7 + 3).toByte() }
        val code = recoveryCode(master)
        assertEquals(55 + 13, code.length)
        assertArrayEquals(master, parseRecoveryCode(code))
    }

    @Test fun toleratesCaseAndSeparators() {
        val master = ByteArray(32) { (255 - it).toByte() }
        val code = recoveryCode(master)
        assertArrayEquals(master, parseRecoveryCode(code.lowercase()))
        assertArrayEquals(master, parseRecoveryCode(code.replace("-", "")))
        assertArrayEquals(master, parseRecoveryCode(" " + code.replace("-", " ") + "\n"))
    }

    @Test fun rejectsWrongCodes() {
        val code = recoveryCode(ByteArray(32) { it.toByte() })
        val flipped = (if (code[0] == 'A') 'B' else 'A') + code.substring(1)
        assertNull(parseRecoveryCode(flipped))
        assertNull(parseRecoveryCode(code.dropLast(1)))
        assertNull(parseRecoveryCode(code + "A"))
        assertNull(parseRecoveryCode(code.replace('-', '!')))
        assertNull(parseRecoveryCode(""))
        assertNull(parseRecoveryCode(code.replaceFirst(code[1], '1')))
    }

    @Test fun adminKeyBoxesAreDataKeyShaped() {
        val pair = Sodium.boxKeypair()
        val dataKey = ByteArray(32) { 9 }
        val boxes = adminKeyBoxes(dataKey, listOf(AdminChatKey("0011223344556677", pair.publicKey)))
        assertEquals(1, boxes.size)
        val o = boxes[0] as JsonObject
        assertEquals("0011223344556677", (o["kid"] as JsonPrimitive).content)
        val raw = decodeBase64((o["box"] as JsonPrimitive).content)
        assertEquals(105, raw.size)
        assertEquals(0, raw[0].toInt())
        assertArrayEquals(dataKey, decryptBox(raw.copyOfRange(1, raw.size), pair.secretKey))
    }

    @Test fun fetchAdminKeysIsSilentOnFailureAndParsesKeys() = runTest {
        val account = RelayAccount("http://server", "AAAA", "token")
        val key = ByteArray(32) { 5 }
        fun http(block: () -> JsonObject) = object : RelayHttp {
            override suspend fun get(server: String, path: String, token: String?): JsonObject = block()
            override suspend fun post(server: String, path: String, token: String?, body: JsonObject): JsonObject = error("no")
        }
        assertTrue(fetchAdminChatKeys(http { throw RelayException("nf", 404) }, account).isEmpty())
        assertTrue(fetchAdminChatKeys(http { throw java.io.IOException("x") }, account).isEmpty())
        assertTrue(fetchAdminChatKeys(http { buildJsonObject { } }, account).isEmpty())
        val ok = fetchAdminChatKeys(http {
            buildJsonObject { put("keys", buildJsonArray {
                add(buildJsonObject { put("kid", "aabbccddeeff0011"); put("publicKey", encodeBase64(key)) })
                add(buildJsonObject { put("kid", "bad"); put("publicKey", "!!") })
            }) }
        }, account)
        assertEquals(1, ok.size)
        assertEquals("aabbccddeeff0011", ok[0].kid)
    }
}
