//! In-process translation of MOS PRO decomposition, sub-answers and synthesis.
use crate::{memos_llm_factory::ModelLlm, memos_service_runtime::MosFacade};
use poem_config::memos_os_config::MosConfig;
use poem_i18n::t;
use poem_memory::{memos::TextualMemoryItem, memos_cube::MemoryType, memos_openai::Completion};
use serde_json::{Value, json};

const DECOMPOSE: &str = r#"
I am an 8-year-old student who needs help analyzing and breaking down complex questions. Your task is to help me understand whether a question is complex enough to be broken down into smaller parts.

Requirements:
1. First, determine if the question is a decomposable problem. If it is a decomposable problem, set 'is_complex' to True.
2. If the question needs to be decomposed, break it down into 1-3 sub-questions. The number should be controlled by the model based on the complexity of the question.
3. For decomposable questions, break them down into sub-questions and put them in the 'sub_questions' list. Each sub-question should contain only one question content without any additional notes.
4. If the question is not a decomposable problem, set 'is_complex' to False and set 'sub_questions' to an empty list.
5. You must return ONLY a valid JSON object. Do not include any other text, explanations, or formatting.

Here are some examples:

Question: Who is the current head coach of the gymnastics team in the capital of the country that Lang Ping represents?
Answer: {"is_complex": true, "sub_questions": ["Which country does Lang Ping represent in volleyball?", "What is the capital of this country?", "Who is the current head coach of the gymnastics team in this capital?"]}

Question: Which country's cultural heritage is the Great Wall?
Answer: {"is_complex": false, "sub_questions": []}

Question: How did the trade relationship between Madagascar and China develop, and how does this relationship affect the market expansion of the essential oil industry on Nosy Be Island?
Answer: {"is_complex": true, "sub_questions": ["How did the trade relationship between Madagascar and China develop?", "How does this trade relationship affect the market expansion of the essential oil industry on Nosy Be Island?"]}

Please analyze the following question and respond with ONLY a valid JSON object:
Question: {query}
Answer:"#;
const SYNTHESIS: &str = "\nexclude memory information, synthesizing information from multiple sources to provide comprehensive answers.\nI will give you chain of thought for sub-questions and their answers.\nSub-questions and their answers:\n{qa_text}\n\nPlease synthesize these answers into a comprehensive response that:\n1. Addresses the original question completely\n2. Integrates information from all sub-questions\n3. Provides clear reasoning and connections\n4. Is well-structured and easy to understand\n5. Maintains a natural conversational tone";
const SUB_ANSWER: &str = "You are a knowledgeable and helpful AI assistant. You have access to relevant information that helps you provide accurate answers. Use the provided information to answer the question comprehensively. If the information is not sufficient, acknowledge the limitations.";

fn text(model: &ModelLlm, operation: &str, messages: &Value) -> Result<String, String> {
    match model.generate_for_operation(operation, messages, &Default::default())? {
        Completion::Text(text) => Ok(text),
        Completion::ToolCalls(_) => Err(t("cli.memosProRuntime.requiresText")),
    }
}
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64() != Some(0.),
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
    }
}
fn questions(response: &str) -> Option<Vec<String>> {
    let value: Value = serde_json::from_str(response).ok().or_else(|| {
        let start = response.find('{')?;
        let end = response.rfind('}')?;
        serde_json::from_str(response.get(start..=end)?).ok()
    })?;
    if !value.get("is_complex").is_some_and(truthy) {
        return None;
    }
    value
        .get("sub_questions")?
        .as_array()?
        .iter()
        .map(|value| value.as_str().map(str::to_owned))
        .collect()
}

