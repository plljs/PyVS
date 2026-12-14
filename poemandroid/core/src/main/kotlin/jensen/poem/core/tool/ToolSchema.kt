package jensen.poem.core.tool

import kotlinx.serialization.json.*
import java.io.ByteArrayOutputStream

internal data class NormalizedObjectSchema(val props: Map<String, JsonObject>, val required: List<String>)

/** Adapts external schemas to the parameter subset accepted by the model providers. */
internal object ToolSchema {
    private val stripped = setOf(
        "\$schema", "\$id", "\$defs", "definitions", "\$ref", "\$comment", "\$vocabulary",
        "\$anchor", "\$dynamicRef", "\$dynamicAnchor", "not", "if", "then", "else",
        "dependentSchemas", "dependentRequired", "dependencies", "patternProperties",
        "unevaluatedProperties", "unevaluatedItems", "propertyNames", "examples",
        "readOnly", "writeOnly", "deprecated", "contentEncoding", "contentMediaType",
    )

    fun normalizeObject(schema: JsonObject): NormalizedObjectSchema {
        val clean = node(schema, schema, emptySet(), 0, rootNode = true)
        val props = (clean["properties"] as? JsonObject).orEmpty()
            .mapValues { (_, v) -> v as? JsonObject ?: JsonObject(emptyMap()) }.toMutableMap()
        val required = strings(clean["required"])
        required.forEach { props.putIfAbsent(it, JsonObject(emptyMap())) }
        return NormalizedObjectSchema(props, required)
    }

    private fun node(raw: JsonObject, root: JsonObject, seen: Set<String>, depth: Int, rootNode: Boolean = false): JsonObject {
        if (raw.isEmpty()) return raw
        if (depth >= 8) return capped(raw)
        val ref = (raw["\$ref"] as? JsonPrimitive)?.contentOrNull
        if (ref != null) {
            val target = if (ref in seen) null else pointer(root, ref)
            val base = target?.let { node(it, root, seen + ref, depth + 1, rootNode) }
                ?: jsonObjectOf("type" to JsonPrimitive("string"))
            val siblings = node(JsonObject(raw - "\$ref"), root, seen + ref, depth + 1, rootNode)
            return merge(listOf(base, siblings), union = false)
        }
        val out = linkedMapOf<String, JsonElement>()
        for ((key, value) in raw) {
            when {
                key in stripped || key in setOf("allOf", "anyOf", "oneOf", "const") -> Unit
                key == "type" -> type(value)?.let { out[key] = JsonPrimitive(it) }
                key == "properties" && value is JsonObject -> out[key] = JsonObject(value.mapValues { (_, child) ->
                    (child as? JsonObject)?.let { node(it, root, seen, depth + 1) } ?: JsonObject(emptyMap())
                })
                key == "items" -> {
                    val child = (value as? JsonObject) ?: ((value as? JsonArray)?.firstOrNull() as? JsonObject)
                    out[key] = child?.let { node(it, root, seen, depth + 1) }?.takeIf { it.isNotEmpty() }
                        ?: jsonObjectOf("type" to JsonPrimitive("string"))
                }
                key == "required" -> strings(value).takeIf { it.isNotEmpty() }
                    ?.let { out[key] = JsonArray(it.map(::JsonPrimitive)) }
                key == "additionalProperties" -> if (value is JsonPrimitive && value.booleanOrNull != null) out[key] = value
                else -> out[key] = value // defaults and enums are data, never schemas
            }
        }
        raw["const"]?.takeUnless { it is JsonNull }?.let {
            out.putIfAbsent("enum", JsonArray(listOf(it)))
            primitiveType(it)?.let { inferred -> out.putIfAbsent("type", JsonPrimitive(inferred)) }
        }
        if ("type" !in out) {
            if ("properties" in out) out["type"] = JsonPrimitive("object")
            else if ("items" in out) out["type"] = JsonPrimitive("array")
        }
        var result = JsonObject(out)
        for (kind in listOf("allOf", "anyOf", "oneOf")) {
            val branches = (raw[kind] as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }
                .filterNot { it["type"] == JsonPrimitive("null") }
                .map { node(it, root, seen, depth + 1) }
            if (branches.isNotEmpty()) result = merge(listOf(merge(branches, kind != "allOf"), result), false)
        }
        val cleaned = result.toMutableMap()
        when (type(cleaned["type"])) {
            "array" -> cleaned.putIfAbsent("items", jsonObjectOf("type" to JsonPrimitive("string")))
            null, "object" -> {
                val props = cleaned["properties"] as? JsonObject
                if (!rootNode && props != null) {
                    val required = strings(cleaned["required"]).filter { it in props }
                    if (required.isEmpty()) cleaned.remove("required")
                    else cleaned["required"] = JsonArray(required.map(::JsonPrimitive))
                    if (props.isEmpty()) cleaned.remove("properties")
                }
            }
            else -> { cleaned.remove("properties"); cleaned.remove("required") }
        }
        return JsonObject(cleaned)
    }

