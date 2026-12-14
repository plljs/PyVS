package jensen.poem.core.screen.uistate

import jensen.poem.core.run.SKIPPED_FOR_NEW_MESSAGE
import jensen.poem.core.tool.FAILURE_MESSAGES
import jensen.poem.core.tool.ToolExecution
import jensen.poem.core.tool.fail
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/** 这个网站本任务里看的页、这个 App 换的屏到了上限:不再换页、换屏(见 [PageLimitReached])。 */
const val PAGE_LIMIT = "page_limit"

/** 换页、换屏之前的停留没让这个动作做:调用方不做它,按 [code] 报(见 [dwellStopped])。网页([jensen.poem.core.cap.web.PageDwell])和 App 里(手机能力的停留)共用。 */
internal sealed class DwellStop(message: String) : Exception(message) {
    abstract val code: String
    /** 附在说明后面的细节;没有为 null。 */
    open val detail: String? get() = null
}

/** 本任务里这个网站来的页、限制浏览快慢的这个 App 换的屏到了上限:不再换页、换屏,先回答或问用户。[site] 是网站主机名或 App 包名。 */
internal class PageLimitReached(val site: String, val pages: Int, val cap: Int, val scope: Scope) :
    DwellStop("Poem reached its per-task ${scope.label} budget for $site ($pages/$cap).") {
    enum class Scope(val wireName: String, val label: String) {
        APP_SCREENS("app_screens", "app screen"),
        WEB_PAGES("web_pages", "web page"),
    }

    override val code get() = PAGE_LIMIT
    override val detail get() = message
}

/** 停留中用户插了话:这次不做,先读那句话。 */
internal class DwellInterrupted : DwellStop("The pause before this action was cut short by a new message from the user.") {
    override val code get() = SKIPPED_FOR_NEW_MESSAGE
}

/** 不做这个动作的工具结果:说明为什么停、接下来怎么办(到上限时附上这个网站、App 看了几页)。 */
internal fun dwellStopped(e: DwellStop): ToolExecution {
    val failure = fail(e.code, listOfNotNull(FAILURE_MESSAGES.getValue(e.code), e.detail).joinToString(" "))
    if (e !is PageLimitReached) return failure
    val budget = buildJsonObject {
        put("scope", e.scope.wireName)
        put("target", e.site)
        put("used", e.pages)
        put("limit", e.cap)
    }
    return failure.with(content = JsonObject(failure.content + ("navigationBudget" to budget)))
}
