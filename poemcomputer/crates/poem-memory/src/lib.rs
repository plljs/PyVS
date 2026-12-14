//! PoemAI 记忆系统。
//!
//! 本 crate 重建 memdir、POEMAI.md、scan、dedup 和 injection 的核心边界，
//! 包括容量管理、相似度去重、优先级注入和统计。

pub mod memos_backend_capabilities;
pub mod memos_scheduler_parity;

pub mod age;
pub mod dedup;
pub mod error;
pub mod injection;
pub mod memdir;
pub mod memos;
pub mod memos_activation_manager;
pub mod memos_add_handler;
pub mod memos_advanced_search;
pub mod memos_bert_layer;
pub mod memos_bert_model;
pub mod memos_bm25;
pub mod memos_bound_retriever;
pub mod memos_chat;
pub mod memos_chunker;
pub mod memos_conversation_handler;
pub mod memos_cot;
pub mod memos_cube;
pub mod memos_dispatcher;
pub mod memos_dream;
pub mod memos_dream_enrichment;
pub mod memos_embedding_migration;
pub mod memos_fast_tokenizer;
pub mod memos_feedback;
pub mod memos_fulltext_recall;
pub mod memos_general_text;
pub mod memos_graph_recall;
pub mod memos_hf_attention;
pub mod memos_hf_cache;
pub mod memos_hf_cache_memory;
pub mod memos_hf_decoder;
pub mod memos_hf_decoder_layer;
pub mod memos_hf_generation;
pub mod memos_hf_kernels;
pub mod memos_hf_model;
pub mod memos_hf_sampling;
pub mod memos_hf_tokenizer;
pub mod memos_hf_weights;
pub mod memos_keyword_terms;
pub mod memos_lifecycle;
pub mod memos_local_queue;
pub mod memos_memory_monitor;
pub mod memos_memory_selection;
pub mod memos_memory_update;
pub mod memos_monitor_model;
pub mod memos_operation_budget;
pub mod memos_preference_adder;
pub mod memos_preference_extractor;
pub mod memos_preference_messages;
pub mod memos_preference_retriever;
pub mod memos_preference_splitter;
pub mod memos_preference_trace;
pub mod memos_query_monitor;
pub mod memos_reader;
pub mod memos_reasoner;
pub mod memos_recursive_chunker;
pub mod memos_reranker;
pub mod memos_scene;
pub mod memos_scheduler;
pub mod memos_search_finalize;
pub mod memos_search_paths;
pub mod memos_sentence_encoder;
pub mod memos_sentence_pooling;
pub mod memos_similarity_filter;
pub mod memos_structured_recall;
pub mod memos_tree_lifecycle;
pub mod memos_vector_recall;
pub mod memos_vllm_cache;
pub mod memos_web;
pub mod memos_web_log;
pub mod memos_working_log;
pub mod relevance;
pub mod scan;
pub mod store;
pub mod team;
pub mod workspace;

pub use age::{MemoryAgeRecord, MemoryAgeTracker};
pub use dedup::{DedupStrategy, MemoryDeduper};
pub use error::MemoryError;
pub use injection::{
    BoundedMemories, InjectedMemory, InjectionFormat, MEMORY_CONTEXT_CLOSE, MEMORY_CONTEXT_OPEN,
    MEMORY_INJECTION_BYTE_BUDGET, MemoryInjector,
};
pub mod memos_mem_organize;
pub mod memos_mem_read;
pub mod memos_minibatch;
pub mod memos_node_handler;
pub mod memos_openai;
pub mod memos_partition;
pub mod memos_pref_add_handler;
pub mod memos_relation_detector;
pub mod memos_scheduler_orchestrator;
pub mod memos_simple_transfer;
pub mod memos_structure;
pub mod memos_tree_add;
pub use memdir::{MemdirScanner, MemoryHeader, MemoryType, format_memory_manifest};
pub use memos_dream::{
    DreamInference, DreamInferenceOutput, DreamPipeline, DreamProvenance, DreamRecord,
    DreamRecordKind, DreamRun, DreamStatus, DreamStore,
};
pub use relevance::{
    RelevantMemory, SideQueryError, SideQueryProvider, find_relevant_memories,
    select_memories_by_keyword,
};
pub use scan::MemoryScanner;
pub use store::{MemoryEntry, MemoryStats, MemoryStore, StoreEvictionPolicy};
pub use team::{TeamMemoryPaths, TeamMemorySettings, TeamPathError};
pub use workspace::{
    WorkspaceDiff, memory_workspace_diff, prepare_memory_workspace,
    reset_memory_workspace_baseline, validate_consolidation_artifacts, write_workspace_diff,
};
pub mod memos_assistant_parser;
pub mod memos_audio_source;
pub mod memos_chunker_factory;
pub mod memos_docx;
pub mod memos_docx_images;
pub mod memos_docx_notes;
pub mod memos_file_content;
pub mod memos_file_fast;
pub mod memos_file_source;
pub mod memos_gcra;
pub mod memos_gpt2;
pub mod memos_html;
pub mod memos_image_reader;
pub mod memos_markdown_context;
pub mod memos_markdown_images;
pub mod memos_media_text;
pub mod memos_multimodal_dispatch;
pub mod memos_multimodal_fine;
pub mod memos_multimodal_windows;
pub mod memos_ollama;
pub mod memos_openai_stream;
pub mod memos_pdf;
pub mod memos_pptx;
pub mod memos_preference_processor;
pub mod memos_responses;
pub mod memos_retry;
pub mod memos_sentence_chunker;
pub mod memos_singleton;
pub mod memos_source_filter;
pub mod memos_source_units;
pub mod memos_string_parser;
pub mod memos_system_parser;
pub mod memos_text_content;
pub mod memos_tool_parser;
pub mod memos_tool_trajectory;
pub mod memos_user_parser;
pub mod memos_xls;
pub mod memos_xlsx;

pub mod memos_item_metadata;

pub mod memos_simple_chat;
pub mod memos_simple_preference;
pub mod memos_skill_extraction;
pub mod memos_skill_reader;

pub mod memos_strategy_chat;

pub mod memos_agent;
pub mod memos_deepsearch_agent;

pub use memos_agent::{
    AgentInference, AgentStep, AgentStepKind, AgentTrace, DeepSearchResult, InferenceDecision,
    InferenceRequest, MemAgent, MemAgentConfig, MemAgentError, MemorySearch, Reasoner,
    SearchProvider, UnsupportedRemoteTool, format_memory_context,
};
pub mod memos_media_fine;
pub mod memos_skill_archive;
