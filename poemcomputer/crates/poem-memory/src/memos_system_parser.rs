//! Native SystemParser: system prompts are provenance, only tool definitions are memories.
use crate::{memos::TextualMemoryItem, memos_scheduler::UserContext};
use serde_json::{Value, json};

fn content(message: &Value) -> &str {
    message["content"]
        .as_str()
        .or_else(|| message["content"]["text"].as_str())
        .unwrap_or("")
}
fn checked_content(message: &Value) -> Result<&str, String> {
    match message.get("content") {
        None => Ok(""),
        Some(Value::String(text)) => Ok(text),
        Some(Value::Object(content)) => match content.get("text") {
            None => Ok(""),
            Some(Value::String(text)) => Ok(text),
            _ => Err("system content text must be a string".into()),
        },
        _ => Err("system content must be a string or text object".into()),
    }
}
fn schema_regex() -> regex::Regex {
    regex::Regex::new(r"(?s)<tool_schema>(.*?)</tool_schema>").expect("constant schema pattern")
}
pub fn create_source(message: &Value, _info: &Value) -> Result<Value, String> {
    let text = checked_content(message)?;
    let pattern = schema_regex();
    let schema = pattern
        .captures(text)
        .map(|capture| capture[1].to_owned())
        .unwrap_or_default();
    let omitted = pattern
        .replace_all(text, "<tool_schema>omitted</tool_schema>")
        .into_owned();
    crate::memos_item_metadata::source_message(json!({"type":"chat","role":"system","chat_time":message["chat_time"],"message_id":message["message_id"],"content":omitted,"tool_schema":schema,"lang":crate::memos_scene::detect_lang(&omitted)}).as_object().unwrap())
}
pub fn rebuild_from_source(source: &Value) -> Value {
    json!({"role":"system","content":source["tool_schema"].as_str().unwrap_or(""),"chat_time":source["chat_time"],"message_id":source["message_id"]})
}
/// Upstream fast parsing deliberately produces no memories, even with a schema.
/// `preprocess_fast` exposes the otherwise discarded compression result for callers.
pub fn parse_fast() -> Vec<TextualMemoryItem> {
    Vec::new()
}

