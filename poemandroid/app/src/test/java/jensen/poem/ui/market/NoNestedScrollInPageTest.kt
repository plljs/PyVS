package jensen.poem.ui.market

import java.io.File
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * PageScaffold 自己就是一个可垂直滚动的 Column。在它的内容里再放 LazyColumn 或 verticalScroll，
 * Compose 会因“无限最大高度”直接抛 IllegalStateException，应用闪退（真机上市场列表和详情页都因此崩过）。
 *
 * 这是源码级检查：用到 PageScaffold 的市场页面，不允许出现 LazyColumn / verticalScroll(。
 * 横向的 LazyRow 不受影响。
 */
class NoNestedScrollInPageTest {
    private val dir = listOf(
        File("src/main/java/jensen/poem/ui/market"),
        File("app/src/main/java/jensen/poem/ui/market"),
    ).first { it.isDirectory }

    @Test fun marketPagesDoNotNestVerticalScrollInsidePageScaffold() {
        val offenders = dir.listFiles { f -> f.extension == "kt" }.orEmpty()
            .filter { "PageScaffold(" in it.readText() }
            .flatMap { file ->
                file.readLines().withIndex()
                    .filter { (_, line) ->
                        val code = line.substringBefore("//")
                        "LazyColumn(" in code || "verticalScroll(" in code
                    }
                    .map { "${file.name}:${it.index + 1}: ${it.value.trim()}" }
            }
        assertTrue("PageScaffold 里不能再嵌可垂直滚动的容器：\n" + offenders.joinToString("\n"), offenders.isEmpty())
    }
}
