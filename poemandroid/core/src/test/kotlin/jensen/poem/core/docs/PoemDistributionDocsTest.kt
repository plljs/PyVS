package jensen.poem.core.docs

import java.io.File
import org.junit.Assert.assertTrue
import org.junit.Test

/** Product installation instructions must not redirect Poem users to an upstream APK or author. */
class PoemDistributionDocsTest {
    private val root = File("..").canonicalFile

    @Test fun productGuidesDoNotUseUpstreamDistributionOrContactLinks() {
        val files = listOf(File(root, "README.md")) +
            File(root, "docs").walkTopDown().filter {
                it.isFile && it.extension == "md" &&
                    it.relativeTo(File(root, "docs")).invariantSeparatorsPath.substringBefore('/') !in
                    setOf("dev", "codebase", "experience")
            }.toList() +
            File(root, ".github").listFiles().orEmpty().filter { it.name.startsWith("CONTRIBUTING") }
        val upstream = Regex("(?i)https?://[^\\s<>\"]*(?:wangzan101|trendshift\\.io/repositories/326940|x\\.com/i/chat/group_join/g2116926829198246025)")
        val bad = files.flatMap { f -> upstream.findAll(f.readText()).map { "${f.relativeTo(root)}: ${it.value}" }.toList() }
        assertTrue("Poem distribution/contact addresses are unconfigured:\n${bad.joinToString("\n")}", bad.isEmpty())
    }
}
