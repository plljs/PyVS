package jensen.poem.ui

import androidx.compose.ui.text.LinkAnnotation
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LinkKindsTest {
    @Test fun classify() {
        assertEquals(LinkKind.Web, LinkKinds.classify("https://example.com/a?b=1"))
        assertEquals(LinkKind.Web, LinkKinds.classify("HTTP://example.com"))
        assertEquals(LinkKind.Mail, LinkKinds.classify("mailto:a@b.c"))
        assertEquals(LinkKind.Tel, LinkKinds.classify("tel:123"))
        assertEquals(LinkKind.Local, LinkKinds.classify("C:\\Users\\me\\a.txt"))
        assertEquals(LinkKind.Local, LinkKinds.classify("C:/Users/me/a.txt"))
        assertEquals(LinkKind.Local, LinkKinds.classify("/home/me/a.txt"))
        assertEquals(LinkKind.Local, LinkKinds.classify("file:///tmp/a"))
        assertEquals(LinkKind.Local, LinkKinds.classify("\\\\server\\share"))
        assertEquals(LinkKind.Local, LinkKinds.classify("./src/a.rs"))
        assertEquals(LinkKind.Other, LinkKinds.classify("javascript:alert(1)"))
        assertEquals(LinkKind.Other, LinkKinds.classify("example.com"))
        assertEquals(LinkKind.Other, LinkKinds.classify(""))
    }

    @Test fun findUrlsTrimsPunctuation() {
        fun urls(s: String) = LinkKinds.findUrls(s).map { s.substring(it.first, it.last + 1) }
        assertEquals(listOf("https://a.com/x"), urls("see https://a.com/x."))
        assertEquals(listOf("https://a.com/x"), urls("(https://a.com/x)"))
        assertEquals(listOf("https://en.wikipedia.org/wiki/A_(b)"), urls("https://en.wikipedia.org/wiki/A_(b)"))
        assertEquals(listOf("https://a.com", "http://b.org/p"), urls("先看 https://a.com,再看 http://b.org/p;"))
        assertEquals(emptyList<String>(), urls("http:// nothing"))
        assertEquals(emptyList<String>(), urls("no links here"))
    }

    @Test fun codeFolding() {
        val short = (1..LinkKinds.COLLAPSE_LINES).joinToString("\n") { "l$it" }
        val long = (1..LinkKinds.COLLAPSE_LINES + 1).joinToString("\n") { "l$it" }
        assertFalse(LinkKinds.collapsible(short))
        assertTrue(LinkKinds.collapsible(long))
        assertEquals(LinkKinds.COLLAPSE_LINES + 1, LinkKinds.lineCount(long))
        assertEquals(LinkKinds.PREVIEW_LINES, LinkKinds.preview(long).lines().size)
        assertEquals(0, LinkKinds.lineCount(""))
    }

    @Test fun markdownGetsBareUrlLinksAndFencedCodeIsKept() {
        val blocks = MarkdownModel.parse("看 https://example.com/x。\n\n```kotlin\nval a = 1\n```")
        val para = (blocks[0] as MdBlock.Para).text
        val links = para.getLinkAnnotations(0, para.length)
        assertEquals(1, links.size)
        assertEquals("https://example.com/x", (links.single().item as LinkAnnotation.Url).url)
        val code = blocks[1] as MdBlock.Code
        assertEquals("kotlin", code.info)
        assertEquals("val a = 1", code.code)
        val md = (MarkdownModel.parse("[官网](https://example.com)").single() as MdBlock.Para).text
        assertEquals(1, md.getLinkAnnotations(0, md.length).size)
    }
}
