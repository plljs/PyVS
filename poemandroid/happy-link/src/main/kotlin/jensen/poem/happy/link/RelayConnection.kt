package jensen.poem.happy.link

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.flow.first
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import kotlin.coroutines.resume

/**
 * Engine.IO v4 / Socket.IO v5 的文本帧,只做这里要用的几种:
 * `0{open}` `2`ping `3`pong `40{auth}`/`40{sid}` `44{err}` `42[...]` `42<id>[...]` `43<id>[...]`。
 */
internal object SocketFrames {
    sealed interface In {
        data object Open : In
        data object Ping : In
        data object Connected : In
        data object Rejected : In
        data class Event(val name: String, val args: List<JsonElement>) : In
        data class Ack(val id: Long, val args: List<JsonElement>) : In
    }

    fun connect(auth: JsonObject) = "40$auth"
    const val PONG = "3"

    fun event(ackId: Long?, name: String, payload: JsonElement): String =
        "42${ackId ?: ""}" + JsonArray(listOf(JsonPrimitive(name), payload))

    fun parse(text: String): In? {
        if (text.isEmpty()) return null
        return when (text[0]) {
            '0' -> In.Open
            '2' -> In.Ping
            '4' -> when (text.getOrNull(1)) {
                '0' -> In.Connected
                '4' -> In.Rejected
                '2' -> body(text, 2)?.let { (_, arr) ->
                    val name = (arr.firstOrNull() as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null
                    In.Event(name, arr.drop(1))
                }
                '3' -> body(text, 2)?.let { (id, arr) -> if (id == null) null else In.Ack(id, arr) }
                else -> null
            }
            else -> null
        }
    }

    private fun body(text: String, from: Int): Pair<Long?, List<JsonElement>>? {
        var i = from
        while (i < text.length && text[i].isDigit()) i++
        val id = if (i > from) text.substring(from, i).toLongOrNull() else null
        val arr = try {
            Json.parseToJsonElement(text.substring(i)) as? JsonArray
        } catch (_: Exception) {
            null
        } ?: return null
        return id to arr.toList()
    }
}

/**
 * 手机到中继服务器的一条 Socket.IO 连接(整个账号一条,`user-scoped`):收各会话的更新,发 RPC(权限批准、停止)。
 * 断线按退避重连;重连成功前 [connected] 为假,界面据此说"重连中"。令牌被拒([rejected])不再重试。
 */
class RelayConnection(
    private val account: RelayAccount,
    private val scope: CoroutineScope,
    client: OkHttpClient = OkHttpClient(),
    private val backoffMillis: (attempt: Int) -> Long = { minOf(1_000L shl minOf(it, 3), 8_000L) },
    /** 诊断信息(连不上的原因等),默认丢弃;App 把它接到日志里。 */
    private val diag: (String) -> Unit = {},
) {
    // Engine.IO 自己有心跳;OkHttp 的读超时会把空闲的长连接掐掉,所以关掉
    private val client = client.newBuilder().readTimeout(0, TimeUnit.MILLISECONDS).pingInterval(0, TimeUnit.MILLISECONDS).build()
    private val connectedFlow = MutableStateFlow(false)
    private val rejectedFlow = MutableStateFlow(false)
    private val updatesFlow = MutableSharedFlow<JsonObject>(extraBufferCapacity = 512)
    private val activityFlow = MutableSharedFlow<JsonObject>(extraBufferCapacity = 128)
    private val acks = ConcurrentHashMap<Long, CompletableDeferred<JsonElement?>>()
    private val counter = AtomicLong(1)
    @Volatile private var socket: WebSocket? = null
    private var job: Job? = null

    val connected: StateFlow<Boolean> = connectedFlow.asStateFlow()

    /** 服务器不认这个令牌(账号被清、服务器重置):要重新配对。 */
    val rejected: StateFlow<Boolean> = rejectedFlow.asStateFlow()

    /** 每条 `update` 事件的 body(`new-message`、`update-session`……)。 */
    val updates: SharedFlow<JsonObject> = updatesFlow.asSharedFlow()
    /** Desktop heartbeats are ephemeral, not persisted conversation updates. */
    val activity: SharedFlow<JsonObject> = activityFlow.asSharedFlow()

    private val kick = kotlinx.coroutines.channels.Channel<Unit>(kotlinx.coroutines.channels.Channel.CONFLATED)

    /**
     * 手动检测用:没连上就跳过退避立刻重连;[force] 时连接看似正常也强制断开重建
     * (半断的长连接不会自己发现,界面会一直判离线或收不到心跳)。
     */
    fun reconnect(force: Boolean = false) {
        if (rejectedFlow.value) return
        if (job?.isActive != true) { start(); return }
        if (connectedFlow.value && !force) return
        kick.trySend(Unit)
        if (force || socket != null && !connectedFlow.value) socket?.cancel()
    }

    fun start() {
        if (job?.isActive == true) return
        job = scope.launch { loop() }
    }

    fun close() {
        job?.cancel()
        job = null
        socket?.cancel()
        socket = null
        connectedFlow.value = false
        failAcks()
    }

    private suspend fun loop() {
        var attempt = 0
        while (!rejectedFlow.value) {
            val reached = try {
                runOnce()
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                false
            }
            connectedFlow.value = false
            failAcks()
            attempt = if (reached) 0 else attempt + 1
            if (!rejectedFlow.value) withTimeoutOrNull(backoffMillis(attempt)) { kick.receive() }
        }
    }

    private suspend fun runOnce(): Boolean = suspendCancellableCoroutine { cont ->
        var reached = false
        val finish = { if (cont.isActive) cont.resume(reached) }
        val request = Request.Builder().url(wsUrl(account.server)).header("X-Happy-Client", "poem-android").build()
        val ws = client.newWebSocket(request, object : WebSocketListener() {
            override fun onMessage(webSocket: WebSocket, text: String) {
                when (val frame = SocketFrames.parse(text)) {
                    SocketFrames.In.Open -> webSocket.send(SocketFrames.connect(buildJsonObject {
                        put("token", account.token)
                        put("clientType", "user-scoped")
                        put("happyClient", "poem-android")
                    }))
                    SocketFrames.In.Ping -> webSocket.send(SocketFrames.PONG)
                    SocketFrames.In.Connected -> { reached = true; connectedFlow.value = true }
                    SocketFrames.In.Rejected -> { rejectedFlow.value = true; webSocket.close(1000, null); finish() }
                    is SocketFrames.In.Event -> (frame.args.firstOrNull() as? JsonObject)?.let { data ->
                        when (frame.name) {
                            "update" -> (data["body"] as? JsonObject)?.let { updatesFlow.tryEmit(it) }
                            "ephemeral" -> if ((data["type"] as? JsonPrimitive)?.content == "activity") activityFlow.tryEmit(data)
                        }
                    }
                    is SocketFrames.In.Ack -> acks.remove(frame.id)?.complete(frame.args.firstOrNull())
                    null -> Unit
                }
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) { finish() }
            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                diag("ws failure: ${t::class.java.simpleName}: ${t.message} http=${response?.code}")
                finish()
            }
        })
        socket = ws
        cont.invokeOnCancellation { ws.cancel() }
    }

