package jensen.poem

import android.app.Activity
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.os.Process
import jensen.poem.PoemApp
import jensen.poem.cap.sandbox.RuntimePreparer
import jensen.poem.mcp.McpService
import jensen.poem.sandbox.SandboxService
import jensen.poem.settings.ChatGptSignInService
import jensen.poem.settings.FeatureFlags
import jensen.poem.task.TaskService
import jensen.poem.task.TriggerRuntime
import jensen.poem.wechat.WechatService

/**
 * 完全退出 Poem:用户滑掉界面、或进程被系统回收时,无障碍服务还开着,悬浮胶囊和后台任务会一直在。
 * 这里由用户明确点「退出」来做一次真正的退出:
 * 记下退出标记([FeatureFlags.quitRequested]),收起浮层,停掉任务、电脑连接和几个前台服务,收掉通知,最后结束进程。
 * 无障碍服务本身不关(那是用户自己的系统设置,下次打开 Poem 还要用);系统把它重新绑起来时,进程按退出标记安静地待着,
 * 不画胶囊、不补起电脑连接、也不替用户恢复,直到用户自己打开 Poem([resume])。
 */
object PoemQuit {
    private val handler = Handler(Looper.getMainLooper())
    private var exit: Runnable? = null

    /**
     * 从这里退出。界面在前台时传 Activity(顺带关掉这一屏);悬浮胶囊等没有界面的地方传应用上下文。
     * 先立刻收起胶囊、停服务,过 [EXIT_DELAY_MS] 再清一遍通知并结束进程,留一点时间让服务停下来的善后做完
     * (任务服务销毁时会标中断、关掉留在后台的那一页)。
     */
    fun quit(context: Context) {
        val app = context.applicationContext as PoemApp
        FeatureFlags.get(app).setQuitRequested(true)
        // 浮层挂在无障碍服务上,进程结束前也可能还活着:先当场拆掉,别等进程
        runCatching { app.capsule.stopNow() }
        // 先撤掉系统闹钟和进程内的长任务,再停前台服务;服务被系统重交启动请求时也会按退出标记拒绝工作
        runCatching { TriggerRuntime.suspendAlarms(app) }
        runCatching { RuntimePreparer.stop(app) }
        runCatching { app.wechat.stop() }
        // 主动能力开着时不再读通知:请系统解绑监听,免得系统为了它把进程又拉起来
        runCatching { if (FeatureFlags.get(app).proactive()) app.proactive.pause() }
        runCatching { app.mcp.stopServer() }
        runCatching { app.chatGptSignIn.cancel() }
        runCatching { app.stopService(Intent(app, TaskService::class.java)) }
        runCatching { app.stopService(Intent(app, McpService::class.java)) }
        runCatching { app.stopService(Intent(app, WechatService::class.java)) }
        runCatching { app.stopService(Intent(app, SandboxService::class.java)) }
        runCatching { app.stopService(Intent(app, ChatGptSignInService::class.java)) }
        (context as? Activity)?.finishAndRemoveTask()
        runCatching { app.getSystemService(NotificationManager::class.java)?.cancelAll() }
        scheduleExit(app)
    }

    /**
     * 用户又打开了 Poem:撤掉还没执行的退出,清掉退出标记,让胶囊和启动时略过的事(没结束的运行的善后、
     * 运行环境准备)照常。进程已经被结束、系统重新拉起来时走的也是这里。
     */
    fun resume(context: Context) {
        exit?.let(handler::removeCallbacks)
        exit = null
        val app = context.applicationContext as PoemApp
        val flags = FeatureFlags.get(app)
        if (!flags.quitRequested()) return
        flags.setQuitRequested(false)
        app.capsule.resume()
        app.resumeAfterQuit()
    }

    private fun scheduleExit(app: PoemApp) {
        exit?.let(handler::removeCallbacks)
        val r = Runnable {
            exit = null
            // 服务停下来时可能又发了一条「任务已中断」;收干净再走
            app.getSystemService(NotificationManager::class.java)?.cancelAll()
            Process.killProcess(Process.myPid())
        }
        exit = r
        handler.postDelayed(r, EXIT_DELAY_MS)
    }

    /** 给停服务、写对话留一点时间;用户看上去是点了就退,不会有明显停顿。 */
    private const val EXIT_DELAY_MS = 800L
}

