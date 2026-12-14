//! 集成测试模块。
//!
//! 测试各模块之间的协作。

#[cfg(test)]
mod communication_tests {
    use crate::communication::{RoutingMode, UnifiedAgentMessage};

    #[test]
    fn test_message_routing() {
        // 测试直接消息
        let direct = UnifiedAgentMessage::direct(
            "agent-1".to_string(),
            "agent-2".to_string(),
            serde_json::json!({"text": "hello"}),
        );
        assert_eq!(direct.routing_mode(), RoutingMode::Direct);

        // 测试广播消息
        let broadcast = UnifiedAgentMessage::broadcast(
            "agent-1".to_string(),
            serde_json::json!({"text": "hello"}),
        );
        assert_eq!(broadcast.routing_mode(), RoutingMode::Broadcast);

        // 测试发布订阅（PubSub）消息
        let pubsub = UnifiedAgentMessage::pubsub(
            "agent-1".to_string(),
            "topic-1".to_string(),
            serde_json::json!({"text": "hello"}),
        );
        assert!(matches!(pubsub.routing_mode(), RoutingMode::PubSub(_)));
    }
}

#[cfg(test)]
mod coordinator_tests {
    use crate::coordinator::{Coordinator, CoordinatorConfig};
    use crate::coordinator_integration::{CoordinatorIntegration, CoordinatorIntegrationMode};
    use std::sync::Arc;

    #[tokio::test]
    async fn integration_snapshot_tracks_shared_coordinator_state() {
        let coordinator = Arc::new(Coordinator::new(CoordinatorConfig::default()));
        let integration = CoordinatorIntegration::new(
            Arc::clone(&coordinator),
            CoordinatorIntegrationMode::Monitor,
        );
        let worker = coordinator
            .register_worker("integration task")
            .await
            .unwrap();
        coordinator
            .mark_worker_running(&worker.worker_id)
            .await
            .unwrap();

        let running = integration.get_snapshot().await;
        assert_eq!(running.total_workers, 1);
        assert_eq!(running.active_workers, 1);

        coordinator
            .mark_worker_completed(&worker.worker_id)
            .await
            .unwrap();
        let completed = integration.get_snapshot().await;
        assert_eq!(completed.active_workers, 0);
        assert_eq!(completed.completed_tasks, 1);
    }
}

#[cfg(test)]
mod skill_tests {
    use crate::skill_preload::{SkillDefinition, SkillRegistry, SkillType};

    #[tokio::test]
    async fn test_skill_registry() {
        let registry = SkillRegistry::new();

        let skill = SkillDefinition {
            id: "test".to_string(),
            name: "Test".to_string(),
            description: "Test skill".to_string(),
            skill_type: SkillType::BuiltIn,
            tools: vec!["Read".to_string()],
            system_prompt_fragment: None,
            permission_requirements: vec![],
            activated: false,
        };

        registry.register(skill).await;
        let loaded = registry.load("test").await;
        assert!(loaded.is_some());
    }
}
