package jensen.poem.core.tool

import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class ToolSchemaTest {
    private fun normalize(text: String) = ToolSchema.normalizeObject(Json.parseToJsonElement(text).jsonObject)

    @Test fun resolvesLocalReferencesAndKeepsOwnReasonCallable() {
        val result = normalize("""{
            "${'$'}defs":{"Options":{"type":"object","properties":{"reason":{"type":"string"}},"required":["reason","omitted"]}},
            "${'$'}ref":"#/${'$'}defs/Options"
        }""")
        assertEquals(setOf("reason", "omitted"), result.props.keys)
        assertEquals(listOf("reason", "omitted"), result.required)
        val def = ToolDef.fromSchema("test", "test", Json.parseToJsonElement("""{"required":["reason"]}""").jsonObject)
        assertTrue(def.ownReason)
        assertTrue("reason" in def.allowed)
    }

    @Test fun unionsIntersectRequiredWhileAllOfCombinesThem() {
        val union = normalize("""{"oneOf":[
            {"type":"object","properties":{"a":{"const":"x"}},"required":["a"]},
            {"type":"object","properties":{"b":{"type":["null","array"]}},"required":["b"]}
        ]}""")
        assertEquals(setOf("a", "b"), union.props.keys)
        assertTrue(union.required.isEmpty())
        assertEquals(JsonPrimitive("array"), union.props.getValue("b")["type"])
        assertNotNull(union.props.getValue("b")["items"])
        val all = normalize("""{"allOf":[{"properties":{"a":{}},"required":["a"]},{"properties":{"b":{}},"required":["b"]}]}""")
        assertEquals(listOf("a", "b"), all.required)
    }

    @Test fun refsSupportUnicodeEscapesLiteralPlusAndCycles() {
        val result = normalize("""{
            "${'$'}defs":{"中文+a/b~":{"type":"integer"},"cycle":{"${'$'}ref":"#/${'$'}defs/cycle"}},
            "properties":{"n":{"${'$'}ref":"#/${'$'}defs/%E4%B8%AD%E6%96%87+a~1b~0"},"recursive":{"${'$'}ref":"#/${'$'}defs/cycle"}}
        }""")
        assertEquals(JsonPrimitive("integer"), result.props.getValue("n")["type"])
        assertEquals(JsonPrimitive("string"), result.props.getValue("recursive")["type"])
    }

    @Test fun literalDefaultsAndPropertyNamesArePreserved() {
        val result = normalize("""{"properties":{"${'$'}ref":{"type":"object","default":{"${'$'}ref":"literal","if":true}},"array":{"type":"array"}}}""")
        assertTrue("${'$'}ref" in result.props)
        assertEquals(JsonPrimitive("literal"), result.props.getValue("${'$'}ref")["default"]!!.jsonObject["${'$'}ref"])
        assertNotNull(result.props.getValue("array")["items"])
    }
}