/// Parse JSON first, then the safe Python literal syntax used by ast.literal_eval.
/// Invalid input or non-list top-level values are skipped by the upstream parser.
fn schemas(text: &str) -> Option<Vec<Value>> {
    let value = serde_json::from_str(text)
        .ok()
        .or_else(|| Literal::parse_list(text).ok())?;
    value.as_array().cloned()
}
fn first_layer(value: &Value) -> Value {
    match value {
        Value::Array(values) => Value::Array(values.iter().map(first_layer).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| {
                    let simplified = if key == "properties" && value.is_object() {
                        Value::Object(
                            value
                                .as_object()
                                .unwrap()
                                .iter()
                                .map(|(name, parameter)| {
                                    let parameter = match parameter.as_object() {
                                        Some(fields) => Value::Object(
                                            fields
                                                .iter()
                                                .filter(|(key, _)| {
                                                    matches!(
                                                        key.as_str(),
                                                        "type" | "enum" | "required"
                                                    )
                                                })
                                                .map(|(key, value)| (key.clone(), value.clone()))
                                                .collect(),
                                        ),
                                        None => parameter.clone(),
                                    };
                                    (name.clone(), parameter)
                                })
                                .collect(),
                        )
                    } else {
                        first_layer(value)
                    };
                    (key.clone(), simplified)
                })
                .collect(),
        ),
        _ => value.clone(),
    }
}
fn remove_descriptions(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.remove("description");
            for value in fields.values_mut() {
                remove_descriptions(value);
            }
        }
        Value::Array(values) => {
            for value in values {
                remove_descriptions(value);
            }
        }
        _ => {}
    }
}
fn python_str(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        _ => value.to_string(),
    }
}
fn falsy(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(value) => !value,
        Value::Number(value) => value.as_f64() == Some(0.),
        Value::String(value) => value.is_empty(),
        Value::Array(value) => value.is_empty(),
        Value::Object(value) => value.is_empty(),
    }
}
/// Mirrors first-block, first-replacement compression in parse_fast.
/// Invalid literals leave the input untouched; malformed tool objects report errors.
pub fn preprocess_fast(message: &Value) -> Result<String, String> {
    let text = checked_content(message)?;
    let pattern = schema_regex();
    let Some(capture) = pattern.captures(text) else {
        return Ok(text.into());
    };
    let Some(tools) = schemas(&capture[1]) else {
        return Ok(text.into());
    };
    let mut simple = first_layer(&Value::Array(tools));
    remove_descriptions(&mut simple);
    let mut lines = Vec::new();
    for tool in simple.as_array().unwrap() {
        if falsy(tool) {
            continue;
        }
        let mut tool = tool
            .as_object()
            .ok_or("tool schema entries must be objects")?;
        if tool.get("type").and_then(Value::as_str) == Some("function")
            && tool.contains_key("function")
        {
            let function = &tool["function"];
            if falsy(function) {
                continue;
            }
            tool = function.as_object().ok_or("function must be an object")?;
        }
        let name = tool
            .get("name")
            .map(python_str)
            .unwrap_or_else(|| "unknown".into());
        let empty = serde_json::Map::new();
        let params = match tool.get("parameters") {
            Some(value) => value.as_object().ok_or("parameters must be an object")?,
            None => &empty,
        };
        let properties = match params.get("properties") {
            Some(value) => value.as_object().ok_or("properties must be an object")?,
            None => &empty,
        };
        let mut formatted = Vec::new();
        for (name, info) in properties {
            let mut kind = info
                .get("type")
                .map(python_str)
                .unwrap_or_else(|| "any".into());
            if let Some(enums) = info.get("enum").filter(|value| !value.is_null()) {
                let enums = enums.as_array().ok_or("enum must be a list")?;
                kind = format!(
                    "{kind}[{}]",
                    enums.iter().map(python_str).collect::<Vec<_>>().join(", ")
                );
            }
            formatted.push(format!("{name} ({kind})"));
        }
        let required = match params.get("required") {
            Some(value) if !value.is_null() => value
                .as_array()
                .ok_or("required must be a list")?
                .iter()
                .map(python_str)
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        let required = if required.is_empty() {
            String::new()
        } else {
            format!("(required: {})", required.join(", "))
        };
        lines.push(format!("{name}: [{}]{required}", formatted.join(", ")));
    }
    let original = capture.get(0).unwrap();
    Ok(format!(
        "{}<tool_schema>{}</tool_schema>{}",
        &text[..original.start()],
        lines.join("\n"),
        &text[original.end()..]
    ))
}
/// Python json.dumps(..., ensure_ascii=False) spacing, including nested values.
fn memory_json(value: &Value) -> String {
    match value {
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(memory_json)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(values) => format!(
            "{{{}}}",
            values
                .iter()
                .map(|(key, value)| format!(
                    "{}: {}",
                    serde_json::to_string(key).unwrap(),
                    memory_json(value)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => value.to_string(),
    }
}
fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(fields) => {
            let mut keys: Vec<_> = fields.keys().collect();
            keys.sort();
            format!(
                "{{{}}}",
                keys.into_iter()
                    .map(|key| format!(
                        "{}:{}",
                        serde_json::to_string(key).unwrap(),
                        canonical_json(&fields[key])
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(canonical_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
        _ => value.to_string(),
    }
}
pub fn parse_fine(
    message: &Value,
    info: &Value,
    context: Option<&UserContext>,
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
) -> Result<Vec<TextualMemoryItem>, String> {
    let Some(schemas) = schemas(content(message)) else {
        return Ok(Vec::new());
    };
    let mut information = info
        .as_object()
        .cloned()
        .ok_or("system parser info must be an object")?;
    let user = information.remove("user_id").unwrap_or_else(|| json!(""));
    let session = information
        .remove("session_id")
        .unwrap_or_else(|| json!(""));
    let mut seen = std::collections::BTreeSet::new();
    let mut output = Vec::new();
    for schema in schemas {
        // Canonical object order provides collision-free equality without a hash digest.
        let identity = canonical_json(&schema);
        if !seen.insert(identity) {
            continue;
        }
        let memory = memory_json(&schema);
        let vectors = embed(&[memory.clone()])?;
        if vectors.len() != 1
            || vectors[0].is_empty()
            || vectors[0].iter().any(|number| !number.is_finite())
        {
            return Err("system schema embedding must be one finite nonempty vector".into());
        }
        let mut item = TextualMemoryItem::new(&memory);
        item.metadata = crate::memos_item_metadata::tree_metadata(json!({"user_id":user,"session_id":session,"memory_type":"ToolSchemaMemory","status":"activated","embedding":vectors[0],"info":information,"manager_user_id":context.and_then(|context|context.manager_user_id.as_ref()),"project_id":context.and_then(|context|context.project_id.as_ref())}).as_object().unwrap())?;
        output.push(item);
    }
    Ok(output)
}

// Restricted recursive literal interpreter: no names, calls, attributes, or execution.
struct Literal {
    chars: Vec<char>,
    index: usize,
    depth: usize,
    top_tuple: bool,
}
impl Literal {
    fn parse_list(text: &str) -> Result<Value, String> {
        let (value, tuple) = Self::parse_kind(text)?;
        if tuple {
            return Err("tool schema must be a list, not a tuple".into());
        }
        Ok(value)
    }
    #[cfg(test)]
    fn parse(text: &str) -> Result<Value, String> {
        Self::parse_kind(text).map(|(value, _)| value)
    }
    fn parse_kind(text: &str) -> Result<(Value, bool), String> {
        let mut parser = Self {
            chars: text.chars().collect(),
            index: 0,
            depth: 0,
            top_tuple: false,
        };
        let value = parser.value()?;
        parser.space();
        if parser.index != parser.chars.len() {
            return Err("trailing Python literal input".into());
        }
        Ok((value, parser.top_tuple))
    }
    fn space(&mut self) {
        loop {
            while self
                .chars
                .get(self.index)
                .is_some_and(|c| c.is_whitespace())
            {
                self.index += 1;
            }
            if self.chars.get(self.index) == Some(&'#') {
                while self.chars.get(self.index).is_some_and(|c| *c != '\n') {
                    self.index += 1;
                }
            } else {
                break;
            }
        }
    }
    fn take(&mut self, c: char) -> bool {
        self.space();
        if self.chars.get(self.index) == Some(&c) {
            self.index += 1;
            true
        } else {
            false
        }
    }
    fn value(&mut self) -> Result<Value, String> {
        self.space();
        if self.depth >= 128 {
            return Err("Python literal nesting limit".into());
        }
        self.depth += 1;
        let value = self.inner();
        self.depth -= 1;
        value
    }
    fn inner(&mut self) -> Result<Value, String> {
        match self.chars.get(self.index).copied() {
            Some('[') => self.sequence('[', ']', false),
            Some('(') => self.sequence('(', ')', true),
            Some('{') => {
                self.index += 1;
                let mut fields = serde_json::Map::new();
                if self.take('}') {
                    return Ok(Value::Object(fields));
                }
                loop {
                    let key = self.value()?;
                    if !self.take(':') {
                        return Err("Python sets cannot be serialized as tool JSON".into());
                    }
                    let key = match key {
                        Value::String(value) => value,
                        Value::Null => "null".into(),
                        Value::Bool(v) => v.to_string(),
                        Value::Number(v) => v.to_string(),
                        _ => return Err("invalid JSON object key".into()),
                    };
                    fields.insert(key, self.value()?);
                    if self.take('}') {
                        break;
                    }
                    if !self.take(',') {
                        return Err("missing dictionary comma".into());
                    }
                    if self.take('}') {
                        break;
                    }
                }
                Ok(Value::Object(fields))
            }
            Some('\'' | '"') => self.strings().map(Value::String),
            Some('r' | 'R' | 'u' | 'U')
                if matches!(self.chars.get(self.index + 1), Some('\'' | '"')) =>
            {
                self.strings().map(Value::String)
            }
            Some(_) => {
                let start = self.index;
                while self.chars.get(self.index).is_some_and(|c| {
                    !c.is_whitespace() && !matches!(c, ',' | ']' | '}' | ')' | ':' | '#')
                }) {
                    self.index += 1;
                }
                let token: String = self.chars[start..self.index].iter().collect();
                match token.as_str() {
                    "None" => Ok(Value::Null),
                    "True" => Ok(json!(true)),
                    "False" => Ok(json!(false)),
                    _ => {
                        let number = token.replace('_', "");
                        let (negative, unsigned) = if let Some(rest) = number.strip_prefix('-') {
                            (true, rest)
                        } else {
                            (false, number.strip_prefix('+').unwrap_or(&number))
                        };
                        for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
                            if unsigned.to_lowercase().starts_with(prefix) {
                                let n = i64::from_str_radix(&unsigned[2..], radix)
                                    .map_err(|_| "invalid Python integer")?;
                                return Ok(json!(if negative { -n } else { n }));
                            }
                        }
                        let value = number
                            .parse::<i64>()
                            .map(|n| json!(n))
                            .or_else(|_| number.parse::<u64>().map(|n| json!(n)))
                            .or_else(|_| number.parse::<f64>().map(|n| json!(n)))
                            .map_err(|_| "unsupported Python literal")?;
                        if value.is_null() {
                            return Err("nonfinite Python number".into());
                        }
                        Ok(value)
                    }
                }
            }
            None => Err("missing Python literal".into()),
        }
    }
    fn sequence(&mut self, open: char, close: char, tuple: bool) -> Result<Value, String> {
        self.take(open);
        let mut values = Vec::new();
        if self.take(close) {
            if tuple && self.depth == 1 {
                self.top_tuple = true;
            }
            return Ok(Value::Array(values));
        }
        values.push(self.value()?);
        if self.take(close) {
            return Ok(if tuple {
                values.remove(0)
            } else {
                Value::Array(values)
            });
        }
        loop {
            if !self.take(',') {
                return Err("missing sequence comma".into());
            }
            if tuple && self.depth == 1 {
                self.top_tuple = true;
            }
            if self.take(close) {
                break;
            }
            values.push(self.value()?);
            if self.take(close) {
                break;
            }
        }
        Ok(Value::Array(values))
    }
    fn strings(&mut self) -> Result<String, String> {
        let mut output = String::new();
        loop {
            self.space();
            let raw = matches!(self.chars.get(self.index), Some('r' | 'R'));
            if matches!(self.chars.get(self.index), Some('r' | 'R' | 'u' | 'U'))
                && matches!(self.chars.get(self.index + 1), Some('\'' | '"'))
            {
                self.index += 1;
            }
            if !matches!(self.chars.get(self.index), Some('\'' | '"')) {
                break;
            }
            output.push_str(&self.string(raw)?);
        }
        Ok(output)
    }
    fn string(&mut self, raw: bool) -> Result<String, String> {
        let quote = self.chars[self.index];
        self.index += 1;
        let triple = self.chars.get(self.index) == Some(&quote)
            && self.chars.get(self.index + 1) == Some(&quote);
        if triple {
            self.index += 2;
        }
        let mut output = String::new();
        loop {
            let c = *self
                .chars
                .get(self.index)
                .ok_or("unterminated Python string")?;
            self.index += 1;
            if c == quote
                && (!triple
                    || (self.chars.get(self.index) == Some(&quote)
                        && self.chars.get(self.index + 1) == Some(&quote)))
            {
                if triple {
                    self.index += 2;
                }
                break;
            }
            if c == '\\' {
                let escaped = *self
                    .chars
                    .get(self.index)
                    .ok_or("unterminated Python escape")?;
                self.index += 1;
                if raw {
                    output.push('\\');
                    output.push(escaped);
                    continue;
                }
                match escaped {
                    '\n' => {}
                    '\r' => {
                        if self.chars.get(self.index) == Some(&'\n') {
                            self.index += 1;
                        }
                    }
                    'n' => output.push('\n'),
                    'r' => output.push('\r'),
                    't' => output.push('\t'),
                    'b' => output.push('\u{8}'),
                    'f' => output.push('\u{c}'),
                    'v' => output.push('\u{b}'),
                    'a' => output.push('\u{7}'),
                    '\\' | '\'' | '"' => output.push(escaped),
                    'x' | 'u' | 'U' => {
                        let count = match escaped {
                            'x' => 2,
                            'u' => 4,
                            _ => 8,
                        };
                        let end = self.index + count;
                        let digits: String = self
                            .chars
                            .get(self.index..end)
                            .ok_or("incomplete Unicode escape")?
                            .iter()
                            .collect();
                        self.index = end;
                        let code = u32::from_str_radix(&digits, 16)
                            .map_err(|_| "invalid Unicode escape")?;
                        output.push(
                            char::from_u32(code)
                                .ok_or("Unicode surrogate cannot be represented in UTF-8")?,
                        );
                    }
                    '0'..='7' => {
                        let mut digits = escaped.to_string();
                        for _ in 0..2 {
                            if let Some(c @ '0'..='7') = self.chars.get(self.index) {
                                digits.push(*c);
                                self.index += 1;
                            } else {
                                break;
                            }
                        }
                        output.push(
                            char::from_u32(u32::from_str_radix(&digits, 8).unwrap()).unwrap(),
                        );
                    }
                    _ => {
                        output.push('\\');
                        output.push(escaped);
                    }
                }
            } else {
                if !triple && matches!(c, '\n' | '\r') {
                    return Err("newline in Python string".into());
                }
                output.push(c);
            }
        }
        Ok(output)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn real_upstream_ast_fixtures() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos_system_parser/upstream.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            assert_eq!(
                Literal::parse_list(case["input"].as_str().unwrap()).unwrap(),
                case["normalized"]
            );
            let input = format!(
                "<tool_schema>{}</tool_schema>",
                case["input"].as_str().unwrap()
            );
            assert_eq!(
                preprocess_fast(&json!({"content":input})).unwrap(),
                format!(
                    "<tool_schema>{}</tool_schema>",
                    case["compressed"].as_str().unwrap()
                )
            );
        }
    }
    #[test]
    fn upstream_source_roundtrip_and_first_block_compression() {
        let message = json!({"content":"前言<tool_schema>[{'name':'read','description':'discard','parameters':{'properties':{'path':{'type':'string','description':'gone'},'options':{'type':'object','properties':{'x':{'type':'integer'}}}},'required':['path']}}]</tool_schema>tail<tool_schema>[]</tool_schema>","message_id":"m1"});
        let source = create_source(&message, &json!({})).unwrap();
        assert_eq!(
            source["content"],
            "前言<tool_schema>omitted</tool_schema>tail<tool_schema>omitted</tool_schema>"
        );
        assert_eq!(
            source["lang"],
            crate::memos_scene::detect_lang(source["content"].as_str().unwrap())
        );
        assert_eq!(
            rebuild_from_source(&source)["content"],
            source["tool_schema"]
        );
        assert_eq!(
            preprocess_fast(&message).unwrap(),
            "前言<tool_schema>read: [path (string), options (object)](required: path)</tool_schema>tail<tool_schema>[]</tool_schema>"
        );
        assert!(parse_fast().is_empty());
    }
    #[test]
    fn python_literal_and_json_dedup_embedding_contract() {
        let calls = std::cell::Cell::new(0);
        let items=parse_fine(&json!({"content":"[{'name':'工具','enabled':True,'value':None,'enum':(1,2,)}, {'enum':(1,2),'value':None,'enabled':True,'name':'工具'}]"}),&json!({"user_id":"alice","custom":true}),None,&|texts|{calls.set(calls.get()+1);assert!(texts[0].contains("\"name\": \"工具\""));Ok(vec![vec![1.,0.]])}).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(calls.get(), 1);
        assert_eq!(items[0].metadata["memory_type"], "ToolSchemaMemory");
        assert_eq!(items[0].metadata["info"], json!({"custom":true}));
        for input in [
            "instructions",
            "{}",
            "(1,2)",
            "()",
            "__import__('os').system('oops')",
            "[x for x in []]",
        ] {
            assert!(
                parse_fine(&json!({"content":input}), &json!({}), None, &|_| panic!())
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(
            parse_fine(&json!({"content":"[{}]"}), &json!({}), None, &|_| Ok(
                vec![]
            ))
            .is_err()
        );
    }
    #[test]
    fn literal_escapes_numbers_and_nested_schemas() {
        assert_eq!(
            Literal::parse(
                "[r'c:\\path', '\\u4e2d\\x21\\101', +2, -0x10, 1_000, {'flag':False}, (3,)]"
            )
            .unwrap(),
            json!(["c:\\path","中!A",2,-16,1000,{"flag":false},[3]])
        );
        assert_eq!(
            preprocess_fast(&json!({"content":"prefix<tool_schema>invalid</tool_schema>"}))
                .unwrap(),
            "prefix<tool_schema>invalid</tool_schema>"
        );
        assert_eq!(preprocess_fast(&json!({"content":"<tool_schema>[{'type':'function','function':{'name':'choose','parameters':{'properties':{'mode':{'enum':[True,None,2]}}}}}]</tool_schema>"})).unwrap(),"<tool_schema>choose: [mode (any[True, None, 2])]</tool_schema>");
    }
}
