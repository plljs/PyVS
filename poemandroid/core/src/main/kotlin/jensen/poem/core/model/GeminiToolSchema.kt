package jensen.poem.core.model

import kotlinx.serialization.json.*

/** Gemini accepts an OpenAPI subset, while our internal tools also use JSON Schema. */
internal object GeminiToolSchema {
    private val rejected = setOf(
        "additionalProperties", "\$schema", "\$id", "\$defs", "definitions", "\$ref", "\$comment",
        "\$vocabulary", "\$anchor", "\$dynamicRef", "\$dynamicAnchor", "allOf", "not", "const",
        "dependentSchemas", "dependentRequired", "dependencies", "patternProperties", "propertyNames",
        "if", "then", "else", "unevaluatedProperties", "unevaluatedItems", "exclusiveMinimum",
        "exclusiveMaximum", "multipleOf", "contentEncoding", "contentMediaType", "readOnly", "writeOnly", "deprecated",
    )

    fun sanitize(schema: JsonElement, root: Boolean = true): JsonElement {
        if (schema !is JsonObject) return schema
        val out = linkedMapOf<String, JsonElement>()
        for ((key, value) in schema) {
            when {
                key in rejected -> Unit
                key == "properties" && value is JsonObject -> out[key] = JsonObject(value.mapValues { sanitize(it.value, false) })
                key == "type" && value is JsonArray -> {
                    val types = value.mapNotNull { (it as? JsonPrimitive)?.takeIf { p -> p.isString }?.content }
                    out[key] = JsonPrimitive(types.firstOrNull { it != "null" } ?: "string")
                    if ("null" in types && "nullable" !in schema) out["nullable"] = JsonPrimitive(true)
                }
                key == "type" && value == JsonPrimitive("null") -> {
                    out[key] = JsonPrimitive("string")
                    if ("nullable" !in schema) out["nullable"] = JsonPrimitive(true)
                }
                key == "enum" && value is JsonArray -> {
                    value.filter { it is JsonPrimitive && it.isString }.takeIf { it.isNotEmpty() }
                        ?.let { out[key] = JsonArray(it) }
                }
                key == "items" -> {
                    val item = value as? JsonObject ?: (value as? JsonArray)?.firstOrNull() as? JsonObject
                    out[key] = item?.let { sanitize(it, false) }
                        ?: buildJsonObject { put("type", "string") }
                }
                (key == "oneOf" || key == "anyOf") && value is JsonArray -> {
                    val branches = value.filterNot { (it as? JsonObject)?.get("type") == JsonPrimitive("null") }
                    if (branches.size < value.size && "nullable" !in schema) out["nullable"] = JsonPrimitive(true)
                    val clean = branches.map { sanitize(it, false) }
                    if (clean.size == 1 && clean[0] is JsonObject) {
                        (clean[0] as JsonObject).forEach { (k, v) -> out.putIfAbsent(k, v) }
                    } else if (clean.isNotEmpty()) out.putIfAbsent("anyOf", JsonArray(clean))
                }
                else -> out[key] = value // default, description, enum values are not schemas
            }
        }
        val constant = schema["const"] as? JsonPrimitive
        if (constant != null && constant !is JsonNull) {
            if (constant.isString) out.putIfAbsent("enum", JsonArray(listOf(constant)))
            val type = when {
                constant.isString -> "string"
                constant.booleanOrNull != null -> "boolean"
                constant.longOrNull != null -> "integer"
                constant.doubleOrNull != null -> "number"
                else -> null
            }
            type?.let { out.putIfAbsent("type", JsonPrimitive(it)) }
        }
        if ("type" !in out) {
            if ("items" in out) out["type"] = JsonPrimitive("array")
            else if ("properties" in out) out["type"] = JsonPrimitive("object")
        }
        val type = (out["type"] as? JsonPrimitive)?.contentOrNull
        if (type == "array") out.putIfAbsent("items", buildJsonObject { put("type", "string") })
        if (type != null && type != "object") {
            out.remove("properties"); out.remove("required")
        } else if (!root && type == "object") {
            val props = out["properties"] as? JsonObject
            if (props.isNullOrEmpty()) { out.remove("properties"); out.remove("required") }
            else (out["required"] as? JsonArray)?.let { required ->
                val kept = required.filter { it is JsonPrimitive && it.isString && it.content in props }
                if (kept.isEmpty()) out.remove("required") else out["required"] = JsonArray(kept)
            }
        }
        if (!root && out.isEmpty() && schema.isNotEmpty()) out["type"] = JsonPrimitive("string")
        return JsonObject(out)
    }
}
