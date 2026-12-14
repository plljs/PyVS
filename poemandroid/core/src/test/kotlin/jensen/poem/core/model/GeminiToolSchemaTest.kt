package jensen.poem.core.model

import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class GeminiToolSchemaTest {
    @Test fun transformsNullableTypesAndPreservesArbitraryObjectsAndDefaults() {
        val raw = Json.parseToJsonElement("""{"type":"object","properties":{
            "optional":{"type":["string","null"]},
            "args":{"type":"object","additionalProperties":true},
            "choice":{"oneOf":[{"const":"yes"},{"type":"null"}]},
            "array":{"type":"array"},
            "default":{"type":"object","default":{"additionalProperties":true,"type":["x","y"]}}
        }}""")
        val props = GeminiToolSchema.sanitize(raw).jsonObject["properties"]!!.jsonObject
        assertEquals(JsonPrimitive(true), props["optional"]!!.jsonObject["nullable"])
        assertEquals(JsonPrimitive("object"), props["args"]!!.jsonObject["type"])
        assertFalse("additionalProperties" in props["args"]!!.jsonObject)
        assertEquals(JsonArray(listOf(JsonPrimitive("yes"))), props["choice"]!!.jsonObject["enum"])
        assertEquals(JsonPrimitive(true), props["choice"]!!.jsonObject["nullable"])
        assertNotNull(props["array"]!!.jsonObject["items"])
        assertEquals(raw.jsonObject["properties"]!!.jsonObject["default"]!!.jsonObject["default"], props["default"]!!.jsonObject["default"])
    }
}
