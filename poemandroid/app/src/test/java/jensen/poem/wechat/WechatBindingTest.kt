package jensen.poem.wechat

import jensen.poem.chat.ConversationStore
import jensen.poem.core.agent.Turn
import jensen.poem.core.cap.wechat.WechatAccount
import jensen.poem.settings.KeyCipher
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.io.IOException

class WechatBindingTest {
    @get:Rule val tmp = TemporaryFolder()
    private val cipher = object : KeyCipher {
        override fun encrypt(plain: ByteArray) = plain
        override fun decrypt(data: ByteArray) = data
    }
    private val account = WechatAccount("token", "https://example.test", "bot", "owner")

    @Test fun explicitPhoneConversationSurvivesRestartAndTokenRefresh() {
        val dir = tmp.newFolder()
        val store = WechatStore(dir, cipher)
        val binding = WechatBinding(WechatMode.Phone, "existing-chat", "原有会话")
        store.saveAccount(account)
        store.bindConversation(binding)
        store.setEnabled(true)
        assertEquals("existing-chat", store.messagePeer(account, "context")?.threadId)
        store.saveAccount(account.copy(token = "renewed"))
        val reopened = WechatStore(dir, cipher)
        assertEquals(binding, reopened.destination())
        assertEquals("existing-chat", reopened.peer("owner").threadId)
        assertEquals("context", reopened.contextToken("owner"))
    }

    @Test fun switchingWithUnacceptedInputKeepsOriginalBindingAndMessage() {
        val store = WechatStore(tmp.newFolder(), cipher)
        store.saveAccount(account)
        val original = WechatBinding(WechatMode.Phone, "original", "原会话")
        store.bindConversation(original)
        store.setEnabled(true)
        val peer = store.peer("owner")
        store.journal("pending", peer, "不能丢失的消息")
        assertThrows(IllegalStateException::class.java) {
            store.bindConversation(WechatBinding(WechatMode.Phone, "other", "另一个会话"))
        }
        assertEquals(original, store.destination())
        assertEquals("不能丢失的消息", store.pending().single().text)
    }

    @Test fun switchingRevokesPhoneUnlockAndComputerCannotUseIt() {
        val store = WechatStore(tmp.newFolder(), cipher)
        store.saveAccount(account)
        store.bindConversation(WechatBinding(WechatMode.Phone, "phone", "手机"))
        store.setEnabled(true)
        store.setUnlockAllowed(true)
        assertTrue(store.canUnlock(store.peer("owner")))
        store.bindConversation(WechatBinding(WechatMode.Computer, "desktop", "电脑", "hashed-account"))
        assertFalse(store.unlockAllowed())
        store.setUnlockAllowed(true)
        assertFalse(store.canUnlock(store.peer("owner")))
    }

    @Test fun acceptedComputerInstructionAndFrozenReplySurviveRestart() {
        val dir = tmp.newFolder()
        val store = WechatStore(dir, cipher)
        store.saveAccount(account)
        store.bindConversation(WechatBinding(WechatMode.Computer, "desktop", "电脑", "account-key"))
        store.setEnabled(true)
        val exchange = WechatComputerExchange("message", store.peer("owner"), setOf("old-reply"), 123L,
            sent = true, replyText = "已完成的结果", replyAttempt = 2)
        store.saveComputerExchange(exchange)
        val reopened = WechatStore(dir, cipher)
        assertEquals(exchange, reopened.computerExchange())
        assertThrows(IllegalStateException::class.java) {
            reopened.bindConversation(WechatBinding(WechatMode.Phone, "new", "新会话"))
        }
        assertEquals(exchange, reopened.computerExchange())
    }

    @Test fun continuingAppendsToOriginalHistoryAndNewChatDoesNotTouchIt() {
        val history = ConversationStore(tmp.newFolder())
        val first = Turn("之前的问题", "之前的回答", "succeeded")
        val second = Turn("微信继续", "新的回答", "succeeded")
        history.append("original", first)
        assertEquals(listOf(first.copy(atMs = history.turns("original").first().atMs)), history.continuingTurns("original", false))
        history.append("original", second, requireExisting = true)
        history.reserveConversation("new-chat")
        assertEquals(listOf("之前的问题", "微信继续"), history.turns("original").map { it.userText })
        assertTrue(history.continuingTurns("new-chat", false).isEmpty())
    }

    @Test fun missingOrCorruptedChatNeverTurnsIntoEmptyHistoryOrGetsOverwritten() {
        val dir = tmp.newFolder()
        val history = ConversationStore(dir)
        assertThrows(IllegalStateException::class.java) { history.continuingTurns("missing", false) }
        val file = File(dir, "broken.json").apply { writeText("[{\"userText\":\"保留\",\"status\":\"succeeded\"},42]") }
        val originalBytes = file.readText()
        assertThrows(IOException::class.java) { history.continuingTurns("broken", false) }
        assertThrows(IOException::class.java) { history.append("broken", Turn("新问题", "结果", "succeeded"), requireExisting = true) }
        assertEquals(originalBytes, file.readText())
        history.reserveConversation("deleted")
        history.delete("deleted")
        assertThrows(IllegalStateException::class.java) { ConversationStore(dir).continuingTurns("deleted", false) }
    }
}
