package jensen.poem.happy.link

import kotlinx.coroutines.flow.StateFlow

/**
 * 界面看到的一个电脑会话。两种来源:V2 直连([ComputerChatSession])和 v1 中继([RelayChatSession]),
 * 界面只认这一个接口,所以换传输不用改界面。
 */
interface ComputerChat {
    val state: StateFlow<ComputerChatState>
    val link: StateFlow<ComputerLink>
    /** 发消息用的模型和权限档;读到之前为 null,界面这时不让发。 */
    val mode: StateFlow<Mode?>
    fun start()
    fun stop()
    suspend fun loadOlder()
    suspend fun send(text: String, mode: Mode, images: List<Block.Image> = emptyList(), id: String? = null)
    /** Background delivery must observe transport failure instead of acknowledging a lost message. */
    suspend fun sendReliable(text: String, mode: Mode, images: List<Block.Image>, id: String) {
        error("Reliable background delivery is not supported by this connection")
    }
    /** 带文件附件发送(电脑中继会话支持;其余来源忽略文件)。 */
    suspend fun sendWithFiles(text: String, mode: Mode, images: List<Block.Image>, files: List<OutgoingAttachment>, id: String? = null) = send(text, mode, images, id)
    suspend fun abort()
    suspend fun answer(questionId: String, answers: Map<String, List<String>>)
    suspend fun failureShown()
    /** 重新读电脑上此刻还在等待的提问和权限请求(App 回到前台、重新进入对话时调用)。默认什么都不做。 */
    suspend fun refreshPending() {}
    /** Reload canonical history after an explicit desktop history edit. */
    suspend fun refreshHistory() {}
    /** Read the actual session catalog, including enabled plugins and aliases. */
    suspend fun refreshCommands() {}
}
