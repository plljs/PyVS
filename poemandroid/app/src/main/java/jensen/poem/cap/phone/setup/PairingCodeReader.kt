package jensen.poem.cap.phone.setup

import android.content.Context
import android.util.Log
import android.view.Display
import android.view.accessibility.AccessibilityNodeInfo
import jensen.poem.cap.phone.a11y.ScreenAccessibility
import jensen.poem.cap.phone.a11y.SystemPickers
import jensen.poem.core.device.shell.BuiltinShellControl
import jensen.poem.core.device.shell.PairingDiscovery
import jensen.poem.core.device.shell.PairingScreen
import jensen.poem.core.device.shell.PhoneSetupFlow
import jensen.poem.core.device.shell.PairingScreenReading
import kotlinx.coroutines.delay
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.isActive
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge

/**
 * 配对时借 Poem 的无障碍服务读出系统配对窗口上的配对码,读到就直接配对,用户不用去通知里填。
 * 只在 [PairingCoordinator] 开着的这段时间里跑,只看系统设置的窗口;读到的码不写日志。
 * 无障碍没开就什么也不做,配对照样走通知。
 */
internal object PairingCodeReader {
    /** 窗口内容常常分几次刷出来,等它稳一下再读。 */
    private const val SETTLE_MS = 300L
    private const val RESCAN_MS = 1_000L
    private const val MAX_NODES = 400
    private const val TAG = "PoemPairing"

    suspend fun run(context: Context, control: BuiltinShellControl, coordinator: PairingCoordinator) {
        val settings = SystemPickers.settingsPackage(context.packageManager) ?: run {
            Log.w(TAG, "no system settings app found; not reading the code")
            return
        }
        val tried = mutableSetOf<String>()
        var last: String? = null
        ScreenAccessibility.instance.collectLatest { service ->
            if (service == null) {
                Log.i(TAG, "accessibility not running; the code goes through the notification")
                return@collectLatest
            }
            Log.i(TAG, "reading the pairing window of $settings")
            // 窗口变更事件可能没有包名/屏号;端口发现也可能晚于最后一次文字事件。
            // 状态变化立即重读,并且只在本次配对期间补读,不依赖厂商是否继续发送事件。
            merge(
                service.eventsFor(Display.DEFAULT_DISPLAY)
                    .filter { it.packageName?.toString() == settings }
                    .map { },
                service.windowChanges(),
                control.pairingDiscovery.map { },
                control.status.map { },
                coordinator.repairing.map { },
                flow {
                    while (currentCoroutineContext().isActive) {
                        emit(Unit)
                        delay(RESCAN_MS)
                    }
                },
            )
                .conflate()
                .collect {
                    delay(SETTLE_MS)
                    val portFound = control.pairingDiscovery.value is PairingDiscovery.Found
                    val status = PhoneSetupFlow.effectiveStatus(control.status.value, coordinator.repairing.value)
                    val readings = readings(service, settings)
                    // 只在看到的和上次不同时记一句;码本身不记,只记有没有
                    val seen = "${readings.size} window(s), code ${readings.any { it.code != null }}, port ${readings.firstNotNullOfOrNull { it.port }}, port found $portFound, status $status"
                    if (seen != last) {
                        Log.i(TAG, "saw $seen")
                        last = seen
                    }
                    val attempt = readings.firstNotNullOfOrNull {
                        PairingScreen.attempt(it, portFound, status, tried)
                    } ?: return@collect
                    Log.i(TAG, "read a code from the screen; pairing")
                    tried += attempt.code
                    coordinator.pair(attempt.code, attempt.port)
                }
        }
    }

    /** 每个系统设置窗口各读一次:配对码和端口要在同一个窗口里(配对窗口下面那页也有一个「IP:端口」)。 */
    private fun readings(service: ScreenAccessibility, settings: String): List<PairingScreenReading> {
        val roots = runCatching {
            service.windowsOn(Display.DEFAULT_DISPLAY).mapNotNull { w -> runCatching { w.root }.getOrNull() }
        }.getOrDefault(emptyList()).toMutableList()
        // 有的系统切窗时暂时列不出窗口,但已经能取得活动窗口;只读系统设置,不拼接不同窗口。
        runCatching { service.rootInActiveWindow }.getOrNull()?.let { active ->
            if (roots.none { it.windowId == active.windowId }) roots.add(active)
        }
        return roots.mapNotNull { root ->
            // 窗口在遍历中可能被系统移除,这次跳过、下次补读,不能让整个读码协程退出。
            runCatching {
                if (root.packageName?.toString() == settings) PairingScreen.read(texts(root)) else null
            }.getOrNull()
        }
    }

    private fun texts(root: AccessibilityNodeInfo): List<String> {
        val out = mutableListOf<String>()
        val queue = ArrayDeque(listOf(root))
        var seen = 0
        while (queue.isNotEmpty() && seen++ < MAX_NODES) {
            val n = queue.removeFirst()
            n.text?.toString()?.takeIf { it.isNotBlank() }?.let(out::add)
            n.contentDescription?.toString()?.takeIf { it.isNotBlank() }?.let(out::add)
            for (i in 0 until n.childCount) n.getChild(i)?.let(queue::add)
        }
        return out
    }
}
