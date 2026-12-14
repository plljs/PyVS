//! Shared embedding execution for explicitly bound Cube providers and legacy settings.
use crate::CliContext;
use poem_i18n::t;
pub enum ConfiguredEmbedding {
    Direct(poem_api::memos_embedder::EmbeddingClient),
    Universal(crate::memos_reader_factory::ReaderEmbedding),
}
impl ConfiguredEmbedding {
    pub fn from_context(context: &CliContext) -> Result<Self, String> {
        if let Some(config) = context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryCubeReader")
        {
            let mut execution = context.clone();
            execution
                .runtime_config
                .project
                .legacy_extra
                .insert("memoryReader".into(), config.clone());
            let binding = crate::memos_reader_factory::bind(&execution)?;
            return crate::memos_reader_factory::embedding_client(&binding).map(Self::Universal);
        }
        let config = crate::memory::embedding_config(context)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| t("cli.memosEmbeddingRuntime.notConfigured"))?;
        crate::memory::embedding_client(context, &config)
            .map(|(client, _)| Self::Direct(client))
            .map_err(|e| e.to_string())
    }
    pub fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, String> {
        match self {
            Self::Direct(client) => client.embed(texts),
            Self::Universal(client) => client.embed(texts).map(|batch| batch.vectors),
        }
    }
}
