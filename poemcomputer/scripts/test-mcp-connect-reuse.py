from pathlib import Path
p=Path('crates/poem-cli/src/mcp_runtime_controller.rs');s=p.read_text(encoding='utf-8');pos=s.index('    #[test]\n    fn channel_registration_relay')
s=s[:pos]+'''    #[test]
    fn explicit_connect_reuses_matching_live_provider() {
        let (provider,shutdown)=InjectedLifecycleProvider::new("reuse_tool");
        let url=register_test_startup_injection(provider,std::time::Duration::ZERO);
        let context=context_with_server("reuse",poem_config::McpServerConfig {transport:Some("http".into()),url:Some(url),..Default::default()});
        let mut controller=McpRuntimeController::new();
        let first=controller.connect(&context,"reuse").unwrap();
        let second=controller.connect(&context,"reuse").unwrap();
        assert_eq!(first.generation,second.generation);
        assert!(!shutdown.load(Ordering::Acquire));
        assert_eq!(controller.active_provider_leases().len(),1);
    }

''' +s[pos:];p.write_text(s,encoding='utf-8')
