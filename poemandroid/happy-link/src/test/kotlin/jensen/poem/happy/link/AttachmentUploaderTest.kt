package jensen.poem.happy.link

import jensen.poem.happy.crypto.DataKeyCipher
import jensen.poem.happy.crypto.decodeBase64
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class AttachmentUploaderTest {
    private class FakeHttp : RelayHttp {
        val kv = LinkedHashMap<String, String>()
        val posts = ArrayList<Pair<String, JsonObject>>()
        override suspend fun get(server: String, path: String, token: String?): JsonObject = JsonObject(emptyMap())
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject): JsonObject {
            posts += path to body
            for (m in body["mutations"] as JsonArray) {
                val o = m as JsonObject
                kv[(o["key"] as JsonPrimitive).content] = (o["value"] as JsonPrimitive).content
                assertEquals("-1", (o["version"] as JsonPrimitive).content)
            }
            return JsonObject(emptyMap())
        }
    }

    private val cipher = DataKeyCipher(ByteArray(32) { it.toByte() })
    private val account = RelayAccount("https://s", "secret", "tok")
    private var n = 0
    private fun uploader(http: FakeHttp) = AttachmentUploader(http, account, cipher) { "att${n++}" }

    @Test fun chunksSplitAtBoundary() {
        assertEquals(0, AttachmentUploader.chunks(ByteArray(0)).size)
        assertEquals(1, AttachmentUploader.chunks(ByteArray(AttachmentUploader.CHUNK_BYTES)).size)
        val c = AttachmentUploader.chunks(ByteArray(AttachmentUploader.CHUNK_BYTES * 2 + 1))
        assertEquals(listOf(AttachmentUploader.CHUNK_BYTES, AttachmentUploader.CHUNK_BYTES, 1), c.map { it.size })
    }

    @Test fun encryptedRoundTripAcrossChunks() = runTest {
        val http = FakeHttp()
        val data = ByteArray(AttachmentUploader.CHUNK_BYTES * 2 + 77) { (it % 253).toByte() }
        val refs = uploader(http).upload(listOf(OutgoingAttachment("a.bin", "application/octet-stream", data)))
        val ref = refs.single()
        assertEquals("att0", ref.id)
        assertEquals(data.size, ref.size)
        // three chunks plus the manifest, one request each, all through /v1/kv
        assertEquals(4, http.posts.size)
        assertTrue(http.posts.all { it.first == "/v1/kv" })
        assertEquals(listOf("att:att0:0", "att:att0:1", "att:att0:2", "att:att0:meta"), http.kv.keys.toList())
        assertTrue(http.kv.values.all { it.length < 512 * 1024 })
        val back = AttachmentUploader.assemble(cipher, http.kv.getValue("att:att0:meta")) { http.kv["att:att0:$it"] }
        assertNotNull(back)
        assertArrayEquals(data, back)
        val meta = cipher.decryptFromBase64(http.kv.getValue("att:att0:meta")) as JsonObject
        assertEquals("a.bin", (meta["name"] as JsonPrimitive).content)
        assertEquals("3", (meta["chunks"] as JsonPrimitive).content)
    }

    @Test fun wrongKeyCannotRead() = runTest {
        val http = FakeHttp()
        uploader(http).upload(listOf(OutgoingAttachment("a", "text/plain", "hello".toByteArray())))
        val other = DataKeyCipher(ByteArray(32) { 9 })
        assertEquals(null, AttachmentUploader.assemble(other, http.kv.getValue("att:att0:meta")) { http.kv["att:att0:$it"] })
        assertTrue(!String(decodeBase64(http.kv.getValue("att:att0:0"))).contains("hello"))
    }

    @Test fun oversizeIsRejectedBeforeAnyUpload() = runTest {
        val http = FakeHttp()
        val big = OutgoingAttachment("big", "x/y", ByteArray(AttachmentUploader.MAX_BYTES + 1))
        try {
            uploader(http).upload(listOf(OutgoingAttachment("ok", "x/y", ByteArray(10)), big))
            fail("expected AttachmentTooLarge")
        } catch (e: AttachmentTooLarge) {
            assertEquals("big", e.name)
        }
        assertTrue(http.posts.isEmpty())
        val ok = uploader(http).upload(listOf(OutgoingAttachment("max", "x/y", ByteArray(AttachmentUploader.MAX_BYTES))))
        assertEquals(AttachmentUploader.MAX_BYTES, ok.single().size)
    }

    @Test fun refsJsonCarriesNoBytes() {
        val json = AttachmentUploader.refsJson(listOf(AttachmentRef("i", "n.png", "image/png", 5))).toString()
        assertEquals("[{\"id\":\"i\",\"name\":\"n.png\",\"mime\":\"image/png\",\"size\":5}]", json)
    }
}
