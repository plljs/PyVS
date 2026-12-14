package jensen.poem.core.agent

import jensen.poem.core.safety.gate.ConfirmationRequest
import jensen.poem.core.safety.verify.AnswerSource

/** 按首轮清单的顺序编号（从 1 开始）；仅包含模型已用证据确认的目标。 */
data class GoalChecklist(val items: List<String>, val confirmed: Set<Int>, val stale: Boolean)

/** 不经模型、一下做好几步时的进度,任务卡片和通知据此写明在干什么。 */
sealed interface RunProgress {
    /** 照着记住的路线做,正在做第 [step]/[total] 步。 */
    data class Replay(val step: Int, val total: Int) : RunProgress
    /** 一次执行模型给的 [steps] 步(do_steps)。 */
    data class Batch(val steps: Int) : RunProgress
    /** 主模型随工作回报的任务数量/边界进度;[name] 与 [boundary] 已按用户语言书写。 */
    data class Task(val name: String, val done: Int?, val total: Int?, val boundary: String?, val goals: GoalChecklist? = null) : RunProgress {
        val display: String get() = listOfNotNull(
            name.ifBlank { null },
            done?.let { d -> total?.let { "$d/$it" } ?: d.toString() },
            boundary?.ifBlank { null },
        ).joinToString(" · ")
    }
    /**
     * 另一个任务正用着 [app](界面上的名字),这一步停下来等它放开(打开 App 时模型要了等)。
     * 只是在等别的任务,不要用户做什么:界面上照样算在干活,不算「要你处理」。
     */
    data class WaitingForApp(val app: String) : RunProgress
}

sealed interface TaskState {
    /** 收尾了的几种:回答了、失败了、取消了。 */
    sealed interface Terminal : TaskState
    /** 还没开始运行。 */
    data object Idle : TaskState
    /**
     * [note] 是模型最近一句话,没有话时是最近调用的工具名。
     * [tool] 是这一步要调用的工具;为空表示这一步还在等模型回复(此时 [note] 仍是上一步的)。
     * [progress] 非空时这一步不经模型连做几步(回放路线、批量执行)。
     * [reason] 是模型给这次调用写的用意(调用参数里的 reason);没写时为 null。
     * [narration] 是模型随这次调用写的话(进度说明,不是回答);界面上「在做什么」先用它,没有再用 [reason]。
     * [preview] 是当前模型请求已流出的可见文字，尚未确认是最终答复还是工具进度。
     * [mcpConnector] 是此刻正在调用的外部 MCP 连接器(配置里的名字);只在调用进行期间非空。
     */
    data class Running(
        val step: Int, val note: String, val tool: String? = null, val progress: RunProgress? = null, val reason: String? = null,
        val narration: String? = null,
        val preview: String? = null,
        val mcpConnector: String? = null,
    ) : TaskState
    /** 一个能力的前置条件此刻不满足,停在这里等(见 [GateReason]);条件满足或用户点了继续后恢复 Running。 */
    data class Held(val reason: GateReason) : TaskState
    /** 付款时 [item]/[amount]/[address] 在接管卡片上单独列出;用 [AgentLoop.resumeAfterTakeover] 交回结局。 */
    data class WaitingTakeover(
        val reason: String, val message: String,
        val item: String? = null, val amount: String? = null, val address: String? = null,
    ) : TaskState
    data class WaitingInput(val prompt: String, val options: List<String>? = null) : TaskState
    /**
     * 等用户同意一次要花钱的操作(只能同意这一次);用 [AgentLoop.answerConfirmation] 回答,等到回答、取消或超时(超时按不同意)。
     */
    data class WaitingConfirmation(val request: ConfirmationRequest) : TaskState
    /**
     * 模型不带工具调用的回复就是 [answer](原样给用户看)。核对有三种结果:
     * [reviewed] 为 false 是什么也没核对(聊天、回答里没有可核对的值、也没请核查模型),这时 [verified] 也是 false,界面不打标;
     * 核对过而且都对上时 [verified] 为 true;核对过却没能核实时 [verified] 为 false,[note] 是原因。
     * [unconfirmed] 是退回一次后仍没对上的那几处(回答照样交出,这几处标成未确认)。
     * [sources] 是代码从证据账本里找到的、支撑回答的那几次读取(模型不写依据)。
     * 学东西(经验路线、个人技能、App 知识)看判过的结局,不看这里的核对,见 [LearnGate]。
     */
    data class Succeeded(
        val answer: String, val verified: Boolean = true, val note: String? = null,
        val sources: List<AnswerSource> = emptyList(), val unconfirmed: List<String> = emptyList(),
        val reviewed: Boolean = true,
    ) : Terminal {
        /** 核对过却没能核实(界面标出、评测记成 unverified)。 */
        val doubtful: Boolean get() = reviewed && !verified
    }
    /** [kind] 由产生失败的代码自己给出,不从 [reason] 文字里猜。 */
    data class Failed(val reason: String, val kind: FailKind, val code: FailureCode? = null) : Terminal
    data object Cancelled : Terminal
}

/**
 * 为什么停下来等:由给出这个前置条件的能力定(核心不认识具体是什么)。[code] 是运行记录里 state 事件的名字,
 * [why] 是给用户看的说明(可为空),[resumable] 为 true 时用户可以点「继续」,否则条件满足后自动继续。
 * [needsYou] 为 true 时要用户在手机上动一下手才能接着做(界面上算「要你处理」,不只是等条件)。
 */
data class GateReason(val code: String, val why: String = "", val resumable: Boolean = false, val needsYou: Boolean = false) {
    /** 还没开始、排在开始队列里(并行已满、同一对话已有任务):轮到时自动开始,点「继续」不能让它插队。 */
    val queued: Boolean get() = code == QUEUED

    companion object {
        const val QUEUED = "queued"

        /** 排队等开始;[why] 是给用户看的那句(比如前面还有几个任务)。 */
        fun queued(why: String) = GateReason(QUEUED, why)
    }
}

/** 程序生成的失败原因，供界面选择对应的本地化文案。 */
enum class FailureCode { ModelRateLimited }

/** 任务失败的来源。 */
enum class FailKind {
    /** Agent 调用 end_not_done,如实说做不成。 */
    GaveUp,
    /** 模型调用出错、返回异常,或停止操作却没有给出结果。 */
    Model,
    /** 操作保护触发,安全停止。 */
    Guard,
    StepLimit,
    /** 每任务或每服务商的 Token 预算用完；不再发收尾请求。 */
    TokenLimit,
    /** 定时任务跑过了设置里的最长运行时间,停下;和预算用完一样,说明不了做法灵不灵。 */
    TimeLimit,
    /** 运行环境不满足或出错(手机操作助手、无障碍、没配模型、虚拟屏断开等)。 */
    Environment,
    /**
     * 已受理,执行它的任务服务或进程中途没了(被系统停掉、进程被杀)。
     * 打分和运行环境出错一样不算 Agent 的错;学东西、技能试用都不当成做不成(只有 [GaveUp]、[StepLimit] 算)。
     */
    Interrupted,
}

