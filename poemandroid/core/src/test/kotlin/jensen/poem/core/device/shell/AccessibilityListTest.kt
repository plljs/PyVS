package jensen.poem.core.device.shell

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AccessibilityListTest {
    private val poem = PermissionCommands.accessibilityService("jensen.poem")
    private val poemLong = "jensen.poem/jensen.poem.a11y.PoemAccessibilityService"
    private val other = "com.example.reader/.ReaderService"
    private val other2 = "org.sample.keys/org.sample.keys.KeyService"

    @Test
    fun emptyOrUnsetValues() {
        listOf(null, "", "   ", "null", "null\n", ":", " : ").forEach { raw ->
            assertEquals("raw=$raw", emptyList<String>(), AccessibilityList.entries(raw))
            assertFalse(AccessibilityList.contains(raw, poem))
            assertEquals(poem, AccessibilityList.with(raw, poem))
            assertEquals("", AccessibilityList.without(raw, poem))
        }
    }

    @Test
    fun appendKeepsOtherServicesInOrder() {
        assertEquals("$other:$poem", AccessibilityList.with(other, poem))
        assertEquals("$other:$other2:$poem", AccessibilityList.with("$other:$other2\n", poem))
    }

    @Test
    fun alreadyPresentIsNotDuplicated() {
        assertEquals("$other:$poem", AccessibilityList.with("$other:$poem", poem))
        // 系统里存的是完整类名写法,也算已经有了
        assertEquals("$poemLong:$other", AccessibilityList.with("$poemLong:$other", poem))
        assertTrue(AccessibilityList.contains(poemLong, poem))
    }

    @Test
    fun removeKeepsOthersAndHandlesBothSpellings() {
        assertEquals("$other:$other2", AccessibilityList.without("$other:$poem:$other2", poem))
        assertEquals(other, AccessibilityList.without("$poemLong:$other", poem))
        assertEquals(other, AccessibilityList.without(other, poem))
        assertEquals("", AccessibilityList.without(poem, poem))
    }

    @Test
    fun strayColonsAndSpacesAreCleanedUp() {
        assertEquals("$other:$other2:$poem", AccessibilityList.with(":$other:: $other2 :", poem))
        assertEquals("$other:$other2", AccessibilityList.without("$other::$poem:$other2:", poem))
    }

    @Test
    fun differentServiceOfSamePackageIsNotConfused() {
        val sibling = "jensen.poem/.a11y.OtherService"
        assertFalse(AccessibilityList.contains(sibling, poem))
        assertEquals(sibling, AccessibilityList.without("$sibling:$poem", poem))
    }
}
