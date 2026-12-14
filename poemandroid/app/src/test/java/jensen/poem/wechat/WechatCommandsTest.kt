package jensen.poem.wechat

import jensen.poem.core.run.ChannelPeer
import jensen.poem.core.cap.wechat.WechatAccount
import jensen.poem.settings.KeyCipher
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class WechatCommandsTest {
    @get:Rule val tmp = TemporaryFolder()
    private val cipher = object : KeyCipher {
        override fun encrypt(plain: ByteArray) = plain
        override fun decrypt(data: ByteArray) = data
    }

    @Test fun interceptsOnlyReservedWordsAndKeepsNativeArguments() {
        assertEquals("help", WechatCommands.parse("/")?.name)
        assertEquals("sessions", WechatCommands.parse(" /PoEm sessions computer 2 项目 ")?.name)
        assertEquals("computer 2 项目", WechatCommands.parse("/sessions computer 2 项目")?.arguments)
        assertNull(WechatCommands.parse("/goal 完成项目"))
        assertNull(WechatCommands.parse("/workspace/src/main.kt"))
        assertNull(WechatCommands.parse("// comment"))
        assertEquals("/plugin:skill quoted \"two words\"", WechatCommands.forwarded("/desktop /plugin:skill quoted \"two words\""))
        assertThrows(IllegalArgumentException::class.java) { WechatCommands.forwarded("/desktop") }
    }

    @Test fun switchReceiptDestinationAndChoicesAreAtomicAndSurviveRestart() {
        val dir = tmp.newFolder()
        val account = WechatAccount("token", "https://example.test", "bot", "owner")
        val store = WechatStore(dir, cipher)
        val phone = WechatBinding(WechatMode.Phone, "phone-a", "手机")
        val computer = WechatBinding(WechatMode.Computer, "desktop-b", "电脑", "account-key")
        store.saveAccount(account); store.bindConversation(phone); store.setEnabled(true)
        val peer = ChannelPeer(WechatChannel.ID, "owner", phone.conversationId)
        store.completeCommand("control-1", peer, "已切换", account, computer, listOf(phone, computer))

        val reopened = WechatStore(dir, cipher)
        assertEquals(computer, reopened.destination())
        assertTrue(reopened.hasMessage("control-1"))
        assertTrue(reopened.pending().isEmpty())
        assertEquals("desktop-b", reopened.commandReplies().single().peer.threadId)
        assertEquals(phone, reopened.lastBinding(WechatMode.Phone))
        assertEquals(listOf(phone, computer), reopened.commandChoices())
        assertFalse(reopened.accepts(peer))
        reopened.commandReplyDelivered("control-1", account)
        assertTrue(WechatStore(dir, cipher).commandReplies().isEmpty())
        assertTrue(WechatStore(dir, cipher).hasMessage("control-1"))
    }

    @Test fun switchDoesNotDiscardPendingTasksOrUnsentReceipts() {
        val store = WechatStore(tmp.newFolder(), cipher)
        val account = WechatAccount("token", "https://example.test", "bot", "owner")
        val old = WechatBinding(WechatMode.Phone, "old", "原会话")
        val next = old.copy(conversationId = "new")
        store.saveAccount(account); store.bindConversation(old); store.setEnabled(true)
        val peer = ChannelPeer(WechatChannel.ID, "owner", "old")
        store.journal("task", peer, "执行任务")
        assertThrows(IllegalStateException::class.java) { store.completeCommand("switch", peer, "ok", account, next) }
        assertEquals(old, store.destination())
        assertEquals("task", store.pending().single().messageId)
        store.acknowledge("task")
        store.completeCommand("list", peer, "会话列表", account)
        assertThrows(IllegalStateException::class.java) { store.bindConversation(next) }
        store.commandReplyDelivered("list", account)
        store.bindConversation(next)
        assertEquals(next, store.destination())
    }
}
