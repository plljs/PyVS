package jensen.poem.task

import jensen.poem.R
import jensen.poem.core.agent.FailureCode
import jensen.poem.core.agent.TaskState
import jensen.poem.i18n.tr

/** Translate structured failures before publishing or saving the result. */
internal fun localizeTaskFailure(state: TaskState): TaskState {
    if (state !is TaskState.Failed) return state
    val reason = when (state.code) {
        FailureCode.ModelRateLimited -> tr(R.string.task_model_rate_limited)
        null -> return state
    }
    return state.copy(reason = reason)
}