    private fun failAcks() {
        val pending = acks.values.toList()
        acks.clear()
        pending.forEach { it.complete(null) }
    }

    /**
     * 让电脑执行 [method](带会话前缀,如 `<sid>:permission`),[params] 是已加密的参数。
     * 返回电脑的加密应答;电脑不在线、没注册这个方法、超时都是 [RelayException]。
     */
    suspend fun rpc(method: String, params: String): String {
        // 刚启动或重连中:先等连上(最多 10 秒),而不是立刻失败
        if (!connectedFlow.value) {
            withTimeoutOrNull(10_000) { connectedFlow.first { it } }
        }
        val ws = socket
        if (ws == null || !connectedFlow.value) throw RelayException("Not connected to the server")
        val id = counter.getAndIncrement()
        val done = CompletableDeferred<JsonElement?>()
        acks[id] = done
        val payload = buildJsonObject {
            put("method", method)
            put("params", params)
        }
        if (!ws.send(SocketFrames.event(id, "rpc-call", payload))) {
            acks.remove(id)
            throw RelayException("Not connected to the server")
        }
        val answer = try {
            withTimeout(RPC_TIMEOUT_MS) { done.await() }
        } finally {
            acks.remove(id)
        } as? JsonObject ?: throw RelayException("The connection dropped before the computer answered")
        if ((answer["ok"] as? JsonPrimitive)?.content != "true") {
            throw RelayException((answer["error"] as? JsonPrimitive)?.content ?: "The computer did not answer")
        }
        return (answer["result"] as? JsonPrimitive)?.takeIf { it.isString }?.content.orEmpty()
    }

    companion object {
        private const val RPC_TIMEOUT_MS = 35_000L

        /** `http(s)://host[:port]` → `ws(s)://host[:port]/v1/updates/?EIO=4&transport=websocket`。 */
        fun wsUrl(server: String): String {
            val base = server.trimEnd('/')
            val ws = when {
                base.startsWith("https://") -> "wss://" + base.removePrefix("https://")
                base.startsWith("http://") -> "ws://" + base.removePrefix("http://")
                else -> throw RelayException("Unsupported server address")
            }
            return "$ws/v1/updates/?EIO=4&transport=websocket"
        }
    }
}