/// None requests the upstream ordinary-chat fallback. Callers retain history
/// ownership and only append the successful final response.
pub(crate) fn try_response(
    facade: &MosFacade,
    config: &MosConfig,
    query: &str,
    history: &[Value],
    base_prompt: Option<&str>,
) -> Result<Option<(String, Vec<String>)>, String> {
    let model = ModelLlm::from_context(facade.context(), config.chat_model.clone())?;
    let decomposition = match text(
        &model,
        "memory_query_expand",
        &json!([{"role":"system","content":DECOMPOSE.replace("{query}", query)}]),
    ) {
        Ok(response) => response,
        Err(_) => return Ok(None),
    };
    let Some(questions) = questions(&decomposition).filter(|questions| !questions.is_empty())
    else {
        return Ok(None);
    };
    let mut scopes = Vec::new();
    for registration in facade
        .cube_registrations()
        .map_err(|error| error.to_string())?
    {
        if !scopes.contains(&registration.cube_id) {
            scopes.push(registration.cube_id);
        }
    }
    for alias in facade.cube_aliases().map_err(|error| error.to_string())? {
        if !scopes.contains(&alias.cube_id) {
            scopes.push(alias.cube_id);
        }
    }
    let mut engine = None;
    for cube in &scopes {
        if facade
            .configured_cube_config(cube, false)
            .map_err(|error| error.to_string())?
            .text_mem
            .backend
            != "uninitialized"
        {
            engine = Some(cube.clone());
            break;
        }
    }
    let Some(engine) = engine else {
        return Ok(None);
    };
    // Upstream searches every question before answering, flattens results in
    // question order, and shares the first cot_top_k memories across answers.
    let top_k = 3;
    let mut memories: Vec<TextualMemoryItem> = Vec::new();
    for batch in questions.chunks(10) {
        let results = std::thread::scope(|scope| {
            let handles = batch
                .iter()
                .map(|question| {
                    let execution = facade.clone();
                    let cube = engine.clone();
                    scope.spawn(move || {
                        execution
                            .cube_search_mode(&cube, MemoryType::Text, question, top_k, "fast")
                            .unwrap_or_default()
                    })
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap_or_default())
                .collect::<Vec<_>>()
        });
        memories.extend(results.into_iter().flatten());
    }
    let mut system = SUB_ANSWER.to_owned();
    system.push_str("\n\n## Relevant Information:\n");
    if memories.is_empty() {
        system.push_str("No specific information found in memory.");
    } else {
        for (index, item) in memories.iter().take(top_k).enumerate() {
            system.push_str(&format!("{}. {}\n", index + 1, item.memory));
        }
    }
    let mut answers = Vec::new();
    for (batch_index, batch) in questions.chunks(10).enumerate() {
        answers.extend(std::thread::scope(|scope| {
            let handles = batch.iter().enumerate().map(|(index, question)| {
                let context = facade.context().clone(); let config = config.chat_model.clone(); let system = system.clone();
                let handle = scope.spawn(move || ModelLlm::from_context(&context, config)
                    .and_then(|model| text(&model, "memory_answer", &json!([{"role":"system","content":system},{"role":"user","content":question}])))
                    .unwrap_or_else(|_| format!("Unable to generate answer for: {question}")));
                (batch_index * 10 + index, handle)
            }).collect::<Vec<_>>();
            handles.into_iter().map(|(index, handle)| handle.join()
                .unwrap_or_else(|_| format!("Error generating answer for question {}", index+1))).collect::<Vec<_>>()
        }));
    }
    let mut qa = String::new();
    for (index, (question, answer)) in questions.iter().zip(answers).enumerate() {
        qa.push_str(&format!(
            "Q{}: {question}\nA{}: {answer}\n\n",
            index + 1,
            index + 1
        ));
    }
    let context = if config.settings.enable_textual_memory {
        facade
            .cube_search_mode(
                &engine,
                MemoryType::Text,
                query,
                config.settings.top_k as usize,
                "fine",
            )
            .map_err(|error| error.to_string())?
    } else {
        Vec::new()
    };
    let mut system = poem_memory::memos_chat::system_prompt(
        &context
            .iter()
            .map(|item| item.memory.as_str())
            .collect::<Vec<_>>(),
        base_prompt,
    )?;
    system.push_str(&SYNTHESIS.replace("{qa_text}", &qa));
    let mut messages = vec![json!({"role":"system","content":system})];
    messages.extend_from_slice(history);
    messages.push(json!({"role":"user","content":query}));
    facade
        .configured_cube_config(&engine, false)
        .map_err(|error| error.to_string())?;
    let completion = facade
        .generate_chat_completion(config, &model, &Value::Array(messages))
        .map_err(|error| error.to_string())?;
    let Completion::Text(response) = completion else {
        return Err(t("cli.memosProRuntime.synthesisRequiresText"));
    };
    Ok(Some((response, scopes)))
}
