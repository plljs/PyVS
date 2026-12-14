package jensen.poem.self

import jensen.poem.identity.PoemIdentity
import jensen.poem.core.self.SelfScreen
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.util.concurrent.atomic.AtomicLong

/** 要打开的 Workspace 文件:对话编号 + 沙箱路径。 */
data class SelfFileRequest(val conversationId: String, val path: String, val name: String?)

/** 一次自身 UI 请求:打开一页,或打开一个文件。 */
data class SelfUiRequest(
    val id: Long,
    val screen: SelfScreen? = null,
    val file: SelfFileRequest? = null,
    val url: String? = null,
    val loginHost: String? = null,
    val newTab: Boolean = false,
    val show: Boolean = true,
    val note: String? = null,
    val atMs: Long = System.currentTimeMillis(),
)

/**
 * 进程内的自身 UI 请求。任务在服务里跑,界面在 MainActivity 里;两边同一进程,
 * 用 StateFlow 留一份请求,界面回来时照样能处理。仿 [jensen.poem.memory.MemoryRuntime.openRequest]。
 */
class SelfUi {
    private val _request = MutableStateFlow<SelfUiRequest?>(null)
    val request: StateFlow<SelfUiRequest?> = _request.asStateFlow()
    private val serial = AtomicLong()

    fun requestOpen(
        screen: SelfScreen? = null,
        file: SelfFileRequest? = null,
        url: String? = null,
        loginHost: String? = null,
        newTab: Boolean = false,
        show: Boolean = true,
        note: String? = null,
    ): Long {
        val id = serial.incrementAndGet()
        _request.value = SelfUiRequest(id, screen, file, url, loginHost, newTab, show, note)
        return id
    }

    /** 界面处理完了;只清掉同一条,不误删后来的请求。 */
    fun consumed(id: Long) {
        if (_request.value?.id == id) _request.value = null
    }
}

/** 后台通知点开后带回来的 extra。 */
internal object SelfIntents {
    const val EXTRA_SCREEN = PoemIdentity.SELF_SCREEN
    const val EXTRA_FILE = PoemIdentity.SELF_FILE
    const val EXTRA_FILE_CONVERSATION = PoemIdentity.SELF_FILE_CONVERSATION
    const val EXTRA_FILE_NAME = PoemIdentity.SELF_FILE_NAME
    const val EXTRA_URL = PoemIdentity.SELF_URL
    const val EXTRA_LOGIN_HOST = PoemIdentity.SELF_LOGIN_HOST
    const val EXTRA_NEW_TAB = PoemIdentity.SELF_NEW_TAB
    const val EXTRA_SHOW = PoemIdentity.SELF_SHOW
}