    private fun merge(branches: List<JsonObject>, union: Boolean): JsonObject {
        if (branches.size == 1) return branches.single()
        val objects = branches.all { type(it["type"]) == "object" || "properties" in it || "required" in it || it.isEmpty() }
        if (union && !objects) {
            val types = branches.mapNotNull { type(it["type"]) }.distinct()
            val values = branches.flatMap { (it["enum"] as? JsonArray).orEmpty() }.distinct()
            if (types.size <= 1 && branches.all { it["enum"] is JsonArray }) {
                return JsonObject(branches.first() + ("enum" to JsonArray(values)))
            }
            val first = branches.first()
            if (types.size <= 1) return first
            val hint = "Accepts: ${types.joinToString(" | ")}"
            val desc = (first["description"] as? JsonPrimitive)?.contentOrNull
            return JsonObject(first + ("description" to JsonPrimitive(listOfNotNull(desc, hint).joinToString(". "))))
        }
        val out = linkedMapOf<String, JsonElement>()
        val props = linkedMapOf<String, JsonElement>()
        val required = if (union) branches.map { strings(it["required"]).toSet() }
            .reduce { a, b -> a.intersect(b) }.toList()
        else branches.flatMap { strings(it["required"]) }.distinct()
        branches.forEach { b ->
            b.forEach { (k, v) ->
                when (k) {
                    "properties" -> (v as? JsonObject)?.forEach { (pk, pv) ->
                        val previous = props[pk]
                        props[pk] = if (union && previous is JsonObject && pv is JsonObject && previous != pv)
                            merge(listOf(previous, pv), true) else pv
                    }
                    "required" -> Unit
                    "description" -> if ((v as? JsonPrimitive)?.contentOrNull?.isNotBlank() == true) out[k] = v
                    else -> if (!union || k !in out) out[k] = v
                }
            }
        }
        if (props.isNotEmpty()) { out["properties"] = JsonObject(props); out["type"] = JsonPrimitive("object") }
        if (required.isNotEmpty()) out["required"] = JsonArray(required.map(::JsonPrimitive))
        return JsonObject(out)
    }

    private fun capped(raw: JsonObject): JsonObject = buildJsonObject {
        val t = type(raw["type"]) ?: if ("properties" in raw) "object" else if ("items" in raw) "array" else "string"
        put("type", t)
        if (t == "array") put("items", jsonObjectOf("type" to JsonPrimitive("string")))
        raw["description"]?.let { put("description", it) }
    }

    private fun pointer(root: JsonObject, ref: String): JsonObject? {
        if (ref == "#") return root
        if (!ref.startsWith("#/")) return null
        var current: JsonElement = root
        // Decode the URI fragment before splitting JSON Pointer tokens; '+' is a literal plus.
        val decoded = percentDecode(ref.substring(2)) ?: return null
        for (token in decoded.split('/')) {
            val key = token.replace("~1", "/").replace("~0", "~")
            current = when (val value = current) {
                is JsonObject -> value[key] ?: return null
                is JsonArray -> value.getOrNull(key.toIntOrNull() ?: return null) ?: return null
                else -> return null
            }
        }
        return current as? JsonObject
    }

    private fun percentDecode(value: String): String? {
        val bytes = ByteArrayOutputStream()
        var index = 0
        while (index < value.length) {
            if (value[index] == '%') {
                if (index + 2 >= value.length) return null
                bytes.write(value.substring(index + 1, index + 3).toIntOrNull(16) ?: return null)
                index += 3
            } else {
                val end = value.indexOf('%', index).let { if (it < 0) value.length else it }
                val chunk = value.substring(index, end).toByteArray(Charsets.UTF_8)
                bytes.write(chunk, 0, chunk.size)
                index = end
            }
        }
        return bytes.toString("UTF-8")
    }

    private fun type(value: JsonElement?): String? = when (value) {
        is JsonPrimitive -> value.takeIf { it.isString }?.content?.takeUnless { it == "null" || it.isBlank() }
        is JsonArray -> value.firstNotNullOfOrNull(::type)
        else -> null
    }

    private fun primitiveType(value: JsonElement): String? = when (value) {
        is JsonObject -> "object"
        is JsonArray -> "array"
        is JsonPrimitive -> when {
            value.isString -> "string"
            value.booleanOrNull != null -> "boolean"
            value.longOrNull != null -> "integer"
            value.doubleOrNull != null -> "number"
            else -> null
        }
    }

    private fun strings(value: JsonElement?): List<String> = (value as? JsonArray).orEmpty()
        .mapNotNull { (it as? JsonPrimitive)?.takeIf { p -> p.isString && p.content.isNotBlank() }?.content }.distinct()

    private fun jsonObjectOf(vararg pairs: Pair<String, JsonElement>) = JsonObject(mapOf(*pairs))
}
