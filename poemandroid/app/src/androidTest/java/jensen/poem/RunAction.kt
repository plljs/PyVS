package jensen.poem

import jensen.poem.core.action.ActionExecutor
import jensen.poem.core.action.ActionRecorder
import jensen.poem.core.action.Origin
import jensen.poem.core.action.execution
import jensen.poem.core.safety.guard.OperationGuards
import jensen.poem.core.model.Part
import jensen.poem.core.run.record.RunSink
import jensen.poem.core.tool.ToolDispatcher
import jensen.poem.core.tool.ToolExecution

/** 设备测试里直接做一个工具调用:和产品一样经执行入口(不配确认关卡,不等锁屏)。 */
suspend fun ToolDispatcher.runAction(call: Part.ToolCall): ToolExecution =
    ActionExecutor(this, OperationGuards(), null, gate = {}, recorder = ActionRecorder(RunSink.NONE)).run(call, Origin.Model(0)).execution()
